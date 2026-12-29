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

use super::uevent::{self, KERNEL_GROUP};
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
    bind(&fd, &SocketAddrNetlink::new(0, KERNEL_GROUP))
        .map_err(|error| format!("cannot listen for the kernel's notices: {error}"))?;
    thread::Builder::new()
        .name("tripplug-notices".into())
        .spawn(move || {
            let mut buffer = [MaybeUninit::<u8>::uninit(); BUFFER];
            pump(
                || {
                    let ((data, _), _, source) =
                        recvfrom(&fd, &mut buffer[..], RecvFlags::empty())?;
                    let origin = source
                        .and_then(|address| SocketAddrNetlink::try_from(address).ok())
                        .map(|origin| (origin.pid(), origin.groups()));
                    Ok((data.to_vec(), origin))
                },
                &sender,
            );
            alive.store(false, Ordering::Relaxed);
        })
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// What one message from the socket was: its bytes, and the process and group it came from.
type Message = (Vec<u8>, Option<(u32, u32)>);

/// Hands on what the socket receives, until it fails for good or nobody listens. Only a
/// message of the kernel itself counts: from process 0, by the group of the kernel.
fn pump(mut receive: impl FnMut() -> Result<Message, Errno>, sender: &Sender<Notice>) {
    loop {
        match receive() {
            Ok((data, origin)) => {
                let Some((0, groups)) = origin else {
                    continue;
                };
                if let Some(notice) = uevent::parse(&data, groups)
                    && sender.send(notice).is_err()
                {
                    break;
                }
            }
            Err(Errno::NOBUFS) => {
                if sender.send(lost()).is_err() {
                    break;
                }
            }
            Err(Errno::INTR | Errno::AGAIN) => {}
            Err(_) => break,
        }
    }
}

fn lost() -> Notice {
    Notice {
        added: false,
        slot: None,
        vendor: None,
        product: None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::mpsc;

    use super::*;
    use crate::system::uevent::tests::kernel_message;

    const ADD: [&str; 5] = [
        "ACTION=add",
        "DEVPATH=/devices/pci0000:00/usb1/1-2",
        "SUBSYSTEM=usb",
        "DEVTYPE=usb_device",
        "PRODUCT=1234/5678/100",
    ];

    fn run(script: Vec<Result<Message, Errno>>) -> Vec<Notice> {
        let (sender, receiver) = mpsc::channel();
        let mut script: VecDeque<_> = script.into();
        pump(|| script.pop_front().unwrap_or(Err(Errno::BADF)), &sender);
        drop(sender);
        receiver.iter().collect()
    }

    fn message(origin: Option<(u32, u32)>) -> Message {
        (kernel_message(&ADD), origin)
    }

    #[test]
    fn only_a_message_of_the_kernel_itself_is_a_notice() {
        let notices = run(vec![
            Ok(message(Some((0, 1)))),
            Ok(message(Some((4242, 1)))),
            Ok(message(Some((0, 2)))),
            Ok(message(None)),
            Ok(message(Some((0, 1)))),
        ]);
        assert_eq!(notices.len(), 2, "{notices:?}");
        assert!(notices.iter().all(|notice| notice.added));
        assert_eq!(notices[0].slot.as_deref(), Some("1-2"));
    }

    #[test]
    fn messages_that_were_lost_are_a_notice_that_something_changed() {
        let notices = run(vec![
            Err(Errno::NOBUFS),
            Err(Errno::INTR),
            Err(Errno::AGAIN),
            Ok(message(Some((0, 1)))),
        ]);
        assert_eq!(notices.len(), 2, "{notices:?}");
        assert_eq!(notices[0], lost());
        assert_eq!(notices[1].slot.as_deref(), Some("1-2"));
    }

    #[test]
    fn a_socket_that_fails_for_good_ends_the_watching() {
        let notices = run(vec![Err(Errno::BADF), Ok(message(Some((0, 1))))]);
        assert_eq!(notices, []);
    }
}
