//! macOS and Windows: the devices and the notices come from `nusb`, which uses `IOKit` and
//! the device manager. A notice only tells that something changed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use futures_lite::StreamExt;
use nusb::hotplug::HotplugEvent;
use nusb::{DeviceInfo, MaybeFuture};

use crate::device::{Device, Identity, Role, clip};
use crate::error::Error;
#[cfg(target_os = "macos")]
use crate::monitor::Unreadable;
use crate::monitor::{Notice, Reading, Source};

pub struct System {
    notices: Receiver<Notice>,
    alive: Arc<AtomicBool>,
}

impl System {
    /// Starts listening. Call this before the first look at the list.
    pub fn open() -> Result<Self, Error> {
        let mut watch = nusb::watch_devices().map_err(|error| Error::Watch(error.to_string()))?;
        let (sender, notices) = mpsc::channel();
        let alive = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&alive);
        thread::Builder::new()
            .name("tripplug-notices".into())
            .spawn(move || {
                futures_lite::future::block_on(async {
                    while let Some(event) = watch.next().await {
                        let notice = Notice {
                            added: matches!(event, HotplugEvent::Connected(_)),
                            slot: None,
                            vendor: None,
                            product: None,
                        };
                        if sender.send(notice).is_err() {
                            break;
                        }
                    }
                });
                flag.store(false, Ordering::Relaxed);
            })
            .map_err(|error| Error::Watch(error.to_string()))?;
        Ok(Self { notices, alive })
    }
}

impl Source for System {
    fn look(&mut self) -> Result<Vec<Reading>, Error> {
        list()
    }

    fn wait(&mut self, timeout: Duration) -> Result<Option<Notice>, Error> {
        match self.notices.recv_timeout(timeout) {
            Ok(notice) => Ok(Some(notice)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                self.alive.store(false, Ordering::Relaxed);
                thread::sleep(timeout);
                Ok(None)
            }
        }
    }

    fn notices_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }
}

/// The devices that are plugged in now. On macOS the devices that the system lists and
/// the library cannot read are named too. On Windows they cannot be counted.
pub fn list() -> Result<Vec<Reading>, Error> {
    let listed = nusb::list_devices()
        .wait()
        .map_err(|error| Error::List(error.to_string()))?;
    let mut readings: Vec<Reading> = listed.map(|info| Reading::Read(describe(&info))).collect();
    #[cfg(target_os = "macos")]
    for slot in crate::probe::unread(
        &readings
            .iter()
            .map(|reading| reading.slot().to_string())
            .collect::<Vec<_>>(),
    ) {
        readings.push(Reading::Unread(Unreadable {
            place: format!("registry {slot}"),
            slot,
            vendor: None,
            product: None,
            why: "the system lists it and its descriptors cannot be read".into(),
        }));
    }
    readings.sort_by(|a, b| a.slot().cmp(b.slot()));
    Ok(readings)
}

/// What may make the notices miss a change on this machine, or none.
pub fn caveat() -> Option<&'static str> {
    if cfg!(target_os = "windows") {
        Some("a device that the system lists and cannot be read is not shown on Windows")
    } else {
        None
    }
}

fn describe(info: &DeviceInfo) -> Device {
    let class = info.class();
    let mut classes: Vec<u8> = info.interfaces().map(nusb::InterfaceInfo::class).collect();
    if class != 0 && class != 0xef {
        classes.push(class);
    }
    classes.sort_unstable();
    classes.dedup();
    Device {
        slot: slot(info),
        place: place(info),
        identity: Identity::new(info.vendor_id(), info.product_id(), info.serial_number()),
        manufacturer: info.manufacturer_string().map(clip),
        name: info.product_string().map(clip),
        classes,
        // Only a device of which every function is a hub: what it says in one place is not enough.
        role: if (class == 9 || class == 0)
            && info.interfaces().count() > 0
            && info.interfaces().all(|interface| interface.class() == 9)
        {
            Role::Hub
        } else {
            Role::Device
        },
    }
}

#[cfg(target_os = "macos")]
fn slot(info: &DeviceInfo) -> String {
    format!("{:#x}", info.registry_entry_id())
}

#[cfg(target_os = "macos")]
fn place(info: &DeviceInfo) -> String {
    format!("location {:#010x}", info.location_id())
}

#[cfg(target_os = "windows")]
fn slot(info: &DeviceInfo) -> String {
    clip(info.instance_id().to_string_lossy())
}

#[cfg(target_os = "windows")]
fn place(info: &DeviceInfo) -> String {
    clip(info.instance_id().to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caveat_is_for_windows_only() {
        assert_eq!(caveat().is_some(), cfg!(target_os = "windows"));
    }

    #[test]
    fn lists_without_failing() {
        assert!(list().is_ok());
    }
}
