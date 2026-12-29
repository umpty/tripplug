//! The devices that belong to the owner, and the file they are kept in.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::device::{Device, Identity, Role, clip, escape, kinds};
use crate::error::Error;

/// A list that is longer than this is not a list of one person's devices.
pub const MAX_DEVICES: usize = 4096;
const MAX_BYTES: u64 = 1 << 20;
const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Known {
    version: u32,
    devices: Vec<Entry>,
}

/// A device as it was when it was learned.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawEntry")]
pub struct Entry {
    pub identity: Identity,
    pub name: Option<String>,
    /// The classes of the device and of all its functions.
    pub classes: Vec<u8>,
    pub hub: bool,
    /// How many devices with this identity were plugged in when it was learned.
    pub copies: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    vendor: u16,
    product: u16,
    serial: Option<String>,
    name: Option<String>,
    classes: Vec<u8>,
    hub: bool,
    copies: u32,
}

impl TryFrom<RawEntry> for Entry {
    type Error = String;

    fn try_from(raw: RawEntry) -> Result<Self, String> {
        let identity = Identity::checked(raw.vendor, raw.product, raw.serial)
            .map_err(|error| error.to_string())?;
        if raw.copies == 0 {
            return Err("a device was learned zero times".into());
        }
        Ok(Self {
            identity,
            name: raw.name,
            classes: raw.classes,
            hub: raw.hub,
            copies: raw.copies,
        })
    }
}

impl Serialize for Entry {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Out<'a> {
            vendor: u16,
            product: u16,
            serial: &'a Option<String>,
            name: &'a Option<String>,
            classes: &'a [u8],
            hub: bool,
            copies: u32,
        }
        Out {
            vendor: self.identity.vendor,
            product: self.identity.product,
            serial: &self.identity.serial,
            name: &self.name,
            classes: &self.classes,
            hub: self.hub,
            copies: self.copies,
        }
        .serialize(serializer)
    }
}

impl Entry {
    /// The identity and the functions, written out safely.
    pub fn describe(&self) -> String {
        let role = if self.hub { Role::Hub } else { Role::Device };
        format!("{}  {}", self.identity, kinds(&self.classes, role))
    }
}

impl Known {
    /// The devices that are plugged in, as the list of known ones. The computer's own
    /// controllers are not on it: they never act.
    pub fn from_devices(devices: &[Device]) -> Self {
        let mut known = Self {
            version: VERSION,
            devices: Vec::new(),
        };
        known.add(devices);
        known
    }

    /// Adds devices that are not on the list yet. Returns how many were new.
    pub fn add(&mut self, devices: &[Device]) -> usize {
        let before = self.devices.len();
        for device in devices
            .iter()
            .filter(|device| device.role != Role::Controller)
        {
            if self.devices.len() >= MAX_DEVICES || self.knows(device) {
                continue;
            }
            let copies = devices
                .iter()
                .filter(|other| {
                    other.identity == device.identity && other.classes == device.classes
                })
                .count();
            self.devices.push(Entry {
                identity: device.identity.clone(),
                name: Some(device.label())
                    .filter(|name| !name.is_empty())
                    .map(clip),
                classes: device.classes.clone(),
                hub: device.role == Role::Hub,
                copies: u32::try_from(copies).unwrap_or(u32::MAX),
            });
        }
        self.devices.len() - before
    }

    /// A device is known when its vendor, product, serial number and functions are all
    /// the ones that were learned. A device that has no serial number is known as its model.
    pub fn knows(&self, device: &Device) -> bool {
        self.devices
            .iter()
            .any(|entry| entry.identity == device.identity && entry.classes == device.classes)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.devices
    }

    pub fn len(&self) -> usize {
        self.devices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    /// What is on `self` and not on `other`, for telling what a new list drops.
    pub fn dropped_by(&self, other: &Known) -> Vec<String> {
        self.devices
            .iter()
            .filter(|entry| {
                !other
                    .devices
                    .iter()
                    .any(|new| new.identity == entry.identity && new.classes == entry.classes)
            })
            .map(Entry::describe)
            .collect()
    }

    /// Why a device cannot be a cord, or nothing. A cord has to be recognised without
    /// doubt: it has a serial number, it was learned once and not as one of several equal
    /// devices, and exactly one device with that identity is plugged in now.
    pub fn cord_problem(&self, cord: &Identity, present: &[Device]) -> Option<String> {
        self.cord_problem_for(cord, present, true)
    }

    /// Like `cord_problem`. A cord that is not plugged in yet is no problem when it need not
    /// be: a service starts with the computer, and arms the cord when it is seen.
    pub fn cord_problem_for(
        &self,
        cord: &Identity,
        present: &[Device],
        must_be_plugged: bool,
    ) -> Option<String> {
        let shown = escape(&cord.to_string());
        if cord.serial.is_none() {
            return Some(format!(
                "{shown} has no serial number, so every device of that model would count as the cord"
            ));
        }
        let Some(entry) = self.devices.iter().find(|entry| entry.identity == *cord) else {
            return Some(format!(
                "{shown} is not on the list of known devices: plug it in and run learn"
            ));
        };
        if entry.copies != 1 {
            return Some(format!(
                "{shown} was learned as {} devices that look the same, so one cannot be told from the others",
                entry.copies
            ));
        }
        match present
            .iter()
            .filter(|device| device.identity == *cord)
            .count()
        {
            1 => None,
            0 if !must_be_plugged => None,
            0 => Some(format!(
                "{shown} is not plugged in, so there is nothing to wear yet"
            )),
            count => Some(format!(
                "{count} devices that look like {shown} are plugged in, so one cannot be told from the others"
            )),
        }
    }

    /// Reads the list. `None` when there is no file.
    pub fn load(path: &Path) -> Result<Option<Self>, Error> {
        let fail = |message: String| Error::Known {
            path: path.to_path_buf(),
            message,
        };
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(fail(error.to_string())),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| fail(error.to_string()))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(fail("the file is larger than 1 MiB".into()));
        }
        let known: Self = serde_json::from_slice(&bytes)
            .map_err(|error| fail(format!("it is not a list of devices ({error})")))?;
        if known.version != VERSION {
            return Err(fail(format!(
                "it is of version {}, and this program reads version {VERSION}",
                known.version
            )));
        }
        if known.devices.len() > MAX_DEVICES {
            return Err(fail(format!("it holds more than {MAX_DEVICES} devices")));
        }
        Ok(Some(known))
    }

    /// Reads the list for a program that acts on it: there has to be one, it has to hold
    /// a device, and nobody else may be able to write to it.
    pub fn load_to_act(path: &Path) -> Result<Self, Error> {
        let fail = |message: &str| Error::Known {
            path: path.to_path_buf(),
            message: message.into(),
        };
        let known = Self::load(path)?
            .ok_or_else(|| fail("there is no list of known devices: run tripplug learn first, or every device is unknown"))?;
        if known.is_empty() {
            return Err(fail(
                "the list of known devices is empty: plug in your devices and run tripplug learn, or every device is unknown",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = fs::metadata(path).map_err(|error| fail(&error.to_string()))?;
            if meta.mode() & 0o022 != 0 {
                return Err(fail(
                    "others can write to this file, and could add their own device to it: remove that right (chmod 600)",
                ));
            }
        }
        Ok(known)
    }

    /// Writes the list to a new file next to `path` and renames it into place, so that a
    /// kill leaves the old list or the new one. A link is followed, so it stays a link.
    /// The list it replaces stays as `known.json.old`. Readable by the owner only.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let fail = |error: io::Error| Error::Known {
            path: path.to_path_buf(),
            message: error.to_string(),
        };
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let directory = target
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        fs::create_dir_all(&directory).map_err(fail)?;
        let mut temporary: PathBuf = directory.clone();
        temporary.push(format!(".tripplug-{}.tmp", std::process::id()));
        let written = (|| {
            let text = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
            if let Ok(old) = fs::read(&target) {
                let mut backup = target.clone().into_os_string();
                backup.push(".old");
                let mut file = create_private(Path::new(&backup), true)?;
                file.write_all(&old)?;
                file.sync_all()?;
            }
            let mut file = create_private(&temporary, false)?;
            file.write_all(&text)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            fs::rename(&temporary, &target)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written.map_err(fail)
    }
}

#[cfg(unix)]
fn create_private(path: &Path, replace: bool) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = fs::OpenOptions::new();
    options.write(true).mode(0o600);
    if replace {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    options.open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path, replace: bool) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true);
    if replace {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::tests::{device, identity};

    fn named(slot: &str, spec: &str, name: &str) -> Device {
        let mut one = device(slot, spec);
        one.name = Some(name.into());
        one
    }

    #[test]
    fn knows_exactly_the_devices_it_was_given() {
        let known = Known::from_devices(&[device("a", "1:2#a"), device("b", "3:4")]);
        assert!(known.knows(&device("x", "1:2#a")));
        assert!(known.knows(&device("x", "3:4")));
        assert!(!known.knows(&device("x", "1:2#b")));
        assert!(!known.knows(&device("x", "1:2")));
        assert!(!known.knows(&device("x", "3:4#a")));
        assert!(!known.knows(&device("x", "5:6")));
    }

    #[test]
    fn a_device_with_other_functions_is_not_the_known_one() {
        let known = Known::from_devices(&[device("a", "1:2#a")]);
        let mut other = device("a", "1:2#a");
        other.classes = vec![8];
        assert!(!known.knows(&other));
        other.classes = vec![3, 8];
        assert!(!known.knows(&other));
    }

    #[test]
    fn controllers_are_not_learned_and_hubs_are_stored_as_hubs() {
        let mut controller = device("usb1", "1d6b:2");
        controller.role = Role::Controller;
        let mut hub = device("1-1", "1a40:101");
        hub.role = Role::Hub;
        hub.classes = vec![9];
        let known = Known::from_devices(&[controller, hub]);
        assert_eq!(known.len(), 1);
        assert!(known.entries()[0].hub);
        assert!(known.entries()[0].describe().ends_with("hub"));
    }

    #[test]
    fn counts_equal_devices_and_refuses_them_as_a_cord() {
        let two = [
            device("a", "1:2#s"),
            device("b", "1:2#s"),
            device("c", "3:4#t"),
        ];
        let known = Known::from_devices(&two);
        assert_eq!(known.len(), 2);
        let copies: Vec<u32> = known.entries().iter().map(|entry| entry.copies).collect();
        assert_eq!(copies, [2, 1]);
        let problem = known.cord_problem(&identity("1:2#s"), &two).unwrap();
        assert!(
            problem.contains("2 devices that look the same"),
            "{problem}"
        );
        assert!(known.cord_problem(&identity("3:4#t"), &two).is_none());
    }

    #[test]
    fn a_cord_has_a_serial_number_is_known_and_is_plugged_in_once() {
        let present = [device("a", "1:2#s"), device("b", "3:4")];
        let known = Known::from_devices(&present);
        let reason =
            |text: &str, present: &[Device]| known.cord_problem(&identity(text), present).unwrap();
        assert!(reason("3:4", &present).contains("no serial number"));
        assert!(reason("9:9#x", &present).contains("not on the list"));
        assert!(reason("1:2#s", &[]).contains("not plugged in"));
        let twice = [device("a", "1:2#s"), device("c", "1:2#s")];
        assert!(reason("1:2#s", &twice).contains("2 devices that look like"));
        assert!(known.cord_problem(&identity("1:2#s"), &present).is_none());
    }

    #[test]
    fn adds_only_what_is_new_and_stops_at_the_limit() {
        let mut known = Known::from_devices(&[device("a", "1:2")]);
        assert_eq!(known.add(&[device("a", "1:2"), device("b", "1:3")]), 1);
        assert_eq!(known.len(), 2);
        let many: Vec<Device> = (0..MAX_DEVICES + 10)
            .map(|number| device("s", &format!("1:{number:x}")))
            .collect();
        known.add(&many);
        assert_eq!(known.len(), MAX_DEVICES);
    }

    #[test]
    fn names_what_a_new_list_drops() {
        let old = Known::from_devices(&[named("a", "1:2#a", "Mouse"), device("b", "3:4")]);
        let new = Known::from_devices(&[device("b", "3:4")]);
        assert_eq!(old.dropped_by(&new), ["0001:0002#a  keyboard or mouse"]);
        assert_eq!(new.dropped_by(&old), Vec::<String>::new());
    }

    #[test]
    fn saves_and_loads_the_same_list_and_keeps_the_old_one() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("deeper/known.json");
        let mut odd = device("a", "1:2");
        odd.identity = Identity::new(1, 2, Some("a\nb\u{202e}"));
        let known = Known::from_devices(&[odd, device("b", "3:4")]);
        known.save(&path).unwrap();
        assert_eq!(Known::load(&path).unwrap(), Some(known.clone()));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        let second = Known::from_devices(&[device("b", "9:9")]);
        second.save(&path).unwrap();
        let old = path.with_file_name("known.json.old");
        assert_eq!(Known::load(&old).unwrap(), Some(known));
        assert_eq!(Known::load(&path).unwrap(), Some(second));
    }

    #[cfg(unix)]
    #[test]
    fn the_files_are_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known.json");
        Known::from_devices(&[]).save(&path).unwrap();
        Known::from_devices(&[device("a", "1:2")])
            .save(&path)
            .unwrap();
        for name in ["known.json", "known.json.old"] {
            let mode = fs::metadata(directory.path().join(name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_stays_a_link() {
        let directory = tempfile::tempdir().unwrap();
        let real = directory.path().join("real.json");
        let link = directory.path().join("known.json");
        Known::from_devices(&[]).save(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        Known::from_devices(&[device("a", "1:2")])
            .save(&link)
            .unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(Known::load(&real).unwrap().unwrap().len(), 1);
    }

    #[test]
    fn a_missing_file_is_no_list() {
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(Known::load(&directory.path().join("none")).unwrap(), None);
    }

    #[test]
    fn refuses_a_file_that_is_not_a_list() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known.json");
        let big = format!("{{\"version\":1,\"devices\":[]}}{}", " ".repeat(1 << 20));
        let entry = r#"{"vendor":1,"product":2,"serial":null,"name":null,"classes":[3],"hub":false,"copies":1}"#;
        let many = format!(
            "{{\"version\":1,\"devices\":[{}]}}",
            vec![entry; MAX_DEVICES + 1].join(",")
        );
        let misspelt = entry.replace("serial", "Serial");
        let extra = entry.replace("\"copies\":1", "\"copies\":1,\"action\":\"off\"");
        let empty_serial = entry.replace("\"serial\":null", "\"serial\":\"\"");
        let zero = entry.replace("\"copies\":1", "\"copies\":0");
        let missing = entry.replace(",\"hub\":false", "");
        let wrap = |entry: &str| format!("{{\"version\":1,\"devices\":[{entry}]}}");
        for text in [
            String::new(),
            "{".into(),
            "[]".into(),
            "{\"version\":2,\"devices\":[]}".into(),
            "{\"version\":1}".into(),
            "{\"version\":1,\"devices\":[],\"unknown\":\"off\"}".into(),
            "{\"version\":1,\"devices\":[{\"vendor\":70000,\"product\":1}]}".into(),
            big,
            many,
            wrap(&misspelt),
            wrap(&extra),
            wrap(&empty_serial),
            wrap(&zero),
            wrap(&missing),
        ] {
            fs::write(&path, &text).unwrap();
            let error = Known::load(&path).unwrap_err().to_string();
            assert!(error.contains("known.json"), "{error}");
        }
        fs::write(&path, wrap(entry)).unwrap();
        assert_eq!(Known::load(&path).unwrap().unwrap().len(), 1);
    }

    #[test]
    fn a_list_to_act_on_exists_holds_a_device_and_is_private() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known.json");
        assert!(
            Known::load_to_act(&path)
                .unwrap_err()
                .to_string()
                .contains("run tripplug learn")
        );
        Known::from_devices(&[]).save(&path).unwrap();
        assert!(
            Known::load_to_act(&path)
                .unwrap_err()
                .to_string()
                .contains("is empty")
        );
        Known::from_devices(&[device("a", "1:2")])
            .save(&path)
            .unwrap();
        assert!(Known::load_to_act(&path).is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
            assert!(
                Known::load_to_act(&path)
                    .unwrap_err()
                    .to_string()
                    .contains("others can write")
            );
            for mode in [0o620, 0o660, 0o664, 0o602] {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
                assert!(
                    Known::load_to_act(&path).is_err(),
                    "{mode:o} is writable by the group or by others"
                );
            }
            fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
            assert!(Known::load_to_act(&path).is_ok());
        }
    }

    #[test]
    fn a_directory_in_place_of_the_file_is_an_error_and_leaves_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known.json");
        fs::create_dir(&path).unwrap();
        assert!(Known::load(&path).is_err());
        assert!(Known::from_devices(&[]).save(&path).is_err());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
