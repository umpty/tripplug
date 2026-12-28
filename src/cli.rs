//! The command line: arguments in, output and exit code out.

use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, CommandFactory, Parser, Subcommand};

use crate::device::{Device, Identity, escape};
use crate::error::Error;
use crate::known::Known;
use crate::monitor::{Monitor, Source};
use crate::policy::{Action, Cord, Policy};
use crate::report::{Format, device_json, device_line};
use crate::run::{self, Failure, Settings};
use crate::system::{self, System};

const WRONG_USAGE: u8 = 2;
const MAX_SECONDS: u64 = 366 * 24 * 3600;
const MAX_RESCAN: u64 = 3600;

const HELP: &str = "\
Examples:
  tripplug list
  tripplug learn
  tripplug test --unknown lock --cord 046d:c077 off

Nothing here locks, switches off or changes anything but the list of known
devices.

Exit codes:
  0    done
  1    the devices cannot be read or watched, or the list of known devices
       cannot be used
  2    wrong usage";

const LIST_HELP: &str = "\
A device is known when its vendor, product and serial number are on the list
that learn made. Without that list nothing is marked.

With --json every line is one device:
  id, vendor, product, serial, manufacturer, name, class, kind, place
  known  true or false, and null when there is no list of known devices

Example:
  tripplug list --json";

const LEARN_HELP: &str = "\
Makes the devices that are plugged in now the list of known ones, and shows
each of them. Unplug what you do not know first: whatever is plugged in now
is trusted.

Without --add the old list is replaced. A device is told apart by its vendor,
product and serial number only. A device made to carry the same three is
taken for the known one, and a device without a serial number is known as its
model.

Example:
  tripplug learn";

const WATCH_HELP: &str = "\
Shows each device that is plugged in or unplugged, when it was seen, and
whether it is known. The system gives a notice of each change. Every --rescan
seconds the list is read again, and a change that came without a notice is
shown with that said.

With --json every line is one change: the fields of list, and
  event        plugged or unplugged
  at           UTC time with milliseconds, and unix_micros the same in
               microseconds
  via          notice, or rescan for a change that only the new look showed

Example:
  tripplug watch --for 60 --json";

const TEST_HELP: &str = "\
Watches like watch, and shows what would happen at each change. Nothing is
locked, switched off or changed.

--unknown ACTION       a device that is not known is plugged in, or is already
                       there
--cord DEVICE ACTION   the device is unplugged. DEVICE is 046d:c077, or with
                       its serial number 046d:c077#SERIAL. ACTION is lock or
                       off. Repeatable

With --json the fields of watch, and would: null, or the action and the
reason.

Example:
  tripplug test --unknown lock --cord 046d:c077 off";

#[derive(Parser)]
#[command(
    name = "tripplug",
    version,
    about = "Watches the USB devices of your computer and shows when an unknown one appears or one you wear as a cord goes",
    after_help = HELP,
    arg_required_else_help = true,
    propagate_version = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the devices that are plugged in
    #[command(after_help = LIST_HELP)]
    List(ListArgs),
    /// Take the devices that are plugged in as the known ones
    #[command(after_help = LEARN_HELP)]
    Learn(LearnArgs),
    /// Show each device that is plugged in or unplugged
    #[command(after_help = WATCH_HELP)]
    Watch(WatchArgs),
    /// Show what would happen at each change, and do nothing
    #[command(after_help = TEST_HELP)]
    Test(TestArgs),
    /// Print a completion script
    Completions { shell: clap_complete::Shell },
    /// Print the manual page
    Man,
}

#[derive(Args)]
struct Shared {
    /// The list of known devices
    #[arg(long, value_name = "FILE")]
    known: Option<PathBuf>,
    /// One JSON object per line
    #[arg(long)]
    json: bool,
}

impl Shared {
    fn format(&self) -> Format {
        if self.json {
            Format::Json
        } else {
            Format::Text
        }
    }
}

#[derive(Args)]
struct ListArgs {
    #[command(flatten)]
    shared: Shared,
}

#[derive(Args)]
struct LearnArgs {
    #[command(flatten)]
    shared: Shared,
    /// Keep the devices that are on the list already
    #[arg(long)]
    add: bool,
}

#[derive(Args)]
struct Timing {
    /// Stop after this many seconds
    #[arg(long = "for", value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..=MAX_SECONDS))]
    duration: Option<u64>,
    /// Read the list again every this many seconds
    #[arg(long, value_name = "SECONDS", default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..=MAX_RESCAN))]
    rescan: u64,
}

#[derive(Args)]
struct WatchArgs {
    #[command(flatten)]
    shared: Shared,
    #[command(flatten)]
    timing: Timing,
}

#[derive(Args)]
struct TestArgs {
    #[command(flatten)]
    shared: Shared,
    #[command(flatten)]
    timing: Timing,
    /// What happens when a device that is not known appears: lock or off
    #[arg(long, value_name = "ACTION")]
    unknown: Option<String>,
    /// What happens when this device goes: DEVICE ACTION
    #[arg(long, num_args = 2, value_names = ["DEVICE", "ACTION"], action = clap::ArgAction::Append)]
    cord: Vec<String>,
}

impl TestArgs {
    fn policy(&self) -> Result<Policy, Error> {
        let unknown = self.unknown.as_deref().map(action).transpose()?;
        let cords = self
            .cord
            .chunks(2)
            .map(|pair| {
                Ok(Cord {
                    device: pair[0]
                        .parse::<Identity>()
                        .map_err(|error| Error::Usage(error.to_string()))?,
                    action: action(&pair[1])?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        if unknown.is_none() && cords.is_empty() {
            return Err(Error::Usage(
                "nothing to test: give --unknown or --cord".into(),
            ));
        }
        Ok(Policy { unknown, cords })
    }
}

fn action(text: &str) -> Result<Action, Error> {
    match text {
        "lock" => Ok(Action::Lock),
        "off" => Ok(Action::Off),
        other => Err(Error::Usage(format!(
            "{} is not an action: write lock or off",
            escape(&other.chars().take(40).collect::<String>())
        ))),
    }
}

/// Where the list of known devices is kept, by the rules of the system.
pub fn default_known(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let absolute = |name: &str| {
        var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let directory = if cfg!(windows) {
        absolute("APPDATA")?
    } else if let Some(config) = absolute("XDG_CONFIG_HOME") {
        config
    } else if cfg!(target_os = "macos") {
        absolute("HOME")?.join("Library/Application Support")
    } else {
        absolute("HOME")?.join(".config")
    };
    Some(directory.join("tripplug").join("known.json"))
}

fn known_path(option: Option<&PathBuf>) -> Result<PathBuf, Error> {
    option
        .cloned()
        .or_else(|| default_known(|name| std::env::var_os(name)))
        .ok_or_else(|| {
            Error::Usage(
                "there is no place for the list of known devices: give --known FILE".into(),
            )
        })
}

/// Runs the program with the arguments of the process.
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return explain(&error),
    };
    let result = match cli.command {
        Command::List(args) => run_list(&args),
        Command::Learn(args) => run_learn(&args),
        Command::Watch(args) => run_watch(&args),
        Command::Test(args) => run_test(&args),
        Command::Completions { shell } => print(&completions(shell)),
        Command::Man => manual().and_then(|page| print(&page)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Error(Error::Usage(message))) => {
            complain(&message);
            ExitCode::from(WRONG_USAGE)
        }
        Err(Failure::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe => {
            ExitCode::SUCCESS
        }
        Err(failure) => {
            complain(&failure);
            ExitCode::FAILURE
        }
    }
}

fn explain(error: &clap::Error) -> ExitCode {
    let message = error.to_string();
    if !error.use_stderr() {
        return match io::stdout().write_all(message.as_bytes()) {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => ExitCode::FAILURE,
            _ => ExitCode::SUCCESS,
        };
    }
    let _ = io::stderr().write_all(message.as_bytes());
    ExitCode::from(WRONG_USAGE)
}

/// Writes a message to stderr. There is nowhere to report a failure to do so.
fn complain(message: &impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "tripplug: {message}");
}

fn say(message: &impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "{message}");
}

fn print(content: &[u8]) -> Result<(), Failure> {
    io::stdout().write_all(content)?;
    Ok(())
}

fn completions(shell: clap_complete::Shell) -> Vec<u8> {
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut Cli::command(), "tripplug", &mut script);
    script
}

fn manual() -> Result<Vec<u8>, Failure> {
    let mut page = Vec::new();
    clap_mangen::Man::new(Cli::command()).render(&mut page)?;
    Ok(page)
}

fn load_known(shared: &Shared) -> Result<(PathBuf, Option<Known>), Error> {
    let path = known_path(shared.known.as_ref())?;
    let known = Known::load(&path)?;
    Ok((path, known))
}

fn run_list(args: &ListArgs) -> Result<(), Failure> {
    let (_, known) = load_known(&args.shared)?;
    let devices = system::list()?;
    let mut out = BufWriter::new(io::stdout().lock());
    run::list(&devices, known.as_ref(), args.shared.format(), &mut out)?;
    Ok(())
}

fn run_learn(args: &LearnArgs) -> Result<(), Failure> {
    let (path, old) = load_known(&args.shared)?;
    let devices = system::list()?;
    let (known, kept) = match old.filter(|_| args.add) {
        Some(mut known) => {
            let added = known.add(&devices);
            (known, Some(added))
        }
        None => (Known::from_devices(&devices), None),
    };
    known.save(&path)?;
    let mut out = BufWriter::new(io::stdout().lock());
    for device in &devices {
        match args.shared.format() {
            Format::Text => writeln!(out, "{}", device_line(device, None))?,
            Format::Json => writeln!(out, "{}", device_json(device, Some(true)))?,
        }
    }
    out.flush()?;
    match kept {
        Some(added) => say(&format!(
            "{} devices are known now, {added} of them new, in {}",
            known.len(),
            path.display()
        )),
        None => say(&format!(
            "{} devices are known now, in {}",
            known.len(),
            path.display()
        )),
    }
    Ok(())
}

fn rescan(timing: &Timing) -> Duration {
    Duration::from_secs(timing.rescan)
}

fn start<S: Source>(source: S, timing: &Timing) -> Result<(Monitor<S>, Vec<Device>), Error> {
    Monitor::start(source, rescan(timing))
}

fn run_watch(args: &WatchArgs) -> Result<(), Failure> {
    let (_, known) = load_known(&args.shared)?;
    let (mut monitor, now) = start(System::open()?, &args.timing)?;
    say(&format!("watching {} devices", now.len()));
    if let Some(caveat) = system::caveat() {
        say(&format!("tripplug: {caveat}"));
    }
    let settings = Settings {
        format: args.shared.format(),
        known: known.as_ref(),
        policy: None,
        duration: args.timing.duration.map(Duration::from_secs),
    };
    let mut out = BufWriter::new(io::stdout().lock());
    run::watch(&mut monitor, &now, &settings, &mut out)?;
    Ok(())
}

fn run_test(args: &TestArgs) -> Result<(), Failure> {
    let policy = args.policy()?;
    let (path, known) = load_known(&args.shared)?;
    if policy.unknown.is_some() && known.is_none() {
        return Err(Error::Known {
            path,
            message: "there is no list of known devices: run tripplug learn first, or every device is unknown".into(),
        }
        .into());
    }
    let (mut monitor, now) = start(System::open()?, &args.timing)?;
    say(&"testing: nothing is locked or switched off");
    say(&format!("watching {} devices", now.len()));
    if let Some(action) = policy.unknown {
        say(&format!("an unknown device would: {action}"));
    }
    for cord in &policy.cords {
        let plugged = now
            .iter()
            .any(|device| cord.device.covers(&device.identity));
        say(&format!(
            "when {} goes it would: {}{}",
            cord.device,
            cord.action,
            if plugged {
                ""
            } else {
                " (it is not plugged in now)"
            }
        ));
    }
    if let Some(caveat) = system::caveat() {
        say(&format!("tripplug: {caveat}"));
    }
    let settings = Settings {
        format: args.shared.format(),
        known: known.as_ref(),
        policy: Some(&policy),
        duration: args.timing.duration.map(Duration::from_secs),
    };
    let mut out = BufWriter::new(io::stdout().lock());
    run::watch(&mut monitor, &now, &settings, &mut out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[cfg(unix)]
    #[test]
    fn keeps_the_list_where_the_system_keeps_settings() {
        let by_xdg = default_known(env(&[("XDG_CONFIG_HOME", "/cfg"), ("HOME", "/home/a")]));
        assert_eq!(by_xdg, Some(PathBuf::from("/cfg/tripplug/known.json")));
        let relative = default_known(env(&[("XDG_CONFIG_HOME", "cfg"), ("HOME", "/home/a")]));
        let home = default_known(env(&[("HOME", "/home/a")])).unwrap();
        assert_eq!(relative, Some(home.clone()));
        assert!(home.starts_with("/home/a"));
        assert!(home.ends_with("tripplug/known.json"));
        assert_eq!(default_known(env(&[])), None);
        assert_eq!(default_known(env(&[("HOME", "home")])), None);
    }

    #[test]
    fn parses_actions_and_devices_for_a_test() {
        let args = |unknown: Option<&str>, cord: &[&str]| TestArgs {
            shared: Shared {
                known: None,
                json: false,
            },
            timing: Timing {
                duration: None,
                rescan: 10,
            },
            unknown: unknown.map(Into::into),
            cord: cord.iter().map(ToString::to_string).collect(),
        };
        let policy = args(Some("lock"), &["46d:c077", "off", "1:2#s", "lock"])
            .policy()
            .unwrap();
        assert_eq!(policy.unknown, Some(Action::Lock));
        assert_eq!(policy.cords.len(), 2);
        assert_eq!(policy.cords[1].action, Action::Lock);
        for wrong in [
            args(None, &[]),
            args(Some("halt"), &[]),
            args(None, &["zz", "off"]),
            args(None, &["1:2", "Off"]),
        ] {
            assert!(matches!(wrong.policy(), Err(Error::Usage(_))));
        }
    }

    #[test]
    fn the_wrong_action_is_written_out_safely() {
        let message = action("\u{1b}[31m").unwrap_err().to_string();
        assert!(!message.contains('\u{1b}'));
    }
}
