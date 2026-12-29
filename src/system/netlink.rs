//! The socket on which the kernel and udev send their notices.

use std::mem::MaybeUninit;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;

use rustix::io::Errno;
use rustix::net::netlink::{self, SocketAddrNetlink};
use rustix::net::{
    AddressFamily, RecvFlags, SocketFlags, SocketType, bind, recvfrom, socket_with, sockopt,
};

use super::uevent::{self, KERNEL_GROUP, UDEV_GROUP};
use crate::monitor::Notice;

const BUFFER: usize = 8192;
const SOCKET_BUFFER: usize = 4 << 20;

/// Listens in a thread of its own. A notice is sent for every change of a USB device. When
/// the system says that messages were lost, an empty notice is sent: something changed.
pub(super) fn listen(sender: Sender<Notice>, alive: Arc<AtomicBool>) -> Result<(), String> {
    let fd = socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        Some(netlink::KOBJECT_UEVENT),
    )
    .map_err(|error| format!("cannot open the socket of the kernel's notices: {error}"))?;
    let _ = sockopt::set_socket_recv_buffer_size(&fd, SOCKET_BUFFER);
    bind(&fd, &SocketAddrNetlink::new(0, KERNEL_GROUP | UDEV_GROUP))
        .map_err(|error| format!("cannot listen for the kernel's notices: {error}"))?;
    thread::Builder::new()
        .name("tripplug-notices".into())
        .spawn(move || {
            let mut buffer = [MaybeUninit::<u8>::uninit(); BUFFER];
            loop {
                let ((data, _), _, source) =
                    match recvfrom(&fd, &mut buffer[..], RecvFlags::empty()) {
                        Ok(received) => received,
                        Err(Errno::NOBUFS) => {
                            if sender.send(lost()).is_err() {
                                break;
                            }
                            continue;
                        }
                        Err(Errno::INTR | Errno::AGAIN) => continue,
                        Err(_) => break,
                    };
                let origin = source.and_then(|address| SocketAddrNetlink::try_from(address).ok());
                let Some(origin) = origin.filter(|origin| origin.pid() == 0) else {
                    continue;
                };
                if let Some(notice) = uevent::parse(data, origin.groups())
                    && sender.send(notice).is_err()
                {
                    break;
                }
            }
            alive.store(false, Ordering::Relaxed);
        })
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn lost() -> Notice {
    Notice {
        added: false,
        slot: None,
        vendor: None,
        product: None,
    }
}
