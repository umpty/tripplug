use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

pub(crate) const BINARY: &str = env!("CARGO_BIN_EXE_tripplug");

/// A home for one test: the settings, the list of known devices and the state are in it.
///
/// Every run says in its environment that the commands of the system that lock and switch
/// off are refused, and refuses to run `on` without a limit of time. A test cannot lock or
/// switch off the computer it runs on.
pub(crate) struct Home(TempDir);

pub(crate) struct Run {
    pub(crate) code: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// A known device as the file keeps it.
pub(crate) const ENTRY: &str = r#"{"vendor":4660,"product":22136,"serial":"HOME-1","name":null,"classes":[3],"hub":false,"copies":1}"#;

impl Home {
    pub(crate) fn new() -> Self {
        Self(TempDir::new().unwrap())
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    pub(crate) fn known(&self) -> PathBuf {
        self.path("cfg/tripplug/known.json")
    }

    pub(crate) fn state(&self, name: &str) -> PathBuf {
        self.path("state/tripplug").join(name)
    }

    /// Writes a list of known devices that only this test knows.
    pub(crate) fn write_known(&self, entries: &[&str]) {
        let path = self.known();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            format!("{{\"version\":1,\"devices\":[{}]}}", entries.join(",")),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    /// Starts `on` and waits until it says where it can be reached. It ends by itself.
    pub(crate) fn spawn_on(&self, arguments: &[&str]) -> std::process::Child {
        assert!(
            arguments.contains(&"--for"),
            "a test runs on only with a limit of time"
        );
        let mut command = command(self.0.path(), &[&["on"][..], arguments].concat());
        let mut child = command
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let control = self.state("control.json");
        for _ in 0..200 {
            if control.exists() {
                return child;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        child.kill().ok();
        child.wait().ok();
        panic!("on did not say where it can be reached");
    }

    pub(crate) fn run(&self, arguments: &[&str]) -> Run {
        assert!(
            !(arguments.first() == Some(&"on")
                && !arguments.contains(&"--for")
                && !arguments.contains(&"--help")),
            "a test runs on only with a limit of time"
        );
        run(self.0.path(), arguments)
    }
}

fn command(home: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(BINARY);
    command
        .args(arguments)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("cfg"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("APPDATA", home.join("cfg"))
        .env("LOCALAPPDATA", home.join("state"))
        .env("TRIPPLUG_FORBID_SYSTEM_ACTIONS", "1")
        .env("COLUMNS", "80")
        .current_dir(home);
    command
}

pub(crate) fn run(home: &Path, arguments: &[&str]) -> Run {
    let output = command(home, arguments).output().unwrap();
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}
