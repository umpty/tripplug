//! What locks the computer and what switches it off. The only code that does either.
//!
//! Nothing here deletes, wipes or overwrites a file or the memory.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::policy::Action;
use crate::run::Actor;
use crate::settings::Commands;

/// A command that has not ended after this long is stopped. It cannot hold the guard up.
pub const LIMIT: Duration = Duration::from_secs(20);

/// Set in the environment of every test: the commands of the system are then refused.
pub const FORBID: &str = "TRIPPLUG_FORBID_SYSTEM_ACTIONS";

type Argv = Vec<String>;

pub struct SystemActor {
    lock: Vec<Argv>,
    off: Vec<Argv>,
    forbid_builtin: bool,
}

fn words(list: &[&[&str]]) -> Vec<Argv> {
    list.iter()
        .map(|command| command.iter().map(|word| (*word).to_string()).collect())
        .collect()
}

/// What the system is told, when the user said nothing else.
pub fn builtin(action: Action) -> Vec<Argv> {
    match (action, cfg!(target_os = "macos"), cfg!(windows)) {
        (Action::Lock, true, _) => words(&[&["/usr/bin/pmset", "displaysleepnow"]]),
        (Action::Lock, _, true) => words(&[&["rundll32.exe", "user32.dll,LockWorkStation"]]),
        (Action::Lock, _, _) => words(&[
            &["loginctl", "lock-sessions"],
            &["xdg-screensaver", "lock"],
            &["gnome-screensaver-command", "--lock"],
        ]),
        (Action::Off, true, _) => words(&[&["/sbin/shutdown", "-h", "now"]]),
        (Action::Off, _, true) => words(&[&["shutdown", "/s", "/t", "0"]]),
        (Action::Off, _, _) => words(&[&["systemctl", "poweroff"], &["shutdown", "-h", "now"]]),
    }
}

impl SystemActor {
    pub fn new(commands: &Commands, forbid_builtin: bool) -> Self {
        Self {
            lock: commands.lock.clone(),
            off: commands.off.clone(),
            forbid_builtin,
        }
    }

    /// The commands that will be tried, written for a person.
    pub fn describe(&self, action: Action) -> String {
        let list = self.commands(action);
        if list.is_empty() {
            return "none: the commands of the system are refused here".into();
        }
        list.iter()
            .map(|command| command.join(" "))
            .collect::<Vec<_>>()
            .join(", or ")
    }

    /// A test that gets here with the commands of the system would lock this computer.
    fn refuse_a_test(&self, action: Action) {
        let own = if action == Action::Lock {
            &self.lock
        } else {
            &self.off
        };
        assert!(
            !(cfg!(test) && own.is_empty() && !self.forbid_builtin),
            "a test reached the real action of the system"
        );
    }

    fn commands(&self, action: Action) -> Vec<Argv> {
        let own = if action == Action::Lock {
            &self.lock
        } else {
            &self.off
        };
        if !own.is_empty() {
            own.clone()
        } else if self.forbid_builtin {
            Vec::new()
        } else {
            builtin(action)
        }
    }
}

impl Actor for SystemActor {
    fn act(&mut self, action: Action) -> Result<(), String> {
        self.refuse_a_test(action);
        let list = self.commands(action);
        if list.is_empty() {
            return Err("the commands of the system are refused in this environment".into());
        }
        let mut errors = Vec::new();
        for command in &list {
            match run(command, LIMIT) {
                Ok(()) => return Ok(()),
                Err(error) => errors.push(format!("{}: {error}", command[0])),
            }
        }
        Err(errors.join("; "))
    }
}

/// Runs a command and waits for it, not longer than `limit`.
pub fn run(command: &[String], limit: Duration) -> Result<(), String> {
    let (program, arguments) = command.split_first().ok_or("there is no command")?;
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("it ended with {status}")),
            Ok(None) if started.elapsed() >= limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("it did not end within {} s", limit.as_secs()));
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
    fn the_commands_of_the_system_are_named_for_each_action() {
        for action in [Action::Lock, Action::Off] {
            assert_ne!(builtin(action), Vec::<Argv>::new());
            assert!(builtin(action).iter().all(|command| !command.is_empty()));
        }
        assert_ne!(builtin(Action::Lock), builtin(Action::Off));
    }

    #[test]
    fn the_users_commands_come_first_and_replace_the_system_ones() {
        let own = Commands {
            lock: vec![argv(&["mine", "lock"])],
            off: vec![],
        };
        let actor = SystemActor::new(&own, false);
        assert_eq!(actor.describe(Action::Lock), "mine lock");
        assert_eq!(actor.commands(Action::Off), builtin(Action::Off));
        assert!(
            actor
                .describe(Action::Off)
                .contains(&builtin(Action::Off)[0][0])
        );
    }

    #[test]
    fn when_the_system_commands_are_forbidden_only_the_users_run() {
        let own = Commands {
            lock: vec![argv(&["mine"])],
            off: vec![],
        };
        let mut actor = SystemActor::new(&own, true);
        assert_eq!(actor.commands(Action::Lock), [argv(&["mine"])]);
        assert_eq!(actor.commands(Action::Off), Vec::<Argv>::new());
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
