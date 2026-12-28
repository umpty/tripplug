use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

pub(crate) const BINARY: &str = env!("CARGO_BIN_EXE_tripplug");

/// A directory for the list of known devices, and the program run with it.
pub(crate) struct Home(TempDir);

pub(crate) struct Run {
    pub(crate) code: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

impl Home {
    pub(crate) fn new() -> Self {
        Self(TempDir::new().unwrap())
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    pub(crate) fn known(&self) -> PathBuf {
        self.path("known.json")
    }

    pub(crate) fn run(&self, arguments: &[&str]) -> Run {
        run(self.0.path(), arguments)
    }
}

pub(crate) fn run(home: &Path, arguments: &[&str]) -> Run {
    let output = Command::new(BINARY)
        .args(arguments)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("APPDATA", home)
        .env("COLUMNS", "80")
        .current_dir(home)
        .output()
        .unwrap();
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}
