//! The command line: arguments in, output and exit code out.

use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;
use std::time::Duration;

use clap::{Args, CommandFactory, Parser, Subcommand};

use crate::device::{Device, Identity, escape};
use crate::error::Error;
use crate::known::Known;
use crate::monitor::{Monitor, Reading, SystemClock};
use crate::paths;
use crate::policy::{Action, Cord, Rules, Safety};
use crate::report::{
    Format, device_json, device_line, json_line, unreadable_json, unreadable_line,
};
use crate::run::{self, Alone, Failure, Settings as RunSettings, Sink};
use crate::system::{self, System};

const WRONG_USAGE: u8 = 2;
const MAX_SECONDS: u64 = 366 * 24 * 3600;
const MAX_RESCAN: u64 = 3600;
/// Switching off waits this long after the start of the program and after waking up.
pub const HOLDOFF: Duration = Duration::from_secs(300);
/// Switching off waits this long, and can be stopped in that time.
pub const GRACE: Duration = Duration::from_secs(10);
const QUEUE: usize = 1024;

const HELP: &str = "\
Examples:
  tripplug list
  tripplug learn
  tripplug test --unknown lock --cord 046d:c52b#C2A04F11 lock

Nothing here locks, switches off or changes anything but the list of known
devices. Nothing is ever deleted, wiped or overwritten.

Exit codes:
  0    done
  1    refused to start, or the devices cannot be read or watched, or a file
       of this program cannot be used, or the output was closed
  2    wrong usage";

const LIST_HELP: &str = "\
A device is known when its vendor, product, serial number and functions are the
ones that learn saw. Without that list nothing is marked. A device that the
system has and that cannot be read is shown as such.

With --json every line is one device:
  id, vendor, product, serial, manufacturer, name, classes, kind, role, place
  known  true or false, and null when there is no list of known devices
or, for what cannot be read: readable (false), slot, place, vendor, product,
why.

Example:
  tripplug list --json";

const LEARN_HELP: &str = "\
Makes the devices that are plugged in now the list of known ones, and shows each
of them. Unplug what you do not know first: whatever is plugged in now is
trusted.

Without --add the old list is replaced, and kept as known.json.old. What the
new list drops is named. A device is told apart by its vendor, product, serial
number and functions. A device that has no serial number is known as its model,
and two devices that look the same are one entry. A device that cannot be read
is not learned, and is named.

--cord DEVICE checks that a device can be worn as a cord: it has a serial
number, no other device looks like it, and it is plugged in. Otherwise nothing
is written.

Example:
  tripplug learn";

const WATCH_HELP: &str = "\
Shows each device that is plugged in or unplugged, when it was seen, and whether
it is known. A device is gone when two looks, 250 ms apart, do not find it. A
look that fails is tried again every second and named. Every --rescan seconds
the list is read again, and a change that came without a notice is shown with
that said.

With --json every line is one change: the fields of list, and
  event   plugged, unplugged, unreadable, unreadable_gone, read, plugged_gone,
          blind, sighted or deaf
  at      UTC time with milliseconds, and unix_micros the same in microseconds
  via     notice, or rescan for a change that only the new look showed

It ends at --for, or when the output is closed (exit 1).

Example:
  tripplug watch --for 60 --json";

const TEST_HELP: &str = "\
Watches like watch, and shows what a guard would do at each change. Nothing is
locked, switched off or changed.

--unknown ACTION       a device that is not known is plugged in, or cannot be
                       read. What is there at the start is named, not acted on
--cord DEVICE ACTION   the device is gone. It needs a serial number, as list
                       shows it, and has to be plugged in and learned. ACTION
                       is lock or off. Repeatable

It refuses to start without a list of known devices, and with a cord that is not
plugged in, has no serial number or looks like another device.

With --json the fields of watch, and would: null, or the action, the reason,
after_seconds and why a switch off is a lock.

Example:
  tripplug test --unknown lock --cord 046d:c52b#C2A04F11 lock";

#[derive(Parser)]
#[command(
    name = "tripplug",
    version,
    about = "Locks or switches off your own computer when an unknown USB device appears or a device you wear as a cord goes",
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
    Test(ActArgs),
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
    /// Check that this device can be worn as a cord
    #[arg(long, value_name = "DEVICE")]
    cord: Vec<String>,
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
struct ActArgs {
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

fn parse_action(text: &str) -> Result<Action, Error> {
    match text {
        "lock" => Ok(Action::Lock),
        "off" => Ok(Action::Off),
        other => Err(Error::Usage(format!(
            "{} is not an action: write lock or off",
            escape(&other.chars().take(40).collect::<String>())
        ))),
    }
}

impl ActArgs {
    fn rules(&self) -> Result<Rules, Error> {
        let unknown = self.unknown.as_deref().map(parse_action).transpose()?;
        let cords = self
            .cord
            .chunks(2)
            .map(|pair| {
                Ok(Cord {
                    device: pair[0]
                        .parse::<Identity>()
                        .map_err(|error| Error::Usage(error.to_string()))?,
                    action: parse_action(&pair[1])?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        if unknown.is_none() && cords.is_empty() {
            return Err(Error::Usage(
                "nothing to guard: give --unknown or --cord".into(),
            ));
        }
        Ok(Rules { unknown, cords })
    }
}

fn env(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
}

fn file(option: Option<&PathBuf>, config: bool, name: &str) -> Result<PathBuf, Error> {
    option
        .cloned()
        .or_else(|| paths::directory(config, env).map(|directory| directory.join(name)))
        .ok_or_else(|| {
            Error::Usage(format!(
                "there is no place for {name}: set HOME, or name the file with an option"
            ))
        })
}

fn known_path(option: Option<&PathBuf>) -> Result<PathBuf, Error> {
    file(option, true, "known.json")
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
    exit_code(result)
}

/// The exit code for what a command came to, after saying what went wrong.
fn exit_code(result: Result<ExitCode, Failure>) -> ExitCode {
    match result {
        Ok(code) => code,
        Err(Failure::Error(Error::Usage(message))) => {
            complain(&message);
            ExitCode::from(WRONG_USAGE)
        }
        Err(Failure::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe => {
            complain(&"the output was closed, so the watching stopped");
            ExitCode::FAILURE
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

fn print(content: &[u8]) -> Result<ExitCode, Failure> {
    io::stdout().write_all(content)?;
    Ok(ExitCode::SUCCESS)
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

fn devices_of(readings: &[Reading]) -> Vec<Device> {
    readings
        .iter()
        .filter_map(|reading| match reading {
            Reading::Read(device) => Some(device.clone()),
            Reading::Unread(_) => None,
        })
        .collect()
}

fn count(number: usize, one: &str, many: &str) -> String {
    if number == 1 {
        format!("1 {one}")
    } else {
        format!("{number} {many}")
    }
}

fn run_list(args: &ListArgs) -> Result<ExitCode, Failure> {
    let (_, known) = load_known(&args.shared)?;
    let readings = system::list()?;
    let mut out = BufWriter::new(io::stdout().lock());
    run::list(&readings, known.as_ref(), args.shared.format(), &mut out)?;
    if readings.is_empty() {
        say(&"no USB devices");
    }
    Ok(ExitCode::SUCCESS)
}

fn run_learn(args: &LearnArgs) -> Result<ExitCode, Failure> {
    let (path, old) = load_known(&args.shared)?;
    let readings = system::list()?;
    let devices = devices_of(&readings);
    let (known, added) = match old.clone().filter(|_| args.add) {
        Some(mut known) => {
            let added = known.add(&devices);
            (known, Some(added))
        }
        None => (Known::from_devices(&devices), None),
    };
    for text in &args.cord {
        let cord: Identity = text
            .parse()
            .map_err(|error: crate::device::IdentityError| Error::Usage(error.to_string()))?;
        if let Some(problem) = known.cord_problem(&cord, &devices) {
            return Err(Error::Refused(format!("{problem}. Nothing was written")).into());
        }
    }
    known.save(&path)?;
    let mut out = BufWriter::new(io::stdout().lock());
    for reading in &readings {
        let line = match (reading, args.shared.format()) {
            (Reading::Read(device), Format::Text) => device_line(device, None),
            (Reading::Read(device), Format::Json) => json_line(&device_json(device, Some(true))),
            (Reading::Unread(unreadable), Format::Text) => unreadable_line(unreadable),
            (Reading::Unread(unreadable), Format::Json) => json_line(&unreadable_json(unreadable)),
        };
        writeln!(out, "{line}")?;
    }
    out.flush()?;
    drop(out);
    learned_notes(&known, old.as_ref(), added, &devices, &readings, &path);
    Ok(ExitCode::SUCCESS)
}

fn learned_notes(
    known: &Known,
    old: Option<&Known>,
    added: Option<usize>,
    devices: &[Device],
    readings: &[Reading],
    path: &std::path::Path,
) {
    let total = count(known.len(), "device is", "devices are");
    match added {
        Some(added) => say(&format!(
            "{total} known now, {added} of them new, in {}",
            path.display()
        )),
        None => say(&format!("{total} known now, in {}", path.display())),
    }
    if readings.is_empty() {
        say(&"no USB devices");
    }
    if let Some(old) = old.filter(|_| added.is_none()) {
        let dropped = old.dropped_by(known);
        if !dropped.is_empty() {
            say(&format!(
                "no longer known: {}. The old list is in {}.old",
                dropped.join("; "),
                path.display()
            ));
        }
    }
    for entry in known.entries() {
        if entry.identity.serial.is_none() && !entry.hub {
            say(&format!(
                "{}: no serial number, so every device of this model counts as this one, and it cannot be a cord",
                entry.identity
            ));
        }
        if entry.copies > 1 {
            say(&format!(
                "{}: {} devices look the same and count as one",
                entry.identity, entry.copies
            ));
        }
    }
    let unread = readings.len() - devices.len();
    if unread > 0 {
        say(&format!(
            "{} cannot be read and is not learned: it will count as unknown",
            count(unread, "device", "devices")
        ));
    }
}

/// A line that never waits: it goes to a thread that writes, and a line that does not fit
/// is dropped and counted.
struct Pipe {
    sender: SyncSender<String>,
    closed: Arc<AtomicBool>,
    dropped: usize,
}

impl Pipe {
    fn start() -> Self {
        let (sender, receiver) = mpsc::sync_channel::<String>(QUEUE);
        let closed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&closed);
        thread::spawn(move || {
            let mut out = io::stdout().lock();
            for line in receiver {
                if !flag.load(Ordering::Relaxed)
                    && (writeln!(out, "{line}").is_err() || out.flush().is_err())
                {
                    flag.store(true, Ordering::Relaxed);
                }
            }
        });
        Self {
            sender,
            closed,
            dropped: 0,
        }
    }

    fn send(&mut self, text: String) {
        match self.sender.try_send(text) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(_)) => self.dropped += 1,
        }
    }
}

impl Sink for Pipe {
    fn line(&mut self, text: &str) {
        if self.dropped > 0 {
            let note = format!(
                "{} lines were not shown, because the output does not keep up",
                self.dropped
            );
            if self.sender.try_send(note).is_ok() {
                self.dropped = 0;
            }
        }
        self.send(text.to_string());
    }

    fn closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }
}

fn run_watch(args: &WatchArgs) -> Result<ExitCode, Failure> {
    let (_, known) = load_known(&args.shared)?;
    let (mut monitor, readings) = start(&args.timing)?;
    say(&format!(
        "watching {}",
        count(devices_of(&readings).len(), "device", "devices")
    ));
    if let Some(caveat) = system::caveat() {
        say(&format!("tripplug: {caveat}"));
    }
    let settings = RunSettings {
        format: args.shared.format(),
        known: known.as_ref(),
        rules: None,
        safety: SAFETY,
        duration: args.timing.duration.map(Duration::from_secs),
    };
    let mut pipe = Pipe::start();
    run::watch(
        &mut monitor,
        &readings,
        &settings,
        None,
        &mut pipe,
        &mut Alone,
    )?;
    Ok(ExitCode::SUCCESS)
}

fn start(timing: &Timing) -> Result<(Monitor<System, SystemClock>, Vec<Reading>), Error> {
    Monitor::start(
        System::open()?,
        SystemClock::new(),
        Duration::from_secs(timing.rescan),
    )
}

/// What a test assumes: switching off is allowed, and it waits as on does. The settings
/// that say whether it really is come with the program that acts.
const SAFETY: Safety = Safety {
    off_allowed: true,
    holdoff: HOLDOFF,
    grace: GRACE,
};

fn describe_rules(rules: &Rules) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(action) = rules.unknown {
        lines.push(format!(
            "a device that is not known, or cannot be read, appears: {action}"
        ));
    }
    for cord in &rules.cords {
        lines.push(format!("the cord {} goes: {}", cord.device, cord.action));
    }
    lines
}

fn run_test(args: &ActArgs) -> Result<ExitCode, Failure> {
    let rules = args.rules()?;
    let known_path = known_path(args.shared.known.as_ref())?;
    let known = Known::load_to_act(&known_path)?;
    let (mut monitor, readings) = start(&args.timing)?;
    let present = devices_of(&readings);
    for cord in &rules.cords {
        if let Some(problem) = known.cord_problem(&cord.device, &present) {
            return Err(Error::Refused(format!("the cord cannot be used: {problem}")).into());
        }
    }
    say(&"testing: nothing is locked or switched off");
    say(&format!(
        "watching {}, known list {} ({})",
        count(present.len(), "device", "devices"),
        known_path.display(),
        count(known.len(), "entry", "entries")
    ));
    for line in describe_rules(&rules) {
        say(&format!("when {line}"));
    }
    if rules.wants_off() {
        say(&format!(
            "switching off waits {} s after the start and after waking up (it locks then), and {} s before it happens",
            HOLDOFF.as_secs(),
            GRACE.as_secs()
        ));
    }
    let unknown_here = readings
        .iter()
        .filter(|reading| match reading {
            Reading::Read(device) => {
                device.role == crate::device::Role::Device && !known.knows(device)
            }
            Reading::Unread(_) => true,
        })
        .count();
    if unknown_here > 0 {
        say(&format!(
            "{} here now and not acted on",
            count(unknown_here, "device is", "devices are")
        ));
    }
    if let Some(caveat) = system::caveat() {
        say(&format!("tripplug: {caveat}"));
    }
    let settings = RunSettings {
        format: args.shared.format(),
        known: Some(&known),
        rules: Some(&rules),
        safety: SAFETY,
        duration: args.timing.duration.map(Duration::from_secs),
    };
    let mut pipe = Pipe::start();
    run::watch(
        &mut monitor,
        &readings,
        &settings,
        None,
        &mut pipe,
        &mut Alone,
    )?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(unknown: Option<&str>, cord: &[&str]) -> ActArgs {
        ActArgs {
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
        }
    }

    #[test]
    fn parses_actions_and_devices_for_a_rule() {
        let rules = act(Some("lock"), &["46d:c077#s", "off", "1:2#t", "lock"])
            .rules()
            .unwrap();
        assert_eq!(rules.unknown, Some(Action::Lock));
        assert_eq!(rules.cords.len(), 2);
        assert_eq!(rules.cords[1].action, Action::Lock);
        for wrong in [
            act(None, &[]),
            act(Some("halt"), &[]),
            act(None, &["zz", "off"]),
            act(None, &["1:2#s", "Off"]),
        ] {
            assert!(matches!(wrong.rules(), Err(Error::Usage(_))));
        }
    }

    #[test]
    fn the_wrong_action_is_written_out_safely() {
        let message = parse_action("\u{1b}[31m").unwrap_err().to_string();
        assert!(!message.contains('\u{1b}'));
    }

    #[test]
    fn a_closed_output_is_a_failure_and_never_a_success() {
        let shown = |result| format!("{:?}", exit_code(result));
        let closed = Failure::Output(io::ErrorKind::BrokenPipe.into());
        assert_eq!(shown(Err(closed)), format!("{:?}", ExitCode::FAILURE));
        assert_eq!(
            shown(Err(Failure::Output(io::ErrorKind::PermissionDenied.into()))),
            format!("{:?}", ExitCode::FAILURE)
        );
        assert_eq!(
            shown(Err(Failure::Error(Error::Usage("x".into())))),
            format!("{:?}", ExitCode::from(2))
        );
        assert_eq!(
            shown(Err(Failure::Error(Error::Refused("x".into())))),
            format!("{:?}", ExitCode::FAILURE)
        );
        assert_eq!(
            shown(Ok(ExitCode::SUCCESS)),
            format!("{:?}", ExitCode::SUCCESS)
        );
    }

    #[test]
    fn counts_in_words() {
        assert_eq!(count(1, "device", "devices"), "1 device");
        assert_eq!(count(0, "device", "devices"), "0 devices");
        assert_eq!(count(2, "entry", "entries"), "2 entries");
    }

    #[test]
    fn a_file_is_named_by_the_option_or_the_place_of_the_system() {
        let given = PathBuf::from("/x/known.json");
        assert_eq!(file(Some(&given), true, "known.json").unwrap(), given);
    }

    #[test]
    fn describes_the_rules() {
        let rules = Rules {
            unknown: Some(Action::Lock),
            cords: vec![Cord {
                device: "1:2#s".parse().unwrap(),
                action: Action::Off,
            }],
        };
        assert_eq!(
            describe_rules(&rules),
            [
                "a device that is not known, or cannot be read, appears: lock",
                "the cord 0001:0002#s goes: off"
            ]
        );
    }
}
