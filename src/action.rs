//! What locks the computer and what switches it off. The only code that does either.
//!
//! Nothing here deletes, wipes or overwrites a file or the memory.

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::policy::Action;
use crate::run::Actor;
use crate::settings::Commands;

/// A command that locks has this long. It cannot hold the guard up, and the next one is tried.
pub const LOCK_LIMIT: Duration = Duration::from_secs(2);
/// A command that switches off has this long.
pub const LIMIT: Duration = Duration::from_secs(20);
/// After a command of logind that ended well, the session has this long to say it is locked.
const LOCKED_WITHIN: Duration = Duration::from_millis(1500);

/// Set in the environment of every test: the commands of the system are then refused.
pub const FORBID: &str = "TRIPPLUG_FORBID_SYSTEM_ACTIONS";

/// Set by hand in a virtual machine, for the one test that really locks there.
#[cfg(test)]
const REAL_IN_A_VM: &str = "TRIPPLUG_REAL_LOCK_IN_A_VM";
#[cfg(not(test))]
const REAL_IN_A_VM: &str = "TRIPPLUG_NEVER_SET_THIS";

type Argv = Vec<String>;

/// Finds what locks and the session to look at. It is asked again at every lock, because the
/// session of the user can end and another can begin while this goes on.
type Finder = Box<dyn Fn() -> (Vec<Argv>, Option<String>)>;

pub struct SystemActor {
    custom_lock: Vec<Argv>,
    custom_off: Vec<Argv>,
    finder: Finder,
    /// The program that asks logind, by name.
    loginctl: String,
    forbid_builtin: bool,
    /// Set by a test that stands in for the system: its commands harm nothing.
    stand_in: bool,
}

fn words(list: &[&[&str]]) -> Vec<Argv> {
    list.iter()
        .map(|command| command.iter().map(|word| (*word).to_string()).collect())
        .collect()
}

/// What switches the computer off, when the user said nothing else.
pub fn builtin_off() -> Vec<Argv> {
    if cfg!(target_os = "macos") {
        words(&[&["/sbin/shutdown", "-h", "now"]])
    } else if cfg!(windows) {
        words(&[&["shutdown", "/s", "/t", "0"]])
    } else {
        words(&[&["systemctl", "poweroff"], &["shutdown", "-h", "now"]])
    }
}

/// The display session of a user, in the output of `loginctl show-user -p Display --value`.
pub fn parse_session(output: &str) -> Option<String> {
    let id = output.trim();
    (!id.is_empty() && id.len() < 32 && id.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then(|| id.to_string())
}

/// Whether `loginctl show-session -p LockedHint --value` says that the session is locked.
pub fn parse_locked(output: &str) -> bool {
    output.trim() == "yes"
}

/// Where a program is: a path that works, or a file in a directory of `path`.
pub fn find_program(program: &str, path: &str) -> Option<std::path::PathBuf> {
    if program.contains('/') || program.contains('\\') {
        return Path::new(program).is_file().then(|| program.into());
    }
    std::env::split_paths(path)
        .map(|directory| directory.join(program))
        .find(|candidate| candidate.is_file())
}

/// What locks the computer here, and the session to look at. On Linux that is a lock of the
/// own session by logind, which a user may do without a password, and the lock of a desktop
/// when it is there. Never the lock of all sessions, which asks for the password of root.
fn builtin_lock(path: &str) -> (Vec<Argv>, Option<String>) {
    if cfg!(target_os = "macos") {
        return (words(&[&["/usr/bin/pmset", "displaysleepnow"]]), None);
    }
    if cfg!(windows) {
        return (
            words(&[&["rundll32.exe", "user32.dll,LockWorkStation"]]),
            None,
        );
    }
    let session = if find_program("loginctl", path).is_some() {
        session_of_user()
    } else {
        None
    };
    lock_commands(path, session)
}

/// The commands that lock on Linux, for a session of the user and the programs in `path`.
fn lock_commands(path: &str, session: Option<String>) -> (Vec<Argv>, Option<String>) {
    let mut list = Vec::new();
    if let Some(id) = &session {
        list.push(words(&[&["loginctl", "--no-ask-password", "lock-session", id]]).remove(0));
    }
    for command in [
        &["xdg-screensaver", "lock"][..],
        &["gnome-screensaver-command", "--lock"],
    ] {
        if find_program(command[0], path).is_some() {
            list.push(command.iter().map(|word| (*word).to_string()).collect());
        }
    }
    (list, session)
}

#[cfg(unix)]
fn session_of_user() -> Option<String> {
    let uid = rustix::process::getuid().as_raw();
    if let Ok(id) = std::env::var("XDG_SESSION_ID")
        && let Some(id) = parse_session(&id)
    {
        return Some(id);
    }
    let output = capture(
        &[
            "loginctl".into(),
            "--no-ask-password".into(),
            "show-user".into(),
            uid.to_string(),
            "-p".into(),
            "Display".into(),
            "--value".into(),
        ],
        LOCK_LIMIT,
    )
    .ok()?;
    parse_session(&output)
}

#[cfg(not(unix))]
fn session_of_user() -> Option<String> {
    None
}

impl SystemActor {
    pub fn new(commands: &Commands, forbid_builtin: bool) -> Self {
        let finder: Finder = if !commands.lock.is_empty() || forbid_builtin {
            Box::new(|| (Vec::new(), None))
        } else {
            Box::new(|| builtin_lock(&std::env::var("PATH").unwrap_or_default()))
        };
        Self {
            custom_lock: commands.lock.clone(),
            custom_off: commands.off.clone(),
            finder,
            loginctl: "loginctl".into(),
            forbid_builtin,
            stand_in: false,
        }
    }

    /// Whether something here can lock, found out at the start without locking. `Err` says what
    /// is missing. In a test, where the commands of the system are refused, it is fine.
    pub fn check(&self) -> Result<(), String> {
        if !self.custom_lock.is_empty() {
            let path = std::env::var("PATH").unwrap_or_default();
            return match self
                .custom_lock
                .iter()
                .find(|command| find_program(&command[0], &path).is_none())
            {
                Some(command) => Err(format!(
                    "the command to lock in the settings, {}, is not there",
                    command[0]
                )),
                None => Ok(()),
            };
        }
        if self.forbid_builtin || !(self.finder)().0.is_empty() {
            return Ok(());
        }
        Err("nothing here can lock this computer for you without a password: loginctl cannot find your session, and there is no xdg-screensaver or gnome-screensaver-command. Name a command for lock in the settings".into())
    }

    /// The commands that will be tried, written for a person.
    pub fn describe(&self, action: Action) -> String {
        let list = self.commands(action).0;
        if list.is_empty() {
            return if self.forbid_builtin {
                "none: the commands of the system are refused here".into()
            } else {
                "none".into()
            };
        }
        list.iter()
            .map(|command| command.join(" "))
            .collect::<Vec<_>>()
            .join(", or ")
    }

    /// A test that gets here with the commands of the system would lock this computer.
    fn refuse_a_test(&self, action: Action) {
        let own = if action == Action::Lock {
            &self.custom_lock
        } else {
            &self.custom_off
        };
        assert!(
            !(cfg!(test)
                && own.is_empty()
                && !self.forbid_builtin
                && !self.stand_in
                && std::env::var_os(REAL_IN_A_VM).is_none()),
            "a test reached the real action of the system"
        );
    }

    /// What is tried for an action, and the session of the user to look at. For a lock it is
    /// looked up now.
    fn commands(&self, action: Action) -> (Vec<Argv>, Option<String>) {
        let own = match action {
            Action::Lock => &self.custom_lock,
            Action::Off => &self.custom_off,
        };
        if !own.is_empty() {
            (own.clone(), None)
        } else if self.forbid_builtin {
            (Vec::new(), None)
        } else if action == Action::Lock {
            (self.finder)()
        } else {
            (builtin_off(), None)
        }
    }

    /// Whether the session that logind was asked to lock says that it is locked.
    fn is_locked(&self, session: Option<&str>) -> bool {
        let Some(id) = session else {
            return true;
        };
        let started = Instant::now();
        loop {
            let said = capture(
                &[
                    self.loginctl.clone(),
                    "--no-ask-password".into(),
                    "show-session".into(),
                    id.to_string(),
                    "-p".into(),
                    "LockedHint".into(),
                    "--value".into(),
                ],
                LOCK_LIMIT,
            );
            if said.as_deref().is_ok_and(parse_locked) {
                return true;
            }
            if started.elapsed() >= LOCKED_WITHIN {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Actor for SystemActor {
    fn act(&mut self, action: Action) -> Result<(), String> {
        self.refuse_a_test(action);
        let (list, session) = self.commands(action);
        if list.is_empty() {
            return Err("the commands of the system are refused in this environment".into());
        }
        let limit = if action == Action::Lock {
            LOCK_LIMIT
        } else {
            LIMIT
        };
        let own = action == Action::Lock && !self.custom_lock.is_empty();
        let mut errors = Vec::new();
        for command in &list {
            match run(command, limit) {
                Ok(())
                    if action == Action::Lock
                        && !own
                        && command[0] == self.loginctl
                        && !self.is_locked(session.as_deref()) =>
                {
                    errors
                        .push("loginctl: it ended well and the session is not locked".to_string());
                }
                Ok(()) => return Ok(()),
                Err(error) => errors.push(format!("{}: {error}", command[0])),
            }
        }
        Err(errors.join("; "))
    }
}

/// What logind says about switching off by this user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerOff {
    Allowed,
    AsksForAPassword,
    Refused,
    Unknown,
}

/// The answer of `CanPowerOff`, as `busctl` writes it.
pub fn parse_can_power_off(output: &str) -> PowerOff {
    match output
        .trim()
        .strip_prefix("s \"")
        .and_then(|rest| rest.strip_suffix('"'))
    {
        Some("yes") => PowerOff::Allowed,
        Some("challenge") => PowerOff::AsksForAPassword,
        Some("no" | "na") => PowerOff::Refused,
        _ => PowerOff::Unknown,
    }
}

impl SystemActor {
    /// Whether the user may switch off, found out without switching off. A sentence when it
    /// is not so, or cannot be told. Nothing when the user's own command is used or the
    /// commands of the system are refused.
    pub fn off_right(&self) -> Option<String> {
        if !self.custom_off.is_empty() || self.forbid_builtin || !cfg!(target_os = "linux") {
            return None;
        }
        let asked = capture(
            &[
                "busctl".into(),
                "--system".into(),
                "--no-pager".into(),
                "call".into(),
                "org.freedesktop.login1".into(),
                "/org/freedesktop/login1".into(),
                "org.freedesktop.login1.Manager".into(),
                "CanPowerOff".into(),
            ],
            LOCK_LIMIT,
        );
        match asked.as_deref().map(parse_can_power_off) {
            Ok(PowerOff::Allowed) => None,
            Ok(PowerOff::AsksForAPassword) => {
                Some("this account may not switch off without a password: it will only lock".into())
            }
            Ok(PowerOff::Refused) => {
                Some("this account may not switch off: it will only lock".into())
            }
            _ => Some(
                "it could not be found out whether this account may switch off: it may only lock"
                    .into(),
            ),
        }
    }
}

/// Runs a command and waits for it, not longer than `limit`.
pub fn run(command: &[String], limit: Duration) -> Result<(), String> {
    capture(command, limit).map(|_| ())
}

/// Runs a command, waits for it, and gives what it wrote.
pub fn capture(command: &[String], limit: Duration) -> Result<String, String> {
    let (program, arguments) = command.split_first().ok_or("there is no command")?;
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(out) = stdout.as_mut() {
            let _ = out.take(4096).read_to_string(&mut text);
        }
        text
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(reader.join().unwrap_or_default()),
            Ok(Some(status)) => return Err(format!("it ended with {status}")),
            Ok(None) if started.elapsed() >= limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "it did not end within {} s",
                    limit.as_secs().max(1)
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => return Err(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_lock_gets_two_seconds() {
        assert_eq!(LOCK_LIMIT, Duration::from_secs(2));
    }

    #[test]
    fn the_command_that_switches_off_is_named_and_is_not_a_lock() {
        assert_ne!(builtin_off(), Vec::<Argv>::new());
        assert!(builtin_off().iter().all(|command| !command.is_empty()));
        let (lock, _) = builtin_lock("");
        assert_ne!(lock, builtin_off());
    }

    #[test]
    #[ignore = "locks the computer: only by hand in a virtual machine"]
    fn the_lock_of_the_system_really_locks() {
        assert!(
            std::env::var_os(REAL_IN_A_VM).is_some(),
            "set {REAL_IN_A_VM} in a virtual machine"
        );
        let mut actor = SystemActor::new(&Commands::default(), false);
        println!("lock with: {}", actor.describe(Action::Lock));
        let result = actor.act(Action::Lock);
        println!("result: {result:?}");
        assert!(result.is_ok(), "{result:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_lock_on_linux_is_the_session_of_the_user_and_then_the_desktop_and_nothing_else() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir().unwrap();
        for name in ["xdg-screensaver", "gnome-screensaver-command"] {
            let file = directory.path().join(name);
            std::fs::write(&file, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = directory.path().to_str().unwrap();
        let (list, session) = lock_commands(path, Some("c2".into()));
        assert_eq!(session.as_deref(), Some("c2"));
        assert_eq!(
            list,
            words(&[
                &["loginctl", "--no-ask-password", "lock-session", "c2"],
                &["xdg-screensaver", "lock"],
                &["gnome-screensaver-command", "--lock"],
            ])
        );
        let (list, _) = lock_commands(path, None);
        assert_eq!(
            list,
            words(&[
                &["xdg-screensaver", "lock"],
                &["gnome-screensaver-command", "--lock"],
            ])
        );
        let (list, _) = lock_commands("", Some("c2".into()));
        assert_eq!(
            list,
            words(&[&["loginctl", "--no-ask-password", "lock-session", "c2"]])
        );
    }

    #[test]
    fn locking_never_asks_for_a_password_and_never_locks_every_session() {
        let (lock, _) = builtin_lock(&std::env::var("PATH").unwrap_or_default());
        for command in &lock {
            assert!(
                !command.contains(&"lock-sessions".to_string()),
                "{command:?}"
            );
            if command[0] == "loginctl" {
                assert!(command.contains(&"--no-ask-password".to_string()));
                assert!(command.contains(&"lock-session".to_string()));
            }
        }
    }

    #[test]
    fn reads_the_session_and_whether_it_is_locked() {
        assert_eq!(parse_session("c2\n"), Some("c2".into()));
        assert_eq!(parse_session("2"), Some("2".into()));
        for wrong in ["", "\n", "a b", "a;b", "x".repeat(40).as_str()] {
            assert_eq!(parse_session(wrong), None, "{wrong:?}");
        }
        assert!(parse_locked("yes\n"));
        for no in ["no\n", "", "Yes", "yes please"] {
            assert!(!parse_locked(no), "{no:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn finds_a_program_by_its_path_or_in_the_directories() {
        assert!(find_program("sh", "/bin:/usr/bin").is_some());
        assert!(find_program("/bin/sh", "").is_some());
        assert!(find_program("no-such-program-here", "/bin:/usr/bin").is_none());
        assert!(find_program("/nonexistent/x", "/bin").is_none());
        assert!(find_program("sh", "").is_none());
    }

    #[test]
    fn what_switches_off_is_exactly_this_on_each_system() {
        let off = builtin_off();
        if cfg!(target_os = "macos") {
            assert_eq!(off, words(&[&["/sbin/shutdown", "-h", "now"]]));
        } else if cfg!(windows) {
            assert_eq!(off, words(&[&["shutdown", "/s", "/t", "0"]]));
        } else {
            assert_eq!(
                off,
                words(&[&["systemctl", "poweroff"], &["shutdown", "-h", "now"]])
            );
        }
        for command in &off {
            for word in command {
                assert!(
                    !["reboot", "restart", "/r"].contains(&word.as_str()),
                    "{command:?}"
                );
            }
        }
    }

    #[test]
    fn what_locks_is_exactly_this_on_macos_and_windows() {
        let (lock, session) = builtin_lock("");
        if cfg!(target_os = "macos") {
            assert_eq!(lock, words(&[&["/usr/bin/pmset", "displaysleepnow"]]));
        } else if cfg!(windows) {
            assert_eq!(
                lock,
                words(&[&["rundll32.exe", "user32.dll,LockWorkStation"]])
            );
        }
        assert_eq!(session, None);
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_does_not_end_in_time_is_stopped_and_is_gone() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("pid");
        let command = argv(&[
            "sh",
            "-c",
            &format!("echo $$ > '{}'; exec sleep 30", file.display()),
        ]);
        let started = Instant::now();
        let error = capture(&command, Duration::from_millis(500)).unwrap_err();
        assert!(error.contains("did not end"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
        let pid = std::fs::read_to_string(&file).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let alive = Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "the command is still running");
    }

    #[test]
    fn the_session_and_the_commands_are_looked_up_again_at_every_lock() {
        use std::cell::Cell;
        use std::rc::Rc;
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("sessions");
        let calls = Rc::new(Cell::new(0));
        let counted = Rc::clone(&calls);
        let written = file.clone();
        let mut actor = SystemActor {
            custom_lock: vec![],
            custom_off: vec![],
            finder: Box::new(move || {
                counted.set(counted.get() + 1);
                let id = format!("c{}", counted.get());
                (
                    vec![argv(&[
                        "sh",
                        "-c",
                        &format!("echo \"$0\" >> '{}'", written.display()),
                        &id,
                    ])],
                    Some(id),
                )
            }),
            loginctl: "loginctl".into(),
            forbid_builtin: false,
            stand_in: true,
        };
        assert_eq!(actor.act(Action::Lock), Ok(()));
        assert_eq!(actor.act(Action::Lock), Ok(()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "c1\nc2\n");
    }

    #[cfg(unix)]
    fn fake_loginctl(directory: &Path, hint: &str) -> String {
        use std::os::unix::fs::PermissionsExt as _;
        let file = directory.join("loginctl");
        std::fs::write(
            &file,
            format!("#!/bin/sh\ncase \"$*\" in *show-session*) echo {hint};; esac\nexit 0\n"),
        )
        .unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A test beside this one that starts a program holds the file open for a moment.
        while Command::new(&file)
            .status()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::ExecutableFileBusy)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        file.display().to_string()
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_of_logind_that_ended_well_counts_only_when_the_session_says_it_is_locked() {
        let directory = tempfile::tempdir().unwrap();
        for (hint, worked) in [("yes", true), ("no", false)] {
            let program = fake_loginctl(directory.path(), hint);
            let command = argv(&[&program, "--no-ask-password", "lock-session", "c2"]);
            let mut actor = SystemActor {
                custom_lock: vec![],
                custom_off: vec![],
                finder: Box::new(move || (vec![command.clone()], Some("c2".into()))),
                loginctl: program,
                forbid_builtin: false,
                stand_in: true,
            };
            let result = actor.act(Action::Lock);
            assert_eq!(result.is_ok(), worked, "{hint}: {result:?}");
            if !worked {
                assert!(result.unwrap_err().contains("not locked"));
            }
        }
    }

    #[test]
    fn what_logind_says_about_switching_off_is_read() {
        assert_eq!(parse_can_power_off("s \"yes\"\n"), PowerOff::Allowed);
        assert_eq!(
            parse_can_power_off("s \"challenge\"\n"),
            PowerOff::AsksForAPassword
        );
        assert_eq!(parse_can_power_off("s \"no\"\n"), PowerOff::Refused);
        assert_eq!(parse_can_power_off("s \"na\"\n"), PowerOff::Refused);
        assert_eq!(parse_can_power_off(""), PowerOff::Unknown);
        assert_eq!(parse_can_power_off("s \"maybe\""), PowerOff::Unknown);
    }

    #[test]
    fn a_test_cannot_reach_the_real_action_through_another_door() {
        let actor = SystemActor::new(&Commands::default(), true);
        assert!(
            actor.off_right().is_none(),
            "nothing is asked when it is refused"
        );
    }

    #[test]
    fn the_start_check_says_what_is_missing() {
        let none = SystemActor {
            custom_lock: vec![],
            custom_off: vec![],
            finder: Box::new(|| (vec![], None)),
            loginctl: "loginctl".into(),
            forbid_builtin: false,
            stand_in: true,
        };
        assert!(
            none.check()
                .unwrap_err()
                .contains("Name a command for lock")
        );
        let some = SystemActor {
            finder: Box::new(|| (vec![argv(&["loginctl"])], None)),
            ..none
        };
        assert_eq!(some.check(), Ok(()));
        let refused = SystemActor::new(&Commands::default(), true);
        assert_eq!(refused.check(), Ok(()));
        let missing = SystemActor::new(
            &Commands {
                lock: vec![argv(&["/nonexistent/lock"])],
                off: vec![],
            },
            true,
        );
        assert!(missing.check().unwrap_err().contains("is not there"));
    }

    #[test]
    fn the_users_commands_come_first_and_replace_the_system_ones() {
        let own = Commands {
            lock: vec![argv(&["mine", "lock"])],
            off: vec![],
        };
        let actor = SystemActor::new(&own, false);
        assert_eq!(actor.describe(Action::Lock), "mine lock");
        assert_eq!(actor.commands(Action::Off).0, builtin_off());
        assert!(actor.describe(Action::Off).contains(&builtin_off()[0][0]));
    }

    #[test]
    fn when_the_system_commands_are_forbidden_only_the_users_run() {
        let own = Commands {
            lock: vec![argv(&["mine"])],
            off: vec![],
        };
        let mut actor = SystemActor::new(&own, true);
        assert_eq!(actor.commands(Action::Lock).0, [argv(&["mine"])]);
        assert_eq!(actor.commands(Action::Off).0, Vec::<Argv>::new());
        assert!(actor.describe(Action::Off).starts_with("none"));
        assert!(actor.act(Action::Off).unwrap_err().contains("refused"));
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_works_is_enough_and_one_that_fails_is_named() {
        let commands = Commands {
            lock: vec![
                argv(&["/nonexistent/program"]),
                argv(&["/bin/sh", "-c", "exit 3"]),
                argv(&["/bin/sh", "-c", "exit 0"]),
            ],
            off: vec![
                argv(&["/nonexistent/program"]),
                argv(&["/bin/sh", "-c", "exit 3"]),
            ],
        };
        let mut actor = SystemActor::new(&commands, true);
        assert_eq!(actor.act(Action::Lock), Ok(()));
        let error = actor.act(Action::Off).unwrap_err();
        assert!(
            error.contains("/nonexistent/program") && error.contains("exit status: 3"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_does_not_end_is_stopped() {
        let started = Instant::now();
        let error = run(
            &argv(&["/bin/sh", "-c", "sleep 30"]),
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(error.contains("did not end"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn an_empty_command_is_an_error() {
        assert!(run(&[], LIMIT).is_err());
    }
}

#[cfg(test)]
mod guard {
    use super::*;

    #[test]
    #[should_panic(expected = "a test reached the real action")]
    fn a_test_cannot_reach_the_real_action() {
        let _ = SystemActor::new(&Commands::default(), false).act(Action::Lock);
    }
}
