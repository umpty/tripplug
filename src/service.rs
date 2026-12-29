//! A service for the user, not for the system: it starts when the user signs in, runs with
//! the rights of that user, and `status` and `pause` reach it.
//!
//! Whoever is signed in as that user can stop it, change it and pause it. That is a choice:
//! a service of the system could not lock the session of the user, nor be reached by
//! `status`. Stopping it needs no password, so somebody at an open computer can do it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::action::run;

const LIMIT: Duration = Duration::from_secs(30);
pub const NAME: &str = "tripplug";
pub const LABEL: &str = "org.umpty.tripplug";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manager {
    /// systemd, as a unit of the user.
    Systemd,
    /// launchd, as an agent of the user.
    Launchd,
    /// The task scheduler, at sign in.
    Tasks,
}

impl Manager {
    pub fn here() -> Self {
        if cfg!(target_os = "macos") {
            Self::Launchd
        } else if cfg!(windows) {
            Self::Tasks
        } else {
            Self::Systemd
        }
    }
}

/// What installing or removing does: files to write or remove, and commands to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub file: Option<PathBuf>,
    pub content: String,
    /// Run first, and it does not matter when they fail: they clear what an earlier install
    /// left.
    pub before: Vec<Vec<String>>,
    pub commands: Vec<Vec<String>>,
}

/// A word for the line of a unit of systemd: in quotes, with `\`, `"`, `%` and `$` written so
/// that systemd takes them as they are.
pub fn quote_systemd(word: &str) -> String {
    let mut out = String::from("\"");
    for character in word.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

pub fn xml_escape(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            '\'' => "&apos;".to_string(),
            other => other.to_string(),
        })
        .collect()
}

/// The unit of systemd.
pub fn unit_text(exe: &Path, arguments: &[String]) -> String {
    let words: Vec<String> = std::iter::once(exe.to_string_lossy().into_owned())
        .chain(arguments.iter().cloned())
        .map(|word| quote_systemd(&word))
        .collect();
    format!(
        "[Unit]\nDescription=tripplug guards this computer against unknown USB devices\nStartLimitIntervalSec=0\n\n[Service]\nExecStart={}\nRestart=always\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n",
        words.join(" ")
    )
}

/// The agent of launchd.
pub fn plist_text(exe: &Path, arguments: &[String]) -> String {
    let words = std::iter::once(exe.to_string_lossy().into_owned())
        .chain(arguments.iter().cloned())
        .fold(String::new(), |mut text, word| {
            let _ = writeln!(text, "    <string>{}</string>", xml_escape(&word));
            text
        });
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{LABEL}</string>\n  <key>ProgramArguments</key>\n  <array>\n{words}  </array>\n  <key>RunAtLoad</key>\n  <true/>\n  <key>KeepAlive</key>\n  <true/>\n  <key>ThrottleInterval</key>\n  <integer>5</integer>\n</dict>\n</plist>\n"
    )
}

/// The command line of the task, with every word in quotes.
pub fn task_command(exe: &Path, arguments: &[String]) -> String {
    std::iter::once(exe.to_string_lossy().into_owned())
        .chain(arguments.iter().cloned())
        .map(|word| format!("\"{}\"", word.replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| (*word).to_string()).collect()
}

/// Where the file of the service goes: `base` is the directory of settings of the user for
/// systemd, and the home of the user for launchd.
pub fn file_for(manager: Manager, base: &Path) -> Option<PathBuf> {
    match manager {
        Manager::Systemd => Some(base.join("systemd/user/tripplug.service")),
        Manager::Launchd => Some(
            base.join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist")),
        ),
        Manager::Tasks => None,
    }
}

pub fn install_plan(
    manager: Manager,
    base: &Path,
    exe: &Path,
    arguments: &[String],
    uid: u32,
) -> Plan {
    let file = file_for(manager, base);
    match manager {
        Manager::Systemd => Plan {
            file,
            content: unit_text(exe, arguments),
            before: vec![],
            commands: vec![
                words(&["systemctl", "--user", "daemon-reload"]),
                words(&["systemctl", "--user", "enable", "tripplug.service"]),
                words(&["systemctl", "--user", "restart", "tripplug.service"]),
            ],
        },
        Manager::Launchd => {
            let plist = file.clone().unwrap_or_default();
            Plan {
                content: plist_text(exe, arguments),
                before: vec![vec![
                    "launchctl".into(),
                    "bootout".into(),
                    format!("gui/{uid}/{LABEL}"),
                ]],
                commands: vec![vec![
                    "launchctl".into(),
                    "bootstrap".into(),
                    format!("gui/{uid}"),
                    plist.to_string_lossy().into_owned(),
                ]],
                file,
            }
        }
        Manager::Tasks => Plan {
            file: None,
            content: String::new(),
            before: vec![],
            commands: vec![vec![
                "schtasks".into(),
                "/Create".into(),
                "/TN".into(),
                NAME.into(),
                "/SC".into(),
                "ONLOGON".into(),
                "/TR".into(),
                task_command(exe, arguments),
                "/F".into(),
            ]],
        },
    }
}

pub fn remove_plan(manager: Manager, base: &Path, uid: u32) -> Plan {
    let file = file_for(manager, base);
    let commands = match manager {
        Manager::Systemd => vec![words(&[
            "systemctl",
            "--user",
            "disable",
            "--now",
            "tripplug.service",
        ])],
        Manager::Launchd => vec![vec![
            "launchctl".into(),
            "bootout".into(),
            format!("gui/{uid}/{LABEL}"),
        ]],
        Manager::Tasks => vec![words(&["schtasks", "/Delete", "/TN", NAME, "/F"])],
    };
    Plan {
        file,
        content: String::new(),
        before: vec![],
        commands,
    }
}

/// The program that the file of the service starts, found in its text.
pub fn program_in_file(manager: Manager, text: &str) -> Option<PathBuf> {
    match manager {
        Manager::Systemd => {
            let line = text
                .lines()
                .find_map(|line| line.strip_prefix("ExecStart="))?;
            let mut characters = line.strip_prefix('"')?.chars();
            let mut word = String::new();
            loop {
                match characters.next()? {
                    '"' => break,
                    '\\' => word.push(match characters.next()? {
                        'n' => '\n',
                        other => other,
                    }),
                    c @ ('%' | '$') => {
                        let _ = characters.next();
                        word.push(c);
                    }
                    other => word.push(other),
                }
            }
            Some(PathBuf::from(word))
        }
        Manager::Launchd => {
            let after = text.split("<key>ProgramArguments</key>").nth(1)?;
            let word = after.split("<string>").nth(1)?.split("</string>").next()?;
            Some(PathBuf::from(
                word.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&"),
            ))
        }
        Manager::Tasks => None,
    }
}

/// The program that is written into the service: the path by which the user calls it when
/// that leads to the same file, so that it lasts through an update that gives each version
/// its own folder. Otherwise the real place.
pub fn program_to_write(called: &std::ffi::OsStr, path: &std::ffi::OsStr, exe: &Path) -> PathBuf {
    let same = |candidate: &Path| {
        candidate.is_absolute()
            && candidate
                .canonicalize()
                .is_ok_and(|real| real == exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf()))
    };
    let called_path = Path::new(called);
    if called_path.components().count() > 1 {
        return if same(called_path) {
            called_path.to_path_buf()
        } else {
            exe.to_path_buf()
        };
    }
    std::env::split_paths(path)
        .map(|directory| directory.join(called))
        .find(|candidate| candidate.is_file() && same(candidate))
        .unwrap_or_else(|| exe.to_path_buf())
}

/// Writes the file and runs the commands. Returns what was done, line by line.
pub fn install(plan: &Plan) -> Result<Vec<String>, String> {
    let mut done = Vec::new();
    for command in &plan.before {
        let _ = run(command, LIMIT);
    }
    if let Some(file) = &plan.file {
        crate::files::write_private(file, plan.content.as_bytes())
            .map_err(|error| format!("{}: {error}", file.display()))?;
        done.push(format!("wrote {}", file.display()));
    }
    for command in &plan.commands {
        run(command, LIMIT).map_err(|error| format!("{}: {error}", command.join(" ")))?;
        done.push(format!("ran {}", command.join(" ")));
    }
    Ok(done)
}

/// Stops the service and removes the file that this program wrote.
pub fn remove(plan: &Plan) -> Result<Vec<String>, String> {
    let mut done = Vec::new();
    for command in &plan.commands {
        match run(command, LIMIT) {
            Ok(()) => done.push(format!("ran {}", command.join(" "))),
            Err(error) => done.push(format!(
                "{} did not work, perhaps it was not installed: {error}",
                command.join(" ")
            )),
        }
    }
    if let Some(file) = &plan.file {
        match std::fs::remove_file(file) {
            Ok(()) => done.push(format!("removed {}", file.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", file.display())),
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe() -> PathBuf {
        PathBuf::from("/opt/my tools/tripplug")
    }

    fn arguments() -> Vec<String> {
        words(&[
            "on",
            "--service",
            "--unknown",
            "lock",
            "--cord",
            "046d:c077#a b\"c%d$e",
            "lock",
        ])
    }

    #[test]
    fn a_word_for_systemd_is_in_quotes_with_the_special_ones_written() {
        assert_eq!(quote_systemd("a b"), "\"a b\"");
        assert_eq!(quote_systemd("a\"b\\c%d$e"), "\"a\\\"b\\\\c%%d$$e\"");
        assert_eq!(quote_systemd("a\nb"), "\"a\\nb\"");
    }

    #[test]
    fn the_unit_runs_on_as_a_service_and_is_started_again_for_ever() {
        let unit = unit_text(&exe(), &arguments());
        assert!(
            unit.contains("ExecStart=\"/opt/my tools/tripplug\" \"on\" \"--service\""),
            "{unit}"
        );
        assert!(unit.contains("a b\\\"c%%d$$e"), "{unit}");
        assert!(unit.contains("Restart=always"));
        assert!(unit.contains("StartLimitIntervalSec=0"));
        assert!(unit.contains("WantedBy=default.target"));
        assert_eq!(unit.matches("ExecStart=").count(), 1);
        assert!(!unit.contains("User="), "a unit of the user has no User=");
    }

    #[test]
    fn a_word_cannot_break_out_of_the_unit_or_the_plist() {
        let hostile = words(&["on", "x\"\nExecStart=/bin/true", "</string><string>y"]);
        let unit = unit_text(&exe(), &hostile);
        assert_eq!(
            unit.lines()
                .filter(|line| line.starts_with("ExecStart="))
                .count(),
            1,
            "{unit}"
        );
        assert_eq!(unit.lines().count(), 11, "{unit}");
        let plist = plist_text(&exe(), &hostile);
        assert!(!plist.contains("</string><string>y"), "{plist}");
        assert!(plist.contains("&lt;/string&gt;&lt;string&gt;y"), "{plist}");
    }

    #[test]
    fn the_agent_of_launchd_starts_at_sign_in_and_is_kept_alive() {
        let plist = plist_text(&exe(), &arguments());
        for text in [
            "<string>org.umpty.tripplug</string>",
            "<string>/opt/my tools/tripplug</string>",
            "<string>--service</string>",
            "<key>RunAtLoad</key>\n  <true/>",
            "<key>KeepAlive</key>\n  <true/>",
            "a b&quot;c%d$e",
        ] {
            assert!(plist.contains(text), "{text}: {plist}");
        }
    }

    #[test]
    fn the_task_command_has_every_word_in_quotes() {
        let command = task_command(
            Path::new("C:\\Program Files\\tripplug.exe"),
            &words(&["on", "x\"y"]),
        );
        assert_eq!(
            command,
            "\"C:\\Program Files\\tripplug.exe\" \"on\" \"x\\\"y\""
        );
    }

    #[test]
    fn says_where_each_manager_keeps_its_file() {
        let base = Path::new("/home/a/.config");
        assert_eq!(
            file_for(Manager::Systemd, base),
            Some(PathBuf::from(
                "/home/a/.config/systemd/user/tripplug.service"
            ))
        );
        let home = Path::new("/Users/a");
        assert_eq!(
            file_for(Manager::Launchd, home),
            Some(PathBuf::from(
                "/Users/a/Library/LaunchAgents/org.umpty.tripplug.plist"
            ))
        );
        assert_eq!(file_for(Manager::Tasks, home), None);
    }

    #[test]
    fn installing_and_removing_name_every_command() {
        let base = Path::new("/home/a/.config");
        let install = install_plan(Manager::Systemd, base, &exe(), &arguments(), 1000);
        assert_eq!(
            install.commands[0],
            ["systemctl", "--user", "daemon-reload"]
        );
        assert_eq!(
            install.commands[1],
            ["systemctl", "--user", "enable", "tripplug.service"]
        );
        assert_eq!(
            install.commands[2],
            ["systemctl", "--user", "restart", "tripplug.service"]
        );
        let remove = remove_plan(Manager::Systemd, base, 1000);
        assert_eq!(
            remove.commands,
            [[
                "systemctl",
                "--user",
                "disable",
                "--now",
                "tripplug.service"
            ]]
        );
        let mac = install_plan(
            Manager::Launchd,
            Path::new("/Users/a"),
            &exe(),
            &arguments(),
            501,
        );
        assert_eq!(mac.commands[0][..3], ["launchctl", "bootstrap", "gui/501"]);
        assert_eq!(
            remove_plan(Manager::Launchd, Path::new("/Users/a"), 501).commands[0],
            ["launchctl", "bootout", "gui/501/org.umpty.tripplug"]
        );
        let windows = install_plan(Manager::Tasks, base, &exe(), &arguments(), 0);
        assert_eq!(windows.commands[0][..2], ["schtasks", "/Create"]);
        assert!(windows.commands[0].contains(&"ONLOGON".to_string()));
        assert_eq!(
            remove_plan(Manager::Tasks, base, 0).commands[0],
            ["schtasks", "/Delete", "/TN", "tripplug", "/F"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn writes_the_file_runs_the_commands_and_removes_only_its_own_file() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("sub/tripplug.service");
        let plan = Plan {
            file: Some(file.clone()),
            content: "x".into(),
            before: vec![words(&["/bin/sh", "-c", "exit 7"])],
            commands: vec![words(&["/bin/sh", "-c", "exit 0"])],
        };
        let done = install(&plan).unwrap();
        assert_eq!(done.len(), 2, "what runs first may fail: {done:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
        let gone = remove(&Plan {
            commands: vec![words(&["/bin/sh", "-c", "exit 1"])],
            ..plan.clone()
        })
        .unwrap();
        assert!(gone[0].contains("did not work"));
        assert!(!file.exists());
        assert_eq!(
            remove(&plan).unwrap().len(),
            1,
            "a file that is not there is not an error"
        );
        let failing = Plan {
            commands: vec![words(&["/bin/sh", "-c", "exit 1"])],
            ..plan
        };
        assert!(install(&failing).unwrap_err().contains("exit"));
    }

    #[test]
    fn installing_again_starts_the_service_again_with_the_new_file() {
        let base = Path::new("/home/a/.config");
        let systemd = install_plan(Manager::Systemd, base, &exe(), &arguments(), 501);
        let commands: Vec<String> = systemd.commands.iter().map(|c| c.join(" ")).collect();
        assert_eq!(
            commands,
            [
                "systemctl --user daemon-reload",
                "systemctl --user enable tripplug.service",
                "systemctl --user restart tripplug.service",
            ]
        );
        let launchd = install_plan(
            Manager::Launchd,
            Path::new("/Users/a"),
            &exe(),
            &arguments(),
            501,
        );
        assert_eq!(
            launchd.before,
            [words(&[
                "launchctl",
                "bootout",
                "gui/501/org.umpty.tripplug"
            ])]
        );
        assert_eq!(launchd.commands[0][1], "bootstrap");
    }

    #[cfg(unix)]
    #[test]
    fn the_service_points_to_the_path_the_user_calls_when_it_leads_to_the_same_file() {
        use std::ffi::OsStr;
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let version = directory.path().join("Cellar/tripplug-0.1");
        let bin = directory.path().join("bin");
        let other = directory.path().join("other");
        for dir in [&version, &bin, &other] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(version.join("tripplug"), "x").unwrap();
        std::fs::write(other.join("tripplug"), "y").unwrap();
        symlink(version.join("tripplug"), bin.join("tripplug")).unwrap();
        let exe = version.join("tripplug").canonicalize().unwrap();
        let path = std::env::join_paths([&other, &bin]).unwrap();
        assert_eq!(
            program_to_write(OsStr::new("tripplug"), &path, &exe),
            bin.join("tripplug"),
            "the name as called, found on the path, leads to the same file; the first one does not"
        );
        assert_eq!(
            program_to_write(bin.join("tripplug").as_os_str(), OsStr::new(""), &exe),
            bin.join("tripplug")
        );
        assert_eq!(
            program_to_write(OsStr::new("tripplug"), OsStr::new(""), &exe),
            exe,
            "not found: the real place"
        );
        assert_eq!(
            program_to_write(other.join("tripplug").as_os_str(), &path, &exe),
            exe,
            "called by a path that leads elsewhere"
        );
        assert_eq!(
            program_to_write(OsStr::new("tripplug"), OsStr::new("bin"), &exe),
            exe,
            "a relative place on the path is not trusted"
        );
    }

    #[test]
    fn the_program_in_a_file_of_the_service_is_found_again() {
        let hostile = Path::new("/opt/a b/\"q\" & <x>/tripplug");
        let args = words(&["on", "--service"]);
        assert_eq!(
            program_in_file(Manager::Systemd, &unit_text(hostile, &args)).as_deref(),
            Some(hostile)
        );
        assert_eq!(
            program_in_file(Manager::Launchd, &plist_text(hostile, &args)).as_deref(),
            Some(hostile)
        );
        assert_eq!(program_in_file(Manager::Systemd, "nothing"), None);
        assert_eq!(program_in_file(Manager::Tasks, "x"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_step_that_runs_first_is_really_run() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("stopped-the-old-one");
        let plan = Plan {
            file: None,
            content: String::new(),
            before: vec![words(&[
                "/bin/sh",
                "-c",
                &format!("echo x > '{}'; exit 5", marker.display()),
            ])],
            commands: vec![words(&["/bin/sh", "-c", "exit 0"])],
        };
        assert!(install(&plan).is_ok());
        assert!(
            marker.exists(),
            "the old one is stopped before the new one starts"
        );
    }

    #[test]
    fn knows_the_manager_of_this_system() {
        let here = Manager::here();
        assert_eq!(here == Manager::Launchd, cfg!(target_os = "macos"));
        assert_eq!(here == Manager::Tasks, cfg!(windows));
    }
}
