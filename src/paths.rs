//! Where the files of this program are kept, by the rules of the system.

use std::ffi::OsString;
use std::path::PathBuf;

/// The directory of settings (`config`) or of what changes while it runs (`state`).
pub fn directory(config: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let absolute = |name: &str| {
        var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let xdg = if config {
        "XDG_CONFIG_HOME"
    } else {
        "XDG_STATE_HOME"
    };
    let base = if cfg!(windows) {
        absolute(if config { "APPDATA" } else { "LOCALAPPDATA" })?
    } else if let Some(directory) = absolute(xdg) {
        directory
    } else if cfg!(target_os = "macos") {
        absolute("HOME")?.join("Library/Application Support")
    } else if config {
        absolute("HOME")?.join(".config")
    } else {
        absolute("HOME")?.join(".local/state")
    };
    Some(base.join("tripplug"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn keeps_the_files_where_the_system_keeps_them() {
        let both = [
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_STATE_HOME", "/state"),
            ("HOME", "/home/a"),
        ];
        assert_eq!(
            directory(true, env(&both)),
            Some(PathBuf::from("/cfg/tripplug"))
        );
        assert_eq!(
            directory(false, env(&both)),
            Some(PathBuf::from("/state/tripplug"))
        );
        let relative = [("XDG_CONFIG_HOME", "cfg"), ("HOME", "/home/a")];
        let by_home = directory(true, env(&relative)).unwrap();
        assert!(by_home.starts_with("/home/a") && by_home.ends_with("tripplug"));
        let state = directory(false, env(&[("HOME", "/home/a")])).unwrap();
        assert!(state.starts_with("/home/a") && state.ends_with("tripplug"));
        assert_eq!(directory(true, env(&[])), None);
        assert_eq!(directory(false, env(&[("HOME", "home")])), None);
    }
}
