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
        let home = Self(TempDir::new().unwrap());
        fs::create_dir(home.usb()).unwrap();
        home
    }

    /// Where the devices are on Linux in a test: a tree of this test, not the one of the
    /// computer. Programs of other systems do not look at it.
    pub(crate) fn usb(&self) -> PathBuf {
        self.0.path().join("usb")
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

    /// Starts any command in the background, with the same guards, and does not wait.
    #[cfg(target_os = "linux")]
    pub(crate) fn spawn(&self, arguments: &[&str]) -> std::process::Child {
        assert!(
            arguments.contains(&"--for"),
            "a test runs on only with a limit of time"
        );
        command(self.0.path(), arguments)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    /// See `run_unguarded`: only for an `on` that has nothing to act on.
    #[cfg(target_os = "linux")]
    pub(crate) fn run_unguarded(&self, arguments: &[&str]) -> Run {
        assert!(
            arguments.contains(&"--for"),
            "a test runs on only with a limit of time"
        );
        run_unguarded(self.0.path(), arguments)
    }

    /// Runs with the system saying that no password is asked at once after locking.
    pub(crate) fn run_when_the_lock_opens_at_once(&self, arguments: &[&str]) -> Run {
        let output = command(self.0.path(), arguments)
            .env("TRIPPLUG_ASSUME_PASSWORD_ASKED", "no")
            .output()
            .unwrap();
        Run {
            code: output.status.code(),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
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
        .env("TRIPPLUG_USB_ROOT", home.join("usb"))
        .env("TRIPPLUG_ASSUME_PASSWORD_ASKED", "yes")
        .env("COLUMNS", "80")
        .current_dir(home);
    command
}

#[cfg(target_os = "linux")]
/// Like `run`, without the refusal of the commands of the system. Only for a run that can
/// call for no action: no device comes or goes in the tree of the test.
pub(crate) fn run_unguarded(home: &Path, arguments: &[&str]) -> Run {
    let mut command = command(home, arguments);
    command.env_remove("TRIPPLUG_FORBID_SYSTEM_ACTIONS");
    let output = command.output().unwrap();
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

pub(crate) fn run(home: &Path, arguments: &[&str]) -> Run {
    let output = command(home, arguments).output().unwrap();
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}
