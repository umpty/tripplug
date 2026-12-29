//! The log of `on`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::SystemTime;

use crate::files::append_private;
use crate::report::time;

const MAX_LOG: u64 = 1 << 20;
/// The log of `on`: a line each, with the time, in a file of the owner only, that is
/// started again when it is 1 MiB.
pub struct Log {
    path: PathBuf,
    written: u64,
    failed: bool,
}

impl Log {
    pub fn open(path: PathBuf) -> Self {
        let written = fs::metadata(&path).map_or(0, |meta| meta.len());
        Self {
            path,
            written,
            failed: false,
        }
    }

    /// Adds a line. Returns an error text the first time that it cannot.
    pub fn line(&mut self, text: &str, at: SystemTime) -> Option<String> {
        if self.written > MAX_LOG {
            let mut old = self.path.clone().into_os_string();
            old.push(".1");
            let _ = fs::rename(&self.path, old);
            self.written = 0;
        }
        let line = format!("{} {}\n", time(at), text.replace('\n', " "));
        let result = (|| {
            if let Some(directory) = self.path.parent() {
                fs::create_dir_all(directory)?;
            }
            append_private(&self.path)?.write_all(line.as_bytes())
        })();
        match result {
            Ok(()) => {
                self.written += line.len() as u64;
                None
            }
            Err(error) if !self.failed => {
                self.failed = true;
                Some(format!(
                    "cannot write the log {}: {error}",
                    self.path.display()
                ))
            }
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn the_log_adds_lines_and_starts_again_when_it_is_full() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sub/log");
        let mut log = Log::open(path.clone());
        assert_eq!(log.line("one\ntwo", at(1_798_545_601)), None);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text, "2026-12-29T12:00:01.000Z one two\n");
        log.written = MAX_LOG + 1;
        log.line("three", at(1_798_545_602));
        assert!(
            fs::read_to_string(directory.path().join("sub/log.1"))
                .unwrap()
                .contains("one two")
        );
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
    }

    #[test]
    fn a_log_that_cannot_be_written_says_so_once() {
        let directory = tempfile::tempdir().unwrap();
        let mut log = Log::open(directory.path().to_path_buf());
        assert!(log.line("x", at(1)).is_some());
        assert!(log.line("x", at(2)).is_none());
    }
}
