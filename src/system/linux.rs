//! Linux: the devices are read from sysfs, and the notices come from the kernel and udev.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use crate::device::{Device, Identity, Role, clip, is_controller_place};
use crate::error::Error;
use crate::monitor::{Notice, Reading, Source, Unreadable};

const SYSFS: &str = "/sys/bus/usb/devices";

/// Where the devices are listed. A build for testing can be pointed at a made up tree; a
/// build for use cannot.
fn sysfs() -> PathBuf {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("TRIPPLUG_USB_ROOT") {
        return PathBuf::from(path);
    }
    PathBuf::from(SYSFS)
}

pub struct System {
    root: PathBuf,
    notices: Receiver<Notice>,
    alive: Arc<AtomicBool>,
}

impl System {
    /// Starts listening. Call this before the first look at the list.
    pub fn open() -> Result<Self, Error> {
        let (sender, notices) = mpsc::channel();
        let alive = Arc::new(AtomicBool::new(true));
        super::netlink::listen(sender, Arc::clone(&alive)).map_err(Error::Watch)?;
        Ok(Self {
            root: sysfs(),
            notices,
            alive,
        })
    }
}

impl Source for System {
    fn look(&mut self) -> Result<Vec<Reading>, Error> {
        read_all(&self.root)
    }

    fn wait(&mut self, timeout: Duration) -> Result<Option<Notice>, Error> {
        Ok(wait_for(&self.notices, &self.alive, timeout))
    }

    fn notices_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }
}

/// The devices that are plugged in now.
/// The next notice, waiting at most `timeout`. When nobody sends any more it says so and
/// waits the time out, so that the caller does not spin.
fn wait_for(notices: &Receiver<Notice>, alive: &AtomicBool, timeout: Duration) -> Option<Notice> {
    match notices.recv_timeout(timeout) {
        Ok(notice) => Some(notice),
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => {
            alive.store(false, Ordering::Relaxed);
            std::thread::sleep(timeout);
            None
        }
    }
}

pub fn list() -> Result<Vec<Reading>, Error> {
    read_all(&sysfs())
}

/// What may make the notices miss a change on this machine, or none.
pub fn caveat() -> Option<&'static str> {
    None
}

/// Every device that sysfs lists, read completely or named as not readable.
pub(super) fn read_all(root: &Path) -> Result<Vec<Reading>, Error> {
    let entries = fs::read_dir(root).map_err(|error| {
        Error::List(format!(
            "{}: {error}. Without it the USB devices cannot be seen",
            root.display()
        ))
    })?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| Error::List(format!("{}: {error}", root.display())))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.contains(':') {
            names.push(name);
        }
    }
    names.sort();
    Ok(names.iter().map(|name| read_one(root, name)).collect())
}

fn read_one(root: &Path, name: &str) -> Reading {
    let dir = root.join(name);
    let vendor = hex(&dir, "idVendor");
    let product = hex(&dir, "idProduct");
    match describe(&dir, name, &vendor, &product) {
        Ok(device) => Reading::Read(device),
        Err(why) => Reading::Unread(Unreadable {
            slot: name.into(),
            place: format!("usb {name}"),
            vendor: vendor.ok(),
            product: product.ok(),
            why,
        }),
    }
}

fn describe(
    dir: &Path,
    name: &str,
    vendor: &Result<u16, String>,
    product: &Result<u16, String>,
) -> Result<Device, String> {
    let (vendor, product) = (vendor.clone()?, product.clone()?);
    let class = u8::try_from(hex(dir, "bDeviceClass")?)
        .map_err(|_| "bDeviceClass is too large".to_string())?;
    let serial = text(dir, "serial")?;
    let manufacturer = text(dir, "manufacturer")?;
    let product_name = text(dir, "product")?;
    let functions = interface_classes(dir, name)?;
    let mut classes: Vec<u8> = functions.iter().map(|(class, _)| *class).collect();
    if class != 0 && class != 0xef {
        classes.push(class);
    }
    classes.sort_unstable();
    classes.dedup();
    // What the system itself uses as one: the name of a root hub, and a hub that the system's
    // own driver of hubs runs on every function of. What a device says about itself is not.
    let is_hub = (class == 9 || class == 0)
        && !functions.is_empty()
        && functions
            .iter()
            .all(|(class, driver_is_hub)| *class == 9 && *driver_is_hub);
    let role = if is_controller_place(name) {
        Role::Controller
    } else if is_hub {
        Role::Hub
    } else {
        Role::Device
    };
    Ok(Device {
        slot: name.into(),
        place: format!("usb {name}"),
        identity: Identity::new(vendor, product, serial.as_deref()),
        manufacturer: manufacturer.as_deref().map(clip),
        name: product_name.as_deref().map(clip),
        classes,
        role,
    })
}

/// The classes of all interfaces. A device that is still being set up is not complete.
/// Each with whether the driver of hubs of the system runs on it.
fn interface_classes(dir: &Path, name: &str) -> Result<Vec<(u8, bool)>, String> {
    let wanted: usize = text(dir, "bNumInterfaces")?
        .ok_or("it is not configured yet, or the system holds it back")?
        .trim()
        .parse()
        .map_err(|_| "bNumInterfaces is not a number".to_string())?;
    // The interface of a root hub is `1-0:1.0` in the directory `usb1`.
    let prefix = match name.strip_prefix("usb") {
        Some(bus) => format!("{bus}-0:"),
        None => format!("{name}:"),
    };
    let mut classes = Vec::new();
    let mut found = 0;
    for entry in fs::read_dir(dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            found += 1;
            let class = u8::try_from(hex(&entry.path(), "bInterfaceClass")?)
                .map_err(|_| "bInterfaceClass is too large".to_string())?;
            let driver = fs::read_link(entry.path().join("driver"))
                .is_ok_and(|target| target.file_name().is_some_and(|name| name == "hub"));
            classes.push((class, driver));
        }
    }
    if found != wanted {
        return Err(format!("{found} of its {wanted} functions are there"));
    }
    Ok(classes)
}

/// The text of an attribute without its line break. None when there is no such attribute.
fn text(dir: &Path, file: &str) -> Result<Option<String>, String> {
    match fs::read(dir.join(file)) {
        Ok(bytes) => {
            let mut text = String::from_utf8(bytes).map_err(|_| format!("{file} is not text"))?;
            if text.ends_with('\n') {
                text.pop();
            }
            Ok(Some(text))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{file}: {error}")),
    }
}

fn hex(dir: &Path, file: &str) -> Result<u16, String> {
    let text = text(dir, file)?.ok_or_else(|| format!("{file} is missing"))?;
    u16::from_str_radix(text.trim(), 16).map_err(|_| format!("{file} is not a number"))
}

#[cfg(test)]
pub(super) mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    use super::*;

    #[test]
    fn waiting_for_a_notice_takes_the_time_given_when_there_is_none() {
        let (sender, receiver) = mpsc::channel();
        let alive = AtomicBool::new(true);
        let started = Instant::now();
        assert_eq!(
            wait_for(&receiver, &alive, Duration::from_millis(150)),
            None
        );
        assert!(started.elapsed() >= Duration::from_millis(140));
        assert!(alive.load(Ordering::Relaxed));
        sender
            .send(Notice {
                added: true,
                slot: None,
                vendor: None,
                product: None,
            })
            .unwrap();
        assert!(wait_for(&receiver, &alive, Duration::from_secs(5)).is_some());
        drop(sender);
        let started = Instant::now();
        assert_eq!(
            wait_for(&receiver, &alive, Duration::from_millis(150)),
            None
        );
        assert!(
            started.elapsed() >= Duration::from_millis(140),
            "no spinning"
        );
        assert!(!alive.load(Ordering::Relaxed));
    }

    /// A tree like sysfs, in a directory of its own.
    pub(in crate::system) struct Tree(pub(in crate::system) tempfile::TempDir);

    impl Tree {
        pub(in crate::system) fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        pub(in crate::system) fn device(
            &self,
            name: &str,
            vendor: &str,
            product: &str,
            extra: &[(&str, &str)],
            interfaces: &[&str],
        ) {
            let dir = self.0.path().join(name);
            fs::create_dir_all(&dir).unwrap();
            let attributes = [
                ("idVendor", vendor),
                ("idProduct", product),
                ("bDeviceClass", "00"),
                ("bNumInterfaces", &format!(" {}", interfaces.len())),
            ];
            for (file, value) in attributes.iter().chain(extra) {
                fs::write(dir.join(file), format!("{value}\n")).unwrap();
            }
            for (number, class) in interfaces.iter().enumerate() {
                let bus = name
                    .strip_prefix("usb")
                    .map_or_else(|| name.to_string(), |bus| format!("{bus}-0"));
                let interface = dir.join(format!("{bus}:1.{number}"));
                fs::create_dir_all(&interface).unwrap();
                fs::write(interface.join("bInterfaceClass"), format!("{class}\n")).unwrap();
                fs::create_dir_all(self.0.path().join(format!("{name}:1.{number}"))).unwrap();
            }
        }

        /// The driver of hubs runs on this function of the device.
        pub(in crate::system) fn hub_driver(&self, name: &str, number: usize) {
            let interface = self.0.path().join(name).join(format!("{name}:1.{number}"));
            std::os::unix::fs::symlink("../../../../bus/usb/drivers/hub", interface.join("driver"))
                .unwrap();
        }

        pub(in crate::system) fn read(&self) -> Vec<Reading> {
            read_all(self.0.path()).unwrap()
        }
    }

    fn only(tree: &Tree) -> Reading {
        let mut all = tree.read();
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }

    #[test]
    fn reads_a_device_completely() {
        let tree = Tree::new();
        tree.device(
            "1-2.3",
            "046d",
            "c077",
            &[
                ("serial", "S 1"),
                ("manufacturer", "Logi"),
                ("product", "Mouse"),
            ],
            &["03", "08"],
        );
        let Reading::Read(device) = only(&tree) else {
            panic!("not read");
        };
        assert_eq!(device.slot, "1-2.3");
        assert_eq!(device.place, "usb 1-2.3");
        assert_eq!(device.identity.to_string(), "046d:c077#S\\u{20}1");
        assert_eq!(device.classes, [3, 8]);
        assert_eq!(device.role, Role::Device);
        assert_eq!(device.label(), "\"Logi Mouse\"");
    }

    #[test]
    fn a_hub_a_controller_and_the_class_of_the_device_itself() {
        let tree = Tree::new();
        tree.device("1-1", "1a40", "0101", &[("bDeviceClass", "09")], &["09"]);
        tree.hub_driver("1-1", 0);
        tree.device(
            "usb5",
            "1d6b",
            "0003",
            &[("bDeviceClass", "09"), ("serial", "0000:3a:00.0")],
            &["09"],
        );
        tree.device(
            "1-3",
            "1234",
            "0001",
            &[("bDeviceClass", "ef")],
            &["0e", "01"],
        );
        let all = tree.read();
        let roles: Vec<(String, Role, Vec<u8>)> = all
            .iter()
            .filter_map(|reading| match reading {
                Reading::Read(device) => {
                    Some((device.slot.clone(), device.role, device.classes.clone()))
                }
                Reading::Unread(_) => None,
            })
            .collect();
        assert_eq!(
            roles,
            [
                ("1-1".to_string(), Role::Hub, vec![9]),
                ("1-3".to_string(), Role::Device, vec![1, 14]),
                ("usb5".to_string(), Role::Controller, vec![9]),
            ]
        );
    }

    #[test]
    fn a_hub_is_what_the_system_runs_its_driver_of_hubs_on_and_not_what_a_device_says() {
        let tree = Tree::new();
        // says it is a hub, with a keyboard function as well
        tree.device(
            "1-1",
            "1111",
            "0001",
            &[("bDeviceClass", "09")],
            &["09", "03"],
        );
        tree.hub_driver("1-1", 0);
        // says it is a hub, and nothing runs the driver of hubs on it
        tree.device("1-2", "1111", "0002", &[("bDeviceClass", "09")], &["09"]);
        // a hub of which only one of two functions has the driver
        tree.device(
            "1-3",
            "1111",
            "0003",
            &[("bDeviceClass", "09")],
            &["09", "09"],
        );
        tree.hub_driver("1-3", 0);
        // a real hub
        tree.device("1-4", "1111", "0004", &[("bDeviceClass", "09")], &["09"]);
        tree.hub_driver("1-4", 0);
        let roles: Vec<(String, Role)> = tree
            .read()
            .into_iter()
            .filter_map(|reading| match reading {
                Reading::Read(device) => Some((device.slot, device.role)),
                Reading::Unread(_) => None,
            })
            .collect();
        assert_eq!(
            roles,
            [
                ("1-1".to_string(), Role::Device),
                ("1-2".to_string(), Role::Device),
                ("1-3".to_string(), Role::Device),
                ("1-4".to_string(), Role::Hub),
            ]
        );
    }

    #[test]
    fn a_root_hub_is_a_controller_by_its_name_whatever_it_says() {
        let tree = Tree::new();
        tree.device("usb3", "1d6b", "0002", &[("bDeviceClass", "00")], &["03"]);
        tree.device("usbx", "1d6b", "0002", &[("bDeviceClass", "09")], &["09"]);
        let roles: Vec<(String, Role)> = tree
            .read()
            .into_iter()
            .filter_map(|reading| match reading {
                Reading::Read(device) => Some((device.slot, device.role)),
                Reading::Unread(_) => None,
            })
            .collect();
        assert_eq!(roles[0], ("usb3".to_string(), Role::Controller));
        assert_eq!(roles[1].1, Role::Device);
    }

    #[test]
    fn the_interface_of_a_root_hub_has_the_name_of_the_bus() {
        let tree = Tree::new();
        let dir = tree.0.path().join("usb1");
        fs::create_dir_all(dir.join("1-0:1.0")).unwrap();
        for (file, text) in [
            ("idVendor", "1d6b"),
            ("idProduct", "0002"),
            ("bDeviceClass", "09"),
            ("bNumInterfaces", " 1"),
        ] {
            fs::write(dir.join(file), format!("{text}\n")).unwrap();
        }
        fs::write(dir.join("1-0:1.0/bInterfaceClass"), "09\n").unwrap();
        let Reading::Read(device) = only(&tree) else {
            panic!("a root hub cannot be read");
        };
        assert_eq!((device.role, device.classes), (Role::Controller, vec![9]));
    }

    #[test]
    fn interfaces_of_a_device_are_not_devices_of_their_own() {
        let tree = Tree::new();
        tree.device("1-1", "1", "2", &[], &["03", "03"]);
        assert_eq!(tree.read().len(), 1);
    }

    #[test]
    fn a_missing_or_wrong_attribute_makes_the_device_unreadable_and_says_which() {
        for (what, change) in [
            ("idVendor", None),
            ("idProduct", Some("zz")),
            ("bDeviceClass", None),
            ("bNumInterfaces", None),
            ("bNumInterfaces", Some("x")),
        ] {
            let tree = Tree::new();
            tree.device("1-1", "046d", "c077", &[], &["03"]);
            let file = tree.0.path().join("1-1").join(what);
            match change {
                None => fs::remove_file(&file).unwrap(),
                Some(text) => fs::write(&file, text).unwrap(),
            }
            let Reading::Unread(unreadable) = only(&tree) else {
                panic!("{what} read");
            };
            assert_eq!(unreadable.slot, "1-1");
            assert_eq!(unreadable.place, "usb 1-1");
            assert!(!unreadable.why.is_empty(), "{what}");
            assert_eq!(
                unreadable.vendor,
                if what == "idVendor" {
                    None
                } else {
                    Some(0x46d)
                },
                "{what}"
            );
        }
    }

    #[test]
    fn a_device_that_is_still_being_set_up_is_not_complete() {
        let tree = Tree::new();
        tree.device("1-1", "046d", "c077", &[], &["03", "03"]);
        fs::remove_dir_all(tree.0.path().join("1-1/1-1:1.1")).unwrap();
        let Reading::Unread(unreadable) = only(&tree) else {
            panic!("read");
        };
        assert!(unreadable.why.contains("1 of its 2"), "{}", unreadable.why);
    }

    #[test]
    fn a_serial_number_that_cannot_be_read_is_not_a_device_without_one() {
        let tree = Tree::new();
        tree.device("1-1", "046d", "c077", &[("serial", "S")], &["03"]);
        fs::write(tree.0.path().join("1-1/serial"), b"\xff\xfe").unwrap();
        assert!(matches!(only(&tree), Reading::Unread(_)));
        fs::remove_file(tree.0.path().join("1-1/serial")).unwrap();
        fs::create_dir(tree.0.path().join("1-1/serial")).unwrap();
        let Reading::Unread(unreadable) = only(&tree) else {
            panic!("read");
        };
        assert!(unreadable.why.starts_with("serial"), "{}", unreadable.why);
        fs::remove_dir(tree.0.path().join("1-1/serial")).unwrap();
        let Reading::Read(device) = only(&tree) else {
            panic!("unread");
        };
        assert_eq!(device.identity.serial, None);
    }

    #[test]
    fn a_name_that_is_not_text_makes_the_device_unreadable() {
        let tree = Tree::new();
        tree.device("1-1", "046d", "c077", &[("product", "x")], &["03"]);
        fs::write(tree.0.path().join("1-1/product"), b"\xff").unwrap();
        assert!(matches!(only(&tree), Reading::Unread(_)));
    }

    #[test]
    fn a_file_that_may_not_be_read_makes_the_device_unreadable() {
        let tree = Tree::new();
        tree.device("1-1", "046d", "c077", &[("serial", "S")], &["03"]);
        let file = tree.0.path().join("1-1/serial");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&file).is_err() {
            assert!(matches!(only(&tree), Reading::Unread(_)));
        }
    }

    #[test]
    fn a_list_that_cannot_be_read_is_an_error_that_names_the_place() {
        let tree = Tree::new();
        let missing = tree.0.path().join("none");
        let error = read_all(&missing).unwrap_err().to_string();
        assert!(error.contains("none"), "{error}");
    }

    #[test]
    fn an_empty_list_is_a_list() {
        assert_eq!(Tree::new().read(), []);
    }

    #[test]
    fn long_names_are_cut() {
        let tree = Tree::new();
        tree.device("1-1", "1", "2", &[("product", &"x".repeat(1000))], &["03"]);
        let Reading::Read(device) = only(&tree) else {
            panic!();
        };
        assert_eq!(
            device.name.unwrap().chars().count(),
            crate::device::MAX_TEXT
        );
    }

    #[test]
    fn the_caveat_is_none() {
        assert_eq!(caveat(), None);
    }
}
