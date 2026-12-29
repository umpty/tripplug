//! What the program may do, as the source says. A fair reminder and no proof: the proof is
//! in the other tests. A change that adds one of these has to change this on purpose.

use std::fs;
use std::path::Path;

fn sources(directory: &Path, found: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let text = fs::read_to_string(&path).unwrap();
            let code = text
                .split("#[cfg(test)]")
                .next()
                .unwrap_or_default()
                .to_string();
            found.push((path.display().to_string(), code));
        }
    }
}

fn all(directory: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join(directory),
        &mut found,
    );
    assert!(found.len() >= 5);
    found
}

#[test]
fn only_two_files_start_a_program() {
    for (path, text) in all("src") {
        let allowed = path.ends_with("action.rs") || path.ends_with("probe.rs");
        let starts = ["process::Command", "Command::new"]
            .iter()
            .any(|word| text.contains(word));
        assert!(!starts || allowed, "{path} starts a program");
    }
}

#[test]
fn only_one_file_names_a_command_that_locks_or_switches_off() {
    for (path, text) in all("src") {
        if path.ends_with("action.rs") || path.ends_with("probe.rs") || path.ends_with("service.rs")
        {
            continue;
        }
        for word in [
            "\"shutdown\"",
            "poweroff",
            "loginctl",
            "pmset",
            "LockWorkStation",
            "ExitWindows",
            "systemctl",
            "displaysleepnow",
        ] {
            assert!(!text.contains(word), "{path} contains {word}");
        }
    }
}

#[test]
fn nothing_deletes_wipes_or_overwrites_except_what_this_program_made_itself() {
    let allowed = [
        "known.rs",
        "files.rs",
        "settings.rs",
        "state.rs",
        "control.rs",
        "service.rs",
    ];
    for (path, text) in all("src") {
        for word in [
            "remove_file",
            "remove_dir",
            "set_len",
            "OpenOptions",
            "fs::copy",
            "fs::write",
        ] {
            if text.contains(word) {
                let file = Path::new(&path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                assert!(allowed.contains(&file.as_str()), "{path} contains {word}");
            }
        }
    }
}

#[test]
fn the_tests_cannot_reach_the_real_action() {
    let common =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cli/common.rs"))
            .unwrap();
    assert!(common.contains("TRIPPLUG_FORBID_SYSTEM_ACTIONS"));
    assert!(common.contains("a test runs on only with a limit of time"));
    for (path, text) in all("tests") {
        if !path.ends_with("common.rs") && !path.ends_with("source.rs") {
            assert!(
                !text.contains("Command::new"),
                "{path} starts a program by itself"
            );
            assert!(
                !text.contains("BINARY"),
                "{path} does not go through the guard of common.rs"
            );
        }
    }
}
