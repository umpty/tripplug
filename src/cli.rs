//! The command line: arguments in, output and exit code out.

use std::io::{self, BufWriter, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use clap::{Args, CommandFactory, Parser, Subcommand};

use crate::action::{FORBID, SystemActor};
use crate::device::{Device, Identity, escape};
use crate::error::Error;
use crate::known::Known;
use crate::monitor::{Monitor, Reading, SystemClock};
use crate::paths;
use crate::policy::{Action, Cord, Rules, Safety};
use crate::probe;
use crate::report::{
    Format, device_json, device_line, json_line, time, unreadable_json, unreadable_line,
};
use crate::run::{self, Actor, Alone, Around, Failure, Settings as RunSettings, Sink};
use crate::settings::{self, Settings};
use crate::state::{BEAT, Health, Log, State};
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
  tripplug on --unknown lock

list, learn, watch, test and status change nothing but the list of known
devices. on locks the computer, and switches it off only when the settings
allow it. Nothing is ever deleted, wiped or overwritten.

Exit codes:
  0    done
  1    refused to start, or the devices cannot be read or watched, or a file
       of this program cannot be used, or the output was closed, or not running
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
Watches like watch, and shows exactly what on would do at each change, with the
same rules and the same checks at the start. Nothing is locked, switched off or
changed.

--unknown ACTION       a device that is not known is plugged in, or cannot be
                       read. What is there at the start is named, not acted on
--cord DEVICE ACTION   the device is gone. It needs a serial number, as list
                       shows it, and has to be plugged in and learned. ACTION
                       is lock or off. Repeatable
--settings FILE        the settings, as for on

With --json the fields of watch, and would: null, or the action, the reason,
after_seconds and why a switch off is a lock.

Example:
  tripplug test --unknown lock --cord 046d:c52b#C2A04F11 lock";

const ON_HELP: &str = "\
Guards the computer: when a device that is not known appears, or a cord goes, it
locks the computer. Run it as a service of the system, so that it starts with the
computer. It says at the start what it watches, what it does, and what is not
safe on this machine.

The default action is lock. Off switches the computer off, and only when
allow-off was confirmed once. Off never happens within 300 s after the start of
this program or after waking up (it locks then), and waits 10 s before it
happens: a cord that is back stops it, and so does a pause. When off fails it
locks. A look that fails is tried again every second and named, and never counts
as a device that is gone.

Devices that are there at the start are named and never acted on. It refuses to
start without a list of known devices, with a cord that is not plugged in, has no
serial number or looks like another device. Nothing is deleted, wiped or
overwritten. It keeps a log, and tells status that it runs.

--unknown, --cord, --settings, --for and --rescan are as for test.

Example:
  tripplug on --unknown lock";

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
    /// Show what on would do at each change, and do nothing
    #[command(after_help = TEST_HELP)]
    Test(ActArgs),
    /// Guard the computer
    #[command(after_help = ON_HELP)]
    On(ActArgs),
    /// Ask whether on runs, and when it last saw the devices
    Status(StatusArgs),
    /// Stop on from acting for a time
    Pause(PauseArgs),
    /// Allow on to switch the computer off, and confirm it once
    AllowOff(AllowArgs),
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
    /// The settings
    #[arg(long, value_name = "FILE")]
    settings: Option<PathBuf>,
}

#[derive(Args)]
struct StatusArgs {
    /// One JSON object
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct PauseArgs {
    /// How long: 90s, 10m or 2h, at most 12h
    length: Option<String>,
    /// End the pause now
    #[arg(long, conflicts_with = "length")]
    end: bool,
}

#[derive(Args)]
struct AllowArgs {
    /// Do not ask: the confirmation is given
    #[arg(long)]
    yes: bool,
    /// Take the permission back
    #[arg(long, conflicts_with = "yes")]
    revoke: bool,
    /// The settings
    #[arg(long, value_name = "FILE")]
    settings: Option<PathBuf>,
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
        Command::Test(args) => run_act(&args, false),
        Command::On(args) => run_act(&args, true),
        Command::Status(args) => run_status(&args),
        Command::Pause(args) => run_pause(&args),
        Command::AllowOff(args) => run_allow_off(&args),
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
    log: Option<Log>,
}

impl Pipe {
    fn start(log: Option<Log>) -> Self {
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
            log,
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
        if let Some(log) = &mut self.log
            && let Some(problem) = log.line(text, SystemTime::now())
        {
            complain(&problem);
        }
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
        safety: safety(&Settings::default()),
        duration: args.timing.duration.map(Duration::from_secs),
    };
    let mut pipe = Pipe::start(None);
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

fn safety(settings: &Settings) -> Safety {
    Safety {
        off_allowed: settings.off_allowed(),
        holdoff: HOLDOFF,
        grace: GRACE,
    }
}

struct Beat {
    state: State,
    state_path: PathBuf,
    pause_path: PathBuf,
    last: Instant,
    told: bool,
}

impl Around for Beat {
    fn paused(&mut self) -> bool {
        settings::paused(&self.pause_path, SystemTime::now())
    }

    fn alive(&mut self, seen: SystemTime, blind: bool) {
        if self.last.elapsed() < BEAT {
            return;
        }
        self.last = Instant::now();
        self.state.mark(seen, blind);
        if let Err(error) = self.state.save(&self.state_path)
            && !self.told
        {
            self.told = true;
            complain(&format!("status cannot be told that this runs: {error}"));
        }
    }
}

/// Everything that test and on check before they start, and what they start with.
struct Armed {
    rules: Rules,
    known: Known,
    settings: Settings,
    monitor: Monitor<System, SystemClock>,
    readings: Vec<Reading>,
    known_path: PathBuf,
}

fn arm(args: &ActArgs) -> Result<Armed, Error> {
    let rules = args.rules()?;
    let known_path = known_path(args.shared.known.as_ref())?;
    let known = Known::load_to_act(&known_path)?;
    let settings = Settings::load(&file(args.settings.as_ref(), true, "settings.json")?)?;
    if rules.wants_off() && !settings.off_allowed() {
        return Err(Error::Refused(
            "switching off is not allowed in the settings. Use lock, or run tripplug allow-off and confirm it once".into(),
        ));
    }
    let (monitor, readings) = start(&args.timing)?;
    let present = devices_of(&readings);
    for cord in &rules.cords {
        if let Some(problem) = known.cord_problem(&cord.device, &present) {
            return Err(Error::Refused(format!(
                "the cord cannot be used: {problem}"
            )));
        }
    }
    Ok(Armed {
        rules,
        known,
        settings,
        monitor,
        readings,
        known_path,
    })
}

fn describe_rules(rules: &Rules, actor: Option<&SystemActor>) -> Vec<String> {
    let mut lines = Vec::new();
    let how = |action: Action| {
        actor.map_or_else(String::new, |actor| {
            format!(" (command: {})", actor.describe(action))
        })
    };
    if let Some(action) = rules.unknown {
        lines.push(format!(
            "a device that is not known, or cannot be read, appears: {action}{}",
            how(action)
        ));
    }
    for cord in &rules.cords {
        lines.push(format!(
            "the cord {} goes: {}{}",
            cord.device,
            cord.action,
            how(cord.action)
        ));
    }
    lines
}

fn announce(
    acting: bool,
    rules: &Rules,
    known: &Known,
    known_path: &std::path::Path,
    readings: &[Reading],
    actor: &SystemActor,
) {
    let present = devices_of(readings);
    say(&if acting {
        "on: guarding this computer".to_string()
    } else {
        "testing: nothing is locked or switched off".to_string()
    });
    say(&format!(
        "watching {}, known list {} ({})",
        count(present.len(), "device", "devices"),
        known_path.display(),
        count(known.len(), "entry", "entries")
    ));
    for line in describe_rules(rules, Some(actor)) {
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
    for thing in probe::unsafe_things() {
        say(&format!("not safe on this machine: {thing}"));
    }
    if let Some(caveat) = system::caveat() {
        say(&format!("tripplug: {caveat}"));
    }
}

fn run_act(args: &ActArgs, acting: bool) -> Result<ExitCode, Failure> {
    let Armed {
        rules,
        known,
        settings,
        mut monitor,
        readings,
        known_path,
    } = arm(args)?;
    let forbid = std::env::var_os(FORBID).is_some();
    let mut actor = SystemActor::new(&settings.commands, forbid);
    announce(acting, &rules, &known, &known_path, &readings, &actor);
    let state_dir = paths::directory(false, env);
    let mut beat = state_dir.as_ref().map(|directory| Beat {
        state: State::new(
            describe_rules(&rules, None).join("; "),
            Duration::from_secs(args.timing.rescan),
            SystemTime::now(),
        ),
        state_path: directory.join("state.json"),
        pause_path: directory.join("pause.json"),
        last: Instant::now()
            .checked_sub(BEAT)
            .unwrap_or_else(Instant::now),
        told: false,
    });
    let log = (acting)
        .then(|| {
            state_dir
                .as_ref()
                .map(|directory| Log::open(directory.join("tripplug.log")))
        })
        .flatten();
    if acting && log.is_none() {
        say(&"there is no place for the log: set HOME");
    }
    let mut pipe = Pipe::start(log);
    if acting {
        pipe.line(&format!("started, pid {}", std::process::id()));
    }
    let run_settings = RunSettings {
        format: args.shared.format(),
        known: Some(&known),
        rules: Some(&rules),
        safety: safety(&settings),
        duration: args.timing.duration.map(Duration::from_secs),
    };
    let actor_ref: Option<&mut dyn Actor> = if acting { Some(&mut actor) } else { None };
    let mut alone = Alone;
    let around: &mut dyn Around = match beat.as_mut() {
        Some(beat) => beat,
        None => &mut alone,
    };
    run::watch(
        &mut monitor,
        &readings,
        &run_settings,
        actor_ref,
        &mut pipe,
        around,
    )?;
    Ok(ExitCode::SUCCESS)
}

fn run_status(args: &StatusArgs) -> Result<ExitCode, Failure> {
    let directory = paths::directory(false, env)
        .ok_or_else(|| Error::Usage("there is no place for the state: set HOME".into()))?;
    let state = State::load(&directory.join("state.json"))?;
    let now = SystemTime::now();
    let (running, text, detail) = match &state {
        None => (
            false,
            "not running: on has not been started on this computer".to_string(),
            None,
        ),
        Some(state) => match state.health(now, crate::state::is_this_program) {
            Health::Running => (true, "running".to_string(), Some(state)),
            Health::Stuck(why) => (false, format!("not working: {why}"), Some(state)),
            Health::NotRunning(why) => (false, format!("not running: {why}"), Some(state)),
        },
    };
    let pause = settings::until(&directory.join("pause.json")).filter(|until| *until > now);
    if args.json {
        let value = serde_json::json!({
            "running": running,
            "status": text,
            "pid": detail.map(|state| state.pid),
            "seen_unix": detail.map(|state| state.seen),
            "started_unix": detail.map(|state| state.started),
            "rules": detail.map(|state| state.rules.clone()),
            "paused_until": pause.map(time),
        });
        writeln!(io::stdout(), "{}", json_line(&value))?;
    } else {
        let mut out = io::stdout().lock();
        writeln!(out, "{text}")?;
        if let Some(state) = detail {
            let ago = now
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs())
                .saturating_sub(state.seen);
            writeln!(
                out,
                "pid {}, last saw the list of devices {} s ago",
                state.pid, ago
            )?;
            writeln!(out, "guards: {}", state.rules)?;
        }
        if let Some(until) = pause {
            writeln!(out, "paused until {}", time(until))?;
        }
    }
    Ok(if running {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn run_pause(args: &PauseArgs) -> Result<ExitCode, Failure> {
    let directory = paths::directory(false, env)
        .ok_or_else(|| Error::Usage("there is no place for the state: set HOME".into()))?;
    let path = directory.join("pause.json");
    let now = SystemTime::now();
    if args.end {
        settings::end_pause(&path)?;
        say(&"the pause is over");
    } else if let Some(length) = &args.length {
        let span = settings::parse_span(length).map_err(Error::Usage)?;
        let end = settings::pause(&path, span, now)?;
        say(&format!(
            "paused until {}: on does nothing until then",
            time(end)
        ));
    } else if let Some(until) = settings::until(&path).filter(|until| *until > now) {
        say(&format!("paused until {}", time(until)));
    } else {
        say(&"not paused");
    }
    Ok(ExitCode::SUCCESS)
}

/// Only the word `off` confirms that switching off may happen.
fn confirms(answer: &str) -> bool {
    answer.trim() == "off"
}

fn run_allow_off(args: &AllowArgs) -> Result<ExitCode, Failure> {
    let path = file(args.settings.as_ref(), true, "settings.json")?;
    let mut settings = Settings::load(&path)?;
    if args.revoke {
        settings.forbid_off();
        settings.save(&path)?;
        say(&"switching off is not allowed any more");
        return Ok(ExitCode::SUCCESS);
    }
    if !args.yes {
        if !io::stdin().is_terminal() {
            return Err(Error::Usage(
                "this asks for a confirmation: run it in a terminal, or give --yes".into(),
            )
            .into());
        }
        say(&"Switching off loses work that is not saved, in every program. Type off to allow it:");
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !confirms(&answer) {
            return Err(Error::Refused("not confirmed, nothing changed".into()).into());
        }
    }
    settings.allow_off(SystemTime::now());
    settings.save(&path)?;
    say(&format!(
        "switching off is allowed, in {}. Locking stays the default",
        path.display()
    ));
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Commands;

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
            settings: None,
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
    fn only_the_word_off_confirms() {
        assert!(confirms("off\n"));
        assert!(confirms("  off "));
        for answer in ["", "\n", "y", "yes", "OFF", "of", "off now", "o ff"] {
            assert!(!confirms(answer), "{answer:?}");
        }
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
        let lines = describe_rules(&rules, None);
        assert_eq!(
            lines,
            [
                "a device that is not known, or cannot be read, appears: lock",
                "the cord 0001:0002#s goes: off"
            ]
        );
        let actor = SystemActor::new(&Commands::default(), true);
        assert!(describe_rules(&rules, Some(&actor))[0].contains("command: none"));
    }
}
