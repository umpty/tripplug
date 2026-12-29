//! Small files of this program, written whole or not at all, readable by the owner only.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Writes `bytes` to a new file next to `path` and renames it into place.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let directory = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(directory)?;
    let temporary = directory.join(format!(".tripplug-{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = create_new_private(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, &target)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Reads a file of at most `limit` bytes. `None` when there is no file.
pub fn read_limited(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other(format!(
            "the file is larger than {limit} bytes"
        )));
    }
    Ok(Some(bytes))
}

#[cfg(unix)]
pub fn create_new_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
pub fn create_new_private(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// Opens a file to add to, readable by the owner only.
#[cfg(unix)]
pub fn append_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
pub fn append_private(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new().append(true).create(true).open(path)
}

/// Removes what the service leaves: the small file for `status` always, the rest only with
/// `all`. Says what stays.
pub fn clear_state(files: &[PathBuf], control: &Path, all: bool) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    let take = |file: &Path| match fs::remove_file(file) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("{}: {error}", file.display())),
    };
    if take(control)? {
        lines.push(format!("removed {}", control.display()));
    }
    let mut stays = false;
    for file in files.iter().filter(|file| file.exists()) {
        if all {
            if take(file)? {
                lines.push(format!("removed {}", file.display()));
            }
        } else {
            stays = true;
            lines.push(format!("stays: {}", file.display()));
        }
    }
    if stays {
        lines.push("tripplug service remove --all removes these too".into());
    }
    if all {
        let mut parents: Vec<&Path> = files.iter().filter_map(|file| file.parent()).collect();
        parents.extend(control.parent());
        parents.sort();
        parents.dedup();
        for parent in parents {
            if fs::remove_dir(parent).is_ok() {
                lines.push(format!("removed {}", parent.display()));
            }
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_whole_and_leaves_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("deeper/x.json");
        write_private(&path, b"one").unwrap();
        write_private(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn a_failed_write_leaves_no_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("x");
        fs::create_dir(&path).unwrap();
        assert!(write_private(&path, b"x").is_err());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn reads_up_to_the_limit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("x");
        assert_eq!(read_limited(&path, 10).unwrap(), None);
        fs::write(&path, b"1234567890").unwrap();
        assert_eq!(read_limited(&path, 10).unwrap().unwrap().len(), 10);
        fs::write(&path, b"12345678901").unwrap();
        assert!(read_limited(&path, 10).is_err());
    }

    #[test]
    fn appends_privately() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log");
        for text in ["a", "b"] {
            append_private(&path)
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        }
        assert_eq!(fs::read(&path).unwrap(), b"ab");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn with_all_the_empty_directories_go_too_and_a_directory_with_something_else_stays() {
        let directory = tempfile::tempdir().unwrap();
        let (config, state) = (directory.path().join("cfg"), directory.path().join("state"));
        fs::create_dir(&config).unwrap();
        fs::create_dir(&state).unwrap();
        let files = vec![config.join("known.json"), state.join("tripplug.log")];
        let control = state.join("control.json");
        for file in files.iter().chain([&control]) {
            fs::write(file, "x").unwrap();
        }
        fs::write(config.join("somebody-elses.txt"), "x").unwrap();
        let lines = clear_state(&files, &control, true).unwrap();
        assert!(!state.exists(), "empty: {lines:?}");
        assert!(config.exists(), "something else is in it");
        assert!(config.join("somebody-elses.txt").exists());
        let kept = clear_state(&files, &control, false).unwrap();
        assert_eq!(kept, Vec::<String>::new());
    }

    #[test]
    fn removing_names_what_stays_and_removes_it_only_with_all_and_the_control_file_always() {
        let directory = tempfile::tempdir().unwrap();
        let files: Vec<PathBuf> = ["known.json", "settings.json", "tripplug.log"]
            .iter()
            .map(|name| directory.path().join(name))
            .collect();
        let control = directory.path().join("control.json");
        for file in files.iter().chain([&control]) {
            fs::write(file, "x").unwrap();
        }
        let lines = clear_state(&files, &control, false).unwrap();
        assert!(!control.exists(), "the small file always goes");
        assert!(files.iter().all(|file| file.exists()));
        for file in &files {
            assert!(
                lines
                    .iter()
                    .any(|line| line.starts_with("stays")
                        && line.contains(&file.display().to_string())),
                "{lines:?}"
            );
        }
        assert!(lines.iter().any(|line| line.contains("--all")));
        let lines = clear_state(&files, &control, true).unwrap();
        assert!(files.iter().all(|file| !file.exists()));
        assert!(
            lines.iter().all(|line| !line.starts_with("stays")),
            "{lines:?}"
        );
        assert_eq!(
            clear_state(&files, &control, true).unwrap(),
            Vec::<String>::new()
        );
    }
}
