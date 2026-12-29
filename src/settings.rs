//! What the user decided: whether switching off is allowed, how the system is told to lock
//! and to switch off, and a pause.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::files::{read_limited, write_private};

const MAX_BYTES: u64 = 1 << 16;
const MAX_ALTERNATIVES: usize = 8;
const MAX_ARGUMENT: usize = 1024;
/// The longest pause there is.
pub const MAX_PAUSE: Duration = Duration::from_hours(12);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default = "version")]
    version: u32,
    #[serde(default)]
    off: Off,
    #[serde(default)]
    pub commands: Commands,
}

fn version() -> u32 {
    1
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Off {
    allowed: bool,
    /// When the user confirmed it, in seconds since 1970.
    confirmed: Option<u64>,
}

/// Commands that replace the ones of the system. Each list is tried in order until one
/// of them works. Each command is a program and its arguments, never a line for a shell.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Commands {
    #[serde(default)]
    pub lock: Vec<Vec<String>>,
    #[serde(default)]
    pub off: Vec<Vec<String>>,
}

impl Settings {
    /// Reads the settings. Nothing is decided when there is no file.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let fail = |message: String| Error::File {
            path: path.to_path_buf(),
            message,
        };
        let Some(bytes) = read_limited(path, MAX_BYTES).map_err(|error| fail(error.to_string()))?
        else {
            return Ok(Self::default());
        };
        let settings: Self = serde_json::from_slice(&bytes)
            .map_err(|error| fail(format!("it is not a file of settings ({error})")))?;
        if settings.version != 1 {
            return Err(fail(format!(
                "it is of version {}, and this program reads version 1",
                settings.version
            )));
        }
        for list in [&settings.commands.lock, &settings.commands.off] {
            if list.len() > MAX_ALTERNATIVES
                || list.iter().any(|command| {
                    command.is_empty()
                        || command[0].is_empty()
                        || command.iter().any(|argument| {
                            argument.len() > MAX_ARGUMENT || argument.contains('\0')
                        })
                })
            {
                return Err(fail(
                    "a command is empty, has too long a part, or there are more than 8 of them"
                        .into(),
                ));
            }
        }
        Ok(settings)
    }

    /// Reads the settings for a program that acts on them: they hold the commands that are run,
    /// so nobody else may be able to write to the file.
    pub fn load_to_act(path: &Path) -> Result<Self, Error> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(meta) = std::fs::metadata(path)
                && meta.mode() & 0o022 != 0
            {
                return Err(Error::File {
                    path: path.to_path_buf(),
                    message: "others can write to this file, and could name a command to run in it: remove that right (chmod 600)".into(),
                });
            }
        }
        Self::load(path)
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let text = serde_json::to_vec_pretty(self).map_err(|error| Error::File {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        write_private(path, &[&text[..], b"\n"].concat()).map_err(|error| Error::File {
            path: path.to_path_buf(),
            message: error.to_string(),
        })
    }

    /// Whether the user wrote it in the settings and confirmed it.
    pub fn off_allowed(&self) -> bool {
        self.off.allowed && self.off.confirmed.is_some()
    }

    pub fn allow_off(&mut self, now: SystemTime) {
        self.version = 1;
        self.off = Off {
            allowed: true,
            confirmed: Some(
                now.duration_since(UNIX_EPOCH)
                    .map_or(0, |since| since.as_secs()),
            ),
        };
    }

    pub fn forbid_off(&mut self) {
        self.off = Off::default();
    }

    /// When the user confirmed it.
    pub fn confirmed(&self) -> Option<u64> {
        self.off.confirmed
    }
}

/// `90s`, `10m` or `2h`: whole numbers and one unit. Not longer than the longest pause.
pub fn parse_span(text: &str) -> Result<Duration, String> {
    let wrong = || {
        format!(
            "{} is not a length of time: write it as 90s, 10m or 2h, at most 12h",
            crate::device::escape(&text.chars().take(20).collect::<String>())
        )
    };
    let unit = text.chars().last().ok_or_else(wrong)?;
    let number: u64 = text[..text.len() - unit.len_utf8()]
        .parse()
        .map_err(|_| wrong())?;
    let factor = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        _ => return Err(wrong()),
    };
    let span = Duration::from_secs(number.checked_mul(factor).ok_or_else(wrong)?);
    if span.is_zero() || span > MAX_PAUSE {
        return Err(wrong());
    }
    Ok(span)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_allowed_without_a_file_and_off_needs_the_confirmation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut settings = Settings::load(&path).unwrap();
        assert!(!settings.off_allowed());
        settings.allow_off(SystemTime::now());
        assert!(settings.off_allowed());
        settings.save(&path).unwrap();
        let again = Settings::load(&path).unwrap();
        assert!(again.off_allowed());
        assert!(again.confirmed().is_some());
        let mut forbidden = again;
        forbidden.forbid_off();
        assert!(!forbidden.off_allowed());
        std::fs::write(&path, r#"{"off":{"allowed":true,"confirmed":null}}"#).unwrap();
        assert!(!Settings::load(&path).unwrap().off_allowed());
    }

    #[cfg(unix)]
    #[test]
    fn settings_that_others_can_write_are_not_used_to_act() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(
            Settings::load_to_act(&path)
                .unwrap_err()
                .to_string()
                .contains("others can write")
        );
        assert!(Settings::load(&path).is_ok());
        for mode in [0o620, 0o664] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            assert!(Settings::load_to_act(&path).is_err(), "{mode:o}");
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Settings::load_to_act(&path).is_ok());
        assert!(Settings::load_to_act(&directory.path().join("none.json")).is_ok());
    }

    #[test]
    fn refuses_settings_that_are_not_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let long = "x".repeat(MAX_ARGUMENT + 1);
        for text in [
            "{".to_string(),
            r#"{"version":2}"#.into(),
            r#"{"off":{"allowed":true,"confirmed":1,"extra":1}}"#.into(),
            r#"{"unknown":1}"#.into(),
            r#"{"commands":{"lock":[[]]}}"#.into(),
            r#"{"commands":{"lock":[[""]]}}"#.into(),
            format!(r#"{{"commands":{{"off":[["{long}"]]}}}}"#),
            r#"{"commands":{"off":[["a"],["a"],["a"],["a"],["a"],["a"],["a"],["a"],["a"]]}}"#
                .into(),
            r#"{"commands":{"off":[["a\u0000b"]]}}"#.into(),
        ] {
            std::fs::write(&path, &text).unwrap();
            let error = Settings::load(&path).unwrap_err().to_string();
            assert!(error.contains("settings.json"), "{error}");
        }
        std::fs::write(&path, r#"{"commands":{"lock":[["a","b"]],"off":[]}}"#).unwrap();
        assert_eq!(Settings::load(&path).unwrap().commands.lock, [["a", "b"]]);
    }

    #[test]
    fn parses_a_length_of_time() {
        assert_eq!(parse_span("90s").unwrap(), Duration::from_secs(90));
        assert_eq!(parse_span("10m").unwrap(), Duration::from_secs(600));
        assert_eq!(parse_span("12h").unwrap(), MAX_PAUSE);
        for wrong in [
            "",
            "m",
            "10",
            "0m",
            "13h",
            "1.5h",
            "-1m",
            "10d",
            "\u{1b}[2J",
            "99999999999999999999h",
            "5\u{e9}",
        ] {
            assert!(parse_span(wrong).is_err(), "{wrong:?}");
        }
        assert!(!parse_span("x\u{1b}").unwrap_err().contains('\u{1b}'));
    }
}
