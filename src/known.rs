//! The devices that belong to the owner, and the file they are kept in.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::device::{Device, Identity, clip};
use crate::error::Error;

/// A list that is longer than this is not a list of one person's devices.
pub const MAX_DEVICES: usize = 4096;
const MAX_BYTES: u64 = 1 << 20;
const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    version: u32,
    devices: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    identity: Identity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

impl Known {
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
        for device in devices {
            if self.devices.len() < MAX_DEVICES && !self.contains(&device.identity) {
                self.devices.push(Entry {
                    identity: device.identity.clone(),
                    name: Some(device.label())
                        .filter(|name| !name.is_empty())
                        .map(clip),
                });
            }
        }
        self.devices.len() - before
    }

    /// A device is known when its vendor, product and serial number are on the
    /// list. A device that has no serial number is known as its model.
    pub fn contains(&self, identity: &Identity) -> bool {
        self.devices.iter().any(|entry| entry.identity == *identity)
    }

    pub fn len(&self) -> usize {
        self.devices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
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

    /// Writes the list to a new file next to `path` and renames it into place, so
    /// that a kill leaves the old list or the new one. Readable by the owner only.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let fail = |error: io::Error| Error::Known {
            path: path.to_path_buf(),
            message: error.to_string(),
        };
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(directory).map_err(fail)?;
        let mut temporary: PathBuf = directory.to_path_buf();
        temporary.push(format!(".tripplug-{}.tmp", std::process::id()));
        let written = (|| {
            let mut file = create_private(&temporary)?;
            let text = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
            file.write_all(&text)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            fs::rename(&temporary, path)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written.map_err(fail)
    }
}

#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(spec: &str, name: Option<&str>) -> Device {
        Device {
            slot: spec.into(),
            place: String::new(),
            identity: spec.parse().unwrap(),
            manufacturer: None,
            name: name.map(Into::into),
            class: 0,
        }
    }

    #[test]
    fn knows_exactly_the_devices_it_was_given() {
        let known = Known::from_devices(&[device("1:2#a", Some("Mouse")), device("3:4", None)]);
        assert!(known.contains(&"1:2#a".parse().unwrap()));
        assert!(known.contains(&"3:4".parse().unwrap()));
        assert!(!known.contains(&"1:2#b".parse().unwrap()));
        assert!(!known.contains(&"1:2".parse().unwrap()));
        assert!(!known.contains(&"3:4#a".parse().unwrap()));
        assert!(!known.contains(&"5:6".parse().unwrap()));
    }

    #[test]
    fn adds_only_what_is_new_and_stops_at_the_limit() {
        let mut known = Known::from_devices(&[device("1:2", None)]);
        assert_eq!(known.add(&[device("1:2", None), device("1:3", None)]), 1);
        assert_eq!(known.len(), 2);
        let many: Vec<Device> = (0..MAX_DEVICES + 10)
            .map(|number| device(&format!("1:{number:x}"), None))
            .collect();
        known.add(&many);
        assert_eq!(known.len(), MAX_DEVICES);
    }

    #[test]
    fn saves_and_loads_the_same_list() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("deeper/known.json");
        let mut odd = device("1:2", Some("Mouse"));
        odd.identity = Identity::new(1, 2, Some("a\nb\u{202e}"));
        let known = Known::from_devices(&[odd, device("3:4", None)]);
        known.save(&path).unwrap();
        assert_eq!(Known::load(&path).unwrap(), Some(known));
        let names: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().collect();
        assert_eq!(names.len(), 1, "no temporary file stays");
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known.json");
        Known::from_devices(&[]).save(&path).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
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
        let many = format!(
            "{{\"version\":1,\"devices\":[{}]}}",
            vec![r#"{"vendor":1,"product":2}"#; MAX_DEVICES + 1].join(",")
        );
        for text in [
            "",
            "{",
            "[]",
            "{\"version\":2,\"devices\":[]}",
            "{\"version\":1}",
            "{\"version\":1,\"devices\":[{\"vendor\":70000,\"product\":1}]}",
            &big,
            &many,
        ] {
            fs::write(&path, text).unwrap();
            let error = Known::load(&path).unwrap_err().to_string();
            assert!(error.contains("known.json"), "{error}");
        }
    }

    #[test]
    fn a_directory_in_place_of_the_file_is_an_error_and_leaves_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known.json");
        fs::create_dir(&path).unwrap();
        assert!(Known::load(&path).is_err());
        assert!(Known::from_devices(&[]).save(&path).is_err());
        let names: Vec<_> = fs::read_dir(directory.path()).unwrap().collect();
        assert_eq!(names.len(), 1);
    }
}
