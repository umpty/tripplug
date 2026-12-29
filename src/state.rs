//! What `on` leaves for `status`: that it runs, and when it last saw the list of devices.
//! And its log.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::files::{append_private, read_limited, write_private};
use crate::probe;
use crate::report::time;

const MAX_LOG: u64 = 1 << 20;
/// How often the sign of life is written at most.
pub const BEAT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub pid: u32,
    pub started: u64,
    /// When the list of devices was last read, in seconds since 1970.
    pub seen: u64,
    /// Whether the last look failed.
    pub blind: bool,
    pub rescan: u64,
    pub rules: String,
}

fn seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl State {
    pub fn new(rules: String, rescan: Duration, now: SystemTime) -> Self {
        Self {
            pid: std::process::id(),
            started: seconds(now),
            seen: seconds(now),
            blind: false,
            rescan: rescan.as_secs(),
            rules,
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let fail = |message: String| Error::File {
            path: path.to_path_buf(),
            message,
        };
        let text = serde_json::to_vec(self).map_err(|error| fail(error.to_string()))?;
        write_private(path, &text).map_err(|error| fail(error.to_string()))
    }

    pub fn load(path: &Path) -> Result<Option<Self>, Error> {
        let fail = |message: String| Error::File {
            path: path.to_path_buf(),
            message,
        };
        let Some(bytes) = read_limited(path, 1 << 16).map_err(|error| fail(error.to_string()))?
        else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| fail(format!("it is not a state file ({error})")))
    }

    pub fn mark(&mut self, seen: SystemTime, blind: bool) {
        self.seen = seconds(seen);
        self.blind = blind;
    }
}

/// What the system says about the watching that `State` tells of.
#[derive(Debug, PartialEq, Eq)]
pub enum Health {
    /// The process is there and has looked at the devices lately.
    Running,
    /// The process is there, and has not looked for too long, or cannot look.
    Stuck(String),
    /// No such process, or it is another program.
    NotRunning(String),
}

impl State {
    /// Asks the system whether the process exists, and holds the last look against the clock.
    pub fn health(&self, now: SystemTime, is_it: impl Fn(u32) -> Option<bool>) -> Health {
        if is_it(self.pid) == Some(false) {
            return Health::NotRunning(format!(
                "no process {} that is this program: it was stopped, or the computer was restarted",
                self.pid
            ));
        }
        let ago = seconds(now).saturating_sub(self.seen);
        let limit = self.rescan * 3 + 30;
        if self.blind {
            Health::Stuck(format!(
                "it cannot read the list of devices, and last could {ago} s ago"
            ))
        } else if ago > limit {
            Health::Stuck(format!(
                "it last read the list of devices {ago} s ago, more than {limit} s"
            ))
        } else {
            Health::Running
        }
    }
}

/// The real question about a process.
pub fn is_this_program(pid: u32) -> Option<bool> {
    probe::is_tripplug(pid)
}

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
    use super::*;

    fn state() -> State {
        State {
            pid: 42,
            started: 1000,
            seen: 1000,
            blind: false,
            rescan: 10,
            rules: "unknown -> lock".into(),
        }
    }

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn saves_and_loads() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.json");
        assert_eq!(State::load(&path).unwrap(), None);
        state().save(&path).unwrap();
        assert_eq!(State::load(&path).unwrap(), Some(state()));
        fs::write(&path, "x").unwrap();
        assert!(
            State::load(&path)
                .unwrap_err()
                .to_string()
                .contains("state.json")
        );
    }

    #[test]
    fn running_needs_a_process_that_is_this_program_and_a_recent_look() {
        let mut state = state();
        assert_eq!(state.health(at(1050), |_| Some(true)), Health::Running);
        assert_eq!(state.health(at(1050), |_| None), Health::Running);
        assert!(matches!(
            state.health(at(1050), |_| Some(false)),
            Health::NotRunning(_)
        ));
        assert!(matches!(
            state.health(at(1061), |_| Some(true)),
            Health::Stuck(_)
        ));
        assert_eq!(state.health(at(1060), |_| Some(true)), Health::Running);
        state.mark(at(1100), true);
        assert!(
            matches!(state.health(at(1101), |_| Some(true)), Health::Stuck(why) if why.contains("cannot read"))
        );
        state.mark(at(1100), false);
        assert_eq!(state.health(at(1101), |_| Some(true)), Health::Running);
    }

    #[test]
    fn a_new_state_names_this_process() {
        let state = State::new("r".into(), Duration::from_secs(10), at(5));
        assert_eq!(
            (state.pid, state.started, state.seen),
            (std::process::id(), 5, 5)
        );
        let _ = is_this_program(state.pid);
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
