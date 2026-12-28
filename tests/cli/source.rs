//! The program has no code that locks, switches off or starts another program,
//! so a test cannot do it either. A change that adds such code must change this.

use std::fs;
use std::path::Path;

fn sources(directory: &Path, found: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push((
                path.display().to_string(),
                fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

#[test]
fn nothing_starts_a_program_or_calls_the_system_to_lock_or_stop() {
    let mut found = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(found.len() >= 8);
    for (path, text) in found {
        for word in [
            "process::Command",
            "Command::new",
            "libc::",
            "shutdown",
            "pmset",
            "loginctl",
            "LockWorkStation",
            "ExitWindows",
            "CGSession",
            "systemctl",
            "poweroff",
        ] {
            assert!(!text.contains(word), "{path} contains {word}");
        }
    }
}
