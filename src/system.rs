//! The devices of this computer, through the notices of the operating system:
//! udev on Linux, `IOKit` on macOS and the device manager on Windows.
//!
//! This is the thin part that needs a real machine. What it returns is decided
//! on in the rest of the program, which is tested with scripted sources.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use futures_lite::StreamExt;
use nusb::hotplug::HotplugEvent;
use nusb::{DeviceId, DeviceInfo, MaybeFuture};

use crate::device::{Device, Identity, clip};
use crate::error::Error;
use crate::monitor::{Change, Source};

pub struct System {
    events: Receiver<HotplugEvent>,
    devices: HashMap<DeviceId, Device>,
}

impl System {
    /// Starts watching. Call this before the first look at the list.
    pub fn open() -> Result<Self, Error> {
        let mut watch = nusb::watch_devices().map_err(|error| Error::Watch(error.to_string()))?;
        let (sender, events) = mpsc::channel();
        thread::Builder::new()
            .name("tripplug-notices".into())
            .spawn(move || {
                futures_lite::future::block_on(async {
                    while let Some(event) = watch.next().await {
                        if sender.send(event).is_err() {
                            break;
                        }
                    }
                });
            })
            .map_err(|error| Error::Watch(error.to_string()))?;
        Ok(Self {
            events,
            devices: HashMap::new(),
        })
    }
}

impl Source for System {
    fn snapshot(&mut self) -> Result<Vec<Device>, Error> {
        let (all, devices) = look()?;
        self.devices = devices;
        Ok(all)
    }

    fn next(&mut self, timeout: Duration) -> Result<Option<Change>, Error> {
        loop {
            match self.events.recv_timeout(timeout) {
                Ok(HotplugEvent::Connected(info)) => {
                    let device = describe(&info);
                    self.devices.insert(info.id(), device.clone());
                    return Ok(Some(Change::Plugged(device)));
                }
                Ok(HotplugEvent::Disconnected(id)) => {
                    if let Some(device) = self.devices.remove(&id) {
                        return Ok(Some(Change::Unplugged(device)));
                    }
                }
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Error::Ended("the thread that listens stopped".into()));
                }
            }
        }
    }
}

/// The devices that are plugged in now, by place.
pub fn list() -> Result<Vec<Device>, Error> {
    look().map(|(all, _)| all)
}

fn look() -> Result<(Vec<Device>, HashMap<DeviceId, Device>), Error> {
    let listed = nusb::list_devices()
        .wait()
        .map_err(|error| Error::List(error.to_string()))?;
    let devices: HashMap<DeviceId, Device> =
        listed.map(|info| (info.id(), describe(&info))).collect();
    let mut all: Vec<Device> = devices.values().cloned().collect();
    all.sort_by(|a, b| a.place.cmp(&b.place).then_with(|| a.slot.cmp(&b.slot)));
    Ok((all, devices))
}

/// What may make the notices miss a change on this machine, or none.
pub fn caveat() -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    if !std::path::Path::new("/run/udev").exists() {
        return Some(
            "udev does not seem to run here: the system sends no notices, and changes are found only by the new looks",
        );
    }
    None
}

fn describe(info: &DeviceInfo) -> Device {
    let class = match info.class() {
        0 => info
            .interfaces()
            .next()
            .map_or(0, nusb::InterfaceInfo::class),
        class => class,
    };
    Device {
        slot: format!("{:?}", info.id()),
        place: place(info),
        identity: Identity::new(info.vendor_id(), info.product_id(), info.serial_number()),
        manufacturer: info.manufacturer_string().map(clip),
        name: info.product_string().map(clip),
        class,
    }
}

#[cfg(target_os = "linux")]
fn place(info: &DeviceInfo) -> String {
    info.sysfs_path()
        .file_name()
        .map_or_else(String::new, |name| {
            format!("usb {}", name.to_string_lossy())
        })
}

#[cfg(target_os = "macos")]
fn place(info: &DeviceInfo) -> String {
    format!("location {:#010x}", info.location_id())
}

#[cfg(target_os = "windows")]
fn place(info: &DeviceInfo) -> String {
    clip(info.instance_id().to_string_lossy())
}
