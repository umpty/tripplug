//! The command line: arguments in, output and exit code out.

use std::io::{self, BufWriter, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, SystemTime};

use clap::{Args, CommandFactory, Parser, Subcommand};

use crate::action::{FORBID, SystemActor};
use crate::control::{self, Request, Response, Server};
use crate::device::{Device, Identity, escape};
use crate::error::Error;
use crate::files;
use crate::known::Known;
use crate::monitor::{Monitor, Reading, SystemClock};
use crate::paths;
use crate::policy::{Action, Cord, Rules, Safety};
use crate::probe;
use crate::report::{
    Format, device_json, device_line, json_line, unreadable_json, unreadable_line,
};
use crate::run::{self, Actor, Alone, Around, Failure, Settings as RunSettings, Sink};
use crate::service::{self, Manager};
use crate::settings::{self, Settings};
use crate::state::Log;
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
  2    wrong usage
  3    status: paused";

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
locks the computer. To start it when you sign in, use tripplug service install.
It says at the start what it watches, what it does, and what is not safe on this
machine.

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
    /// Start on when you sign in, as a service of your own
    #[command(subcommand)]
    Service(ServiceCommand),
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
    /// Run as a service: a cord that is not plugged in yet is not armed, and is armed when
    /// it is seen
    #[arg(long)]
    service: bool,
    /// Start although the password is not asked at once after locking (macOS)
    #[arg(long)]
    accept_no_password: bool,
}

#[derive(Subcommand)]
enum ServiceCommand {
    /// Write the service and start it
    Install(InstallArgs),
    /// Stop the service and remove what install wrote
    Remove(RemoveArgs),
}

#[derive(Args)]
struct InstallArgs {
    #[command(flatten)]
    act: ActArgs,
    /// Show what would be written and run, and do nothing
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args)]
struct RemoveArgs {
    /// Show what would be removed and run, and do nothing
    #[arg(long)]
    dry_run: bool,
    /// Also remove the list of known devices, the settings and the log
    #[arg(long)]
    all: bool,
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
        Command::Service(ServiceCommand::Install(args)) => run_service_install(&args),
        Command::Service(ServiceCommand::Remove(args)) => run_service_remove(&args),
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
    if tell_on_to_read_again().is_some() {
        say(&"the on that runs reads the new list");
    }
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

/// A line that never waits: it goes to threads that write, one for the output and one for the
/// log, and a line that does not fit is dropped and counted. A reader that does not read, and a
/// disk that hangs, hold up nothing.
struct Pipe {
    sender: SyncSender<String>,
    closed: Arc<AtomicBool>,
    dropped: usize,
    log: Option<SyncSender<(SystemTime, String)>>,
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
        let log = log.map(|mut log| {
            let (sender, receiver) = mpsc::sync_channel::<(SystemTime, String)>(QUEUE);
            thread::spawn(move || {
                for (at, line) in receiver {
                    if let Some(problem) = log.line(&line, at) {
                        complain(&problem);
                    }
                }
            });
            sender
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
        if let Some(log) = &self.log {
            let _ = log.try_send((SystemTime::now(), text.to_string()));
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
        summary: Vec::new(),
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

/// What is around `on` while it runs: where `status` and `pause` reach it, and the files
/// that may change under it. The settings are read again for each switch off, and the list
/// when it changed or when `learn` says so.
struct Live {
    server: Option<Server>,
    settings_path: PathBuf,
    known_path: PathBuf,
    stamp: Option<(SystemTime, u64)>,
    /// What this account cannot do of what was asked for.
    off_note: Option<String>,
}

fn stamp_of(path: &std::path::Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// What `on` says about itself, with what only this part knows.
fn with_note(mut snapshot: control::Snapshot, note: Option<&String>) -> control::Snapshot {
    snapshot.notes.extend(note.cloned());
    snapshot
}

impl Live {
    fn with_off_note(mut self, note: Option<String>) -> Self {
        self.off_note = note;
        self
    }

    fn new(server: Option<Server>, settings_path: PathBuf, known_path: PathBuf) -> Self {
        let stamp = stamp_of(&known_path);
        Self {
            server,
            settings_path,
            known_path,
            stamp,
            off_note: None,
        }
    }

    fn end(self) {
        if let Some(server) = self.server {
            server.end();
        }
    }
}

impl Around for Live {
    fn serve(&mut self, handle: &mut dyn FnMut(Request) -> Response) {
        let mut reload = false;
        let settings_path = &self.settings_path;
        let off_note = self.off_note.clone();
        if let Some(server) = &self.server {
            server.poll(&mut |request| {
                reload |= request == Request::Reload;
                let mut response = handle(request);
                if let Response::Status(snapshot) = &mut response {
                    **snapshot = with_note(std::mem::take(&mut **snapshot), off_note.as_ref());
                    // What the settings say now, not what they said at the start.
                    snapshot.off_allowed = Settings::load_to_act(settings_path)
                        .is_ok_and(|settings| settings.off_allowed());
                }
                response
            });
        }
        if reload {
            self.stamp = None;
        }
    }

    fn off_allowed(&mut self) -> Option<bool> {
        Some(
            Settings::load_to_act(&self.settings_path).is_ok_and(|settings| settings.off_allowed()),
        )
    }

    fn refresh(&mut self) -> Option<Known> {
        let now = stamp_of(&self.known_path);
        if now == self.stamp {
            return None;
        }
        let known = Known::load_to_act(&self.known_path).ok()?;
        self.stamp = now;
        Some(known)
    }
}

/// Everything that test and on check before they start, and what they start with.
struct Armed {
    rules: Rules,
    known: Known,
    settings: Settings,
    settings_path: PathBuf,
    monitor: Monitor<System, SystemClock>,
    readings: Vec<Reading>,
    known_path: PathBuf,
}

/// The checks that need no look at the devices.
fn check_start(args: &ActArgs) -> Result<(Rules, Known, PathBuf, Settings, PathBuf), Error> {
    let rules = args.rules()?;
    let known_path = known_path(args.shared.known.as_ref())?;
    let known = Known::load_to_act(&known_path)?;
    let settings_path = file(args.settings.as_ref(), true, "settings.json")?;
    let settings = Settings::load_to_act(&settings_path)?;
    check_off_offered(rules.wants_off(), cfg!(windows))?;
    if rules.wants_off() && !settings.off_allowed() {
        return Err(Error::Refused(
            "switching off is not allowed in the settings. Use lock, or run tripplug allow-off and confirm it once".into(),
        ));
    }
    Ok((rules, known, known_path, settings, settings_path))
}

fn arm(args: &ActArgs) -> Result<Armed, Error> {
    let (rules, known, known_path, settings, settings_path) = check_start(args)?;
    let actor = SystemActor::new(&settings.commands, std::env::var_os(FORBID).is_some());
    actor.check().map_err(Error::Refused)?;
    let (monitor, readings) = start(&args.timing)?;
    let present = devices_of(&readings);
    for cord in &rules.cords {
        if let Some(problem) = known.cord_problem_for(&cord.device, &present, !args.service) {
            return Err(Error::Refused(format!(
                "the cord cannot be used: {problem}"
            )));
        }
    }
    Ok(Armed {
        rules,
        known,
        settings,
        settings_path,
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
    for cord in &rules.cords {
        if !present.iter().any(|device| device.identity == cord.device) {
            say(&format!(
                "the cord {} is not plugged in: it is not armed until it is seen",
                cord.device
            ));
        }
    }
    if rules.wants_off() {
        say(&format!(
            "switching off waits {} s after the start and after waking up (it locks then), and {} s before it happens, and it locks at once",
            HOLDOFF.as_secs(),
            GRACE.as_secs()
        ));
        say(&off_held_back_text());
        if cfg!(target_os = "macos") && !is_root() {
            say(&"switching off needs root on macOS: for this account it will lock instead");
        }
        if acting && let Some(note) = actor.off_right() {
            say(&note);
        }
    }
    let unknown_here = readings
        .iter()
        .filter(|reading| match reading {
            Reading::Read(device) => {
                device.role == crate::device::Role::Device && !known.knows(device)
            }
            Reading::Unread(unreadable) => !crate::device::is_controller_place(&unreadable.slot),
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

#[cfg(unix)]
fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

#[cfg(not(unix))]
fn is_root() -> bool {
    false
}

fn run_act(args: &ActArgs, acting: bool) -> Result<ExitCode, Failure> {
    let password = check_password(probe::password_asked(), args.accept_no_password);
    if acting {
        password?;
    } else if let Err(error) = password {
        say(&format!("on would refuse to start: {error}"));
    }
    let Armed {
        rules,
        known,
        settings,
        settings_path,
        mut monitor,
        readings,
        known_path,
    } = arm(args)?;
    let forbid = std::env::var_os(FORBID).is_some();
    let mut actor = SystemActor::new(&settings.commands, forbid);
    announce(acting, &rules, &known, &known_path, &readings, &actor);
    let state_dir = paths::directory(false, env);
    let log = acting
        .then(|| {
            state_dir
                .as_ref()
                .map(|directory| Log::open(directory.join("tripplug.log")))
        })
        .flatten();
    if acting && log.is_none() {
        say(&"there is no place for the log: set HOME");
    }
    let server = match (acting, &state_dir) {
        (true, Some(directory)) => Some(Server::start(directory.join("control.json")).map_err(
            |why| {
                Error::Refused(format!(
                    "status and pause could not be given a place to reach it: {why}"
                ))
            },
        )?),
        _ => None,
    };
    let off_note = if acting && rules.wants_off() {
        actor.off_right()
    } else {
        None
    };
    let mut live = Live::new(server, settings_path, known_path).with_off_note(off_note.clone());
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
        summary: describe_rules(&rules, None),
    };
    let actor_ref: Option<&mut dyn Actor> = if acting { Some(&mut actor) } else { None };
    let result = run::watch(
        &mut monitor,
        &readings,
        &run_settings,
        actor_ref,
        &mut pipe,
        &mut live,
    );
    live.end();
    result?;
    Ok(ExitCode::SUCCESS)
}

fn state_directory() -> Result<PathBuf, Error> {
    paths::directory(false, env)
        .ok_or_else(|| Error::Usage("there is no place for the state: set HOME".into()))
}

/// Switching off is not offered on Windows: locking is.
fn check_off_offered(wants_off: bool, windows: bool) -> Result<(), Error> {
    if wants_off && windows {
        return Err(Error::Refused(
            "switching off is not offered on Windows in this version. Use lock".into(),
        ));
    }
    Ok(())
}

/// Refuses to start when no password is asked at once after locking, unless it is accepted.
fn check_password(asked: Option<bool>, accept: bool) -> Result<(), Error> {
    if asked == Some(false) && !accept {
        return Err(Error::Refused(format!(
            "the password is not asked at once after the screen is locked, so a lock is opened again without it. Set it in {}. To start anyway, add --accept-no-password",
            probe::SCREENLOCK_PLACE
        )));
    }
    Ok(())
}

/// Waits until the running `on` answers with exactly these rules.
fn wait_for_rules(
    path: &std::path::Path,
    expected: &[String],
    limit: Duration,
) -> Result<(), String> {
    let ends = std::time::Instant::now() + limit;
    loop {
        let last = match control::ask(path, Request::Status) {
            Ok(Response::Status(snapshot)) if snapshot.rules == expected => return Ok(()),
            Ok(Response::Status(_)) => "it answers, but not with these rules".to_string(),
            Ok(_) => "it gave an answer that is not a status".to_string(),
            Err(why) => format!("it does not answer ({why})"),
        };
        if std::time::Instant::now() >= ends {
            return Err(last);
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// Tells a running `on`, if one answers, that the files changed.
fn tell_on_to_read_again() -> Option<String> {
    let directory = paths::directory(false, env)?;
    match control::ask(&directory.join("control.json"), Request::Reload) {
        Ok(Response::Done(text)) => Some(text),
        _ => None,
    }
}

/// What `status` exits with: guarding or triggered 0, not guarding 1, paused 3.
fn status_code(phase: &str) -> u8 {
    match phase {
        "guarding" | "triggered" => 0,
        "paused" => 3,
        _ => 1,
    }
}

fn run_status(args: &StatusArgs) -> Result<ExitCode, Failure> {
    let directory = state_directory()?;
    let answer = control::ask(&directory.join("control.json"), Request::Status);
    let (phase, snapshot) = match answer {
        Ok(Response::Status(snapshot)) => (snapshot.phase.clone(), Some(snapshot)),
        Ok(Response::Failed(why)) | Err(why) => {
            return not_guarding(args, &why);
        }
        Ok(Response::Done(_)) => {
            return not_guarding(args, "it gave an answer that is not a status");
        }
    };
    let code = status_code(&phase);
    let mut out = io::stdout().lock();
    if args.json {
        let value = serde_json::json!({
            "guarding": code == 0,
            "phase": phase,
            "status": snapshot,
        });
        writeln!(out, "{}", json_line(&value))?;
    } else if let Some(snapshot) = snapshot {
        writeln!(out, "{}", snapshot.phase)?;
        writeln!(
            out,
            "pid {}, last saw the list of devices {}",
            snapshot.pid, snapshot.seen
        )?;
        if let Some(seconds) = snapshot.blind_seconds {
            writeln!(
                out,
                "it cannot read the list of devices, and has not for {seconds} s"
            )?;
        }
        for cord in &snapshot.cords {
            if cord.armed {
                writeln!(out, "the cord {} is there: armed", cord.id)?;
            } else {
                writeln!(
                    out,
                    "the cord {} is not armed: it is away, and arms when it is seen",
                    cord.id
                )?;
            }
        }
        for rule in &snapshot.rules {
            writeln!(out, "guards: {rule}")?;
        }
        writeln!(
            out,
            "switching off is {}allowed; {} known devices",
            if snapshot.off_allowed { "" } else { "not " },
            snapshot.known_entries
        )?;
        if snapshot.lock_unconfirmed {
            writeln!(
                out,
                "the system does not confirm that it is locked: it tried three times and does not send it again"
            )?;
        }
        if let Some(seconds) = snapshot.off_held_back_seconds {
            writeln!(
                out,
                "switching off is held back for {seconds} s more (after the start and after waking up): a cord that goes now only locks"
            )?;
        }
        if let Some(seconds) = snapshot.off_in_seconds {
            writeln!(out, "switching off in {seconds} s unless the cord is back")?;
        }
        if let Some(until) = &snapshot.paused_until {
            writeln!(out, "paused until {until}")?;
        }
        for note in &snapshot.notes {
            writeln!(out, "{note}")?;
        }
    }
    Ok(ExitCode::from(code))
}

/// What is wrong with an installed service whose program is gone, for a person.
fn gone_program_note() -> Option<String> {
    let manager = Manager::here();
    let file = service::file_for(manager, &service_base(manager).ok()?)?;
    let text = std::fs::read_to_string(file).ok()?;
    let program = service::program_in_file(manager, &text)?;
    (!program.exists()).then(|| {
        format!(
            "the service points to {}, which is gone: run tripplug service install again",
            escape(&program.display().to_string())
        )
    })
}

fn not_guarding(args: &StatusArgs, why: &str) -> Result<ExitCode, Failure> {
    let mut text = format!("not guarding: nothing answers ({why})");
    if let Some(note) = gone_program_note() {
        text.push('\n');
        text.push_str(&note);
    }
    if args.json {
        let value = serde_json::json!({"guarding": false, "phase": "not guarding", "status": text});
        writeln!(io::stdout(), "{}", json_line(&value))?;
    } else {
        writeln!(io::stdout(), "{text}")?;
    }
    Ok(ExitCode::FAILURE)
}

fn run_pause(args: &PauseArgs) -> Result<ExitCode, Failure> {
    let directory = state_directory()?;
    let path = directory.join("control.json");
    let request = if args.end {
        Request::EndPause
    } else if let Some(length) = &args.length {
        let span = settings::parse_span(length).map_err(Error::Usage)?;
        Request::Pause(span.as_secs())
    } else {
        Request::Status
    };
    match control::ask(&path, request) {
        Ok(Response::Done(text)) => say(&text),
        Ok(Response::Status(snapshot)) => match snapshot.paused_until {
            Some(until) => say(&format!("paused until {until}")),
            None => say(&"not paused"),
        },
        Ok(Response::Failed(why)) | Err(why) => {
            return Err(Error::Refused(format!(
                "nothing was paused, because nothing that guards answers: {why}"
            ))
            .into());
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Only the word `off` confirms that switching off may happen.
fn confirms(answer: &str) -> bool {
    answer.trim() == "off"
}

fn run_allow_off(args: &AllowArgs) -> Result<ExitCode, Failure> {
    check_off_offered(!args.revoke, cfg!(windows))?;
    let path = file(args.settings.as_ref(), true, "settings.json")?;
    let mut settings = Settings::load(&path)?;
    if args.revoke {
        settings.forbid_off();
        settings.save(&path)?;
        match tell_on_to_read_again() {
            Some(_) => say(&"switching off is not allowed any more, also for the on that runs"),
            None => say(
                &"switching off is not allowed any more. No on answered: the next on that starts will not switch off either",
            ),
        }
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
    let actor = SystemActor::new(&settings.commands, std::env::var_os(FORBID).is_some());
    if let Some(note) = actor.off_right() {
        say(&note);
    }
    Ok(ExitCode::SUCCESS)
}

/// The directory that the file of the service goes under: the settings of the user for
/// systemd, the home for launchd.
fn service_base(manager: Manager) -> Result<PathBuf, Error> {
    let home = || {
        env("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| Error::Usage("there is no home: set HOME".into()))
    };
    match manager {
        Manager::Launchd | Manager::Tasks => home(),
        Manager::Systemd => match env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
        {
            Some(directory) => Ok(directory),
            None => Ok(home()?.join(".config")),
        },
    }
}

#[cfg(unix)]
fn user_id() -> u32 {
    rustix::process::getuid().as_raw()
}

#[cfg(not(unix))]
fn user_id() -> u32 {
    0
}

fn run_service_install(args: &InstallArgs) -> Result<ExitCode, Failure> {
    let act = &args.act;
    let (rules, known, known_path, settings, settings_path) = check_start(act)?;
    let actor = SystemActor::new(&settings.commands, std::env::var_os(FORBID).is_some());
    actor.check().map_err(Error::Refused)?;
    check_password(probe::password_asked(), act.accept_no_password)?;
    let present = system::list()?;
    let present = devices_of(&present);
    for cord in &rules.cords {
        if let Some(problem) = known.cord_problem_for(&cord.device, &present, false) {
            return Err(Error::Refused(format!("the cord cannot be used: {problem}")).into());
        }
    }
    let exe = std::env::current_exe()
        .map_err(|error| Error::Refused(format!("cannot tell where this program is: {error}")))?;
    let exe = match std::env::args_os().next() {
        Some(called) => {
            service::program_to_write(&called, &std::env::var_os("PATH").unwrap_or_default(), &exe)
        }
        None => exe,
    };
    let mut arguments = vec![
        "on".to_string(),
        "--service".into(),
        "--known".into(),
        known_path.display().to_string(),
        "--settings".into(),
        settings_path.display().to_string(),
        "--rescan".into(),
        act.timing.rescan.to_string(),
    ];
    if act.accept_no_password {
        arguments.push("--accept-no-password".into());
    }
    if let Some(unknown) = &act.unknown {
        arguments.extend(["--unknown".to_string(), unknown.clone()]);
    }
    for pair in act.cord.chunks(2) {
        arguments.extend(["--cord".to_string(), pair[0].clone(), pair[1].clone()]);
    }
    let manager = Manager::here();
    let plan = service::install_plan(
        manager,
        &service_base(manager)?,
        &exe,
        &arguments,
        user_id(),
    );
    let mut out = io::stdout().lock();
    if args.dry_run {
        if let Some(file) = &plan.file {
            writeln!(out, "would write {}:\n{}", file.display(), plan.content)?;
        }
        for command in plan.before.iter().chain(&plan.commands) {
            writeln!(out, "would run {}", command.join(" "))?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    if rules.wants_off() {
        writeln!(out, "{}", off_held_back_text())?;
        if let Some(note) = actor.off_right() {
            writeln!(out, "{note}")?;
        }
    }
    for line in service::install(&plan).map_err(Error::Refused)? {
        writeln!(out, "{line}")?;
    }
    let control = state_directory()?.join("control.json");
    let expected = describe_rules(&rules, None);
    wait_for_rules(&control, &expected, Duration::from_secs(20)).map_err(|why| {
        Error::Refused(format!(
            "the service was started, but it does not run with these rules yet: {why}. Look with tripplug status"
        ))
    })?;
    writeln!(out, "it runs with these rules:")?;
    for rule in &expected {
        writeln!(out, "  {rule}")?;
    }
    writeln!(
        out,
        "it runs as you, and starts when you sign in. Whoever is signed in as you can stop it or pause it: no password is asked. Look with tripplug status, remove it with tripplug service remove"
    )?;
    Ok(ExitCode::SUCCESS)
}

/// Said at install and at the start: the cord that goes early only locks.
fn off_held_back_text() -> String {
    format!(
        "switching off waits {} s after the start and after waking up: a cord that goes earlier only locks, and the switching off does not come later",
        HOLDOFF.as_secs()
    )
}

/// What the program leaves in its directories: the list, the settings and the log, and the old
/// copies that it made of the list and the log.
fn state_files(
    known: &std::path::Path,
    settings: &std::path::Path,
    log: &std::path::Path,
) -> Vec<PathBuf> {
    let next_to = |path: &std::path::Path, extra: &str| {
        let mut name = path.as_os_str().to_os_string();
        name.push(extra);
        PathBuf::from(name)
    };
    vec![
        known.to_path_buf(),
        next_to(known, ".old"),
        settings.to_path_buf(),
        log.to_path_buf(),
        next_to(log, ".1"),
    ]
}

fn run_service_remove(args: &RemoveArgs) -> Result<ExitCode, Failure> {
    let manager = Manager::here();
    let plan = service::remove_plan(manager, &service_base(manager)?, user_id());
    let state = state_directory()?;
    let control = state.join("control.json");
    let files = state_files(
        &known_path(None)?,
        &file(None, true, "settings.json")?,
        &state.join("tripplug.log"),
    );
    let mut out = io::stdout().lock();
    if args.dry_run {
        for command in &plan.commands {
            writeln!(out, "would run {}", command.join(" "))?;
        }
        if let Some(file) = &plan.file {
            writeln!(out, "would remove {}", file.display())?;
        }
        writeln!(out, "would remove {}", control.display())?;
        for file in files.iter().filter(|file| file.exists()) {
            if args.all {
                writeln!(out, "would remove {}", file.display())?;
            } else {
                writeln!(out, "stays: {}", file.display())?;
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    for line in service::remove(&plan).map_err(Error::Refused)? {
        writeln!(out, "{line}")?;
    }
    for line in files::clear_state(&files, &control, args.all).map_err(Error::Refused)? {
        writeln!(out, "{line}")?;
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::fake::{FakeClock, Script, read};
    use crate::monitor::{Notice, Source};
    use crate::settings::Commands;

    #[test]
    fn status_codes_by_phase() {
        assert_eq!(status_code("guarding"), 0);
        assert_eq!(status_code("triggered"), 0);
        assert_eq!(status_code("paused"), 3);
        assert_eq!(status_code("not guarding"), 1);
    }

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
            service: false,
            accept_no_password: false,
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

    #[test]
    fn the_settings_are_read_again_for_each_switch_off() {
        let directory = tempfile::tempdir().unwrap();
        let settings_path = directory.path().join("settings.json");
        let mut live = Live::new(
            None,
            settings_path.clone(),
            directory.path().join("known.json"),
        );
        assert_eq!(live.off_allowed(), Some(false), "no settings: not allowed");
        let mut settings = Settings::default();
        settings.allow_off(SystemTime::now());
        settings.save(&settings_path).unwrap();
        assert_eq!(live.off_allowed(), Some(true));
        settings.forbid_off();
        settings.save(&settings_path).unwrap();
        assert_eq!(
            live.off_allowed(),
            Some(false),
            "taken back, and the next switch off knows"
        );
        std::fs::write(&settings_path, "damaged").unwrap();
        assert_eq!(
            live.off_allowed(),
            Some(false),
            "a file that cannot be read does not allow it"
        );
    }

    #[test]
    fn the_list_is_read_again_when_it_changes_and_a_bad_one_is_not_taken() {
        let directory = tempfile::tempdir().unwrap();
        let known_path = directory.path().join("known.json");
        let one = Known::from_devices(&[crate::device::tests::device("a", "1:2")]);
        one.save(&known_path).unwrap();
        let mut live = Live::new(
            None,
            directory.path().join("settings.json"),
            known_path.clone(),
        );
        assert_eq!(live.refresh(), None, "nothing changed");
        let two = Known::from_devices(&[
            crate::device::tests::device("a", "1:2"),
            crate::device::tests::device("b", "3:4"),
        ]);
        two.save(&known_path).unwrap();
        assert_eq!(live.refresh(), Some(two));
        assert_eq!(live.refresh(), None);
        std::fs::write(&known_path, "damaged").unwrap();
        assert_eq!(live.refresh(), None, "a damaged list is not taken");
    }

    #[test]
    fn a_reload_makes_the_list_be_read_again_even_when_it_looks_the_same() {
        let directory = tempfile::tempdir().unwrap();
        let known_path = directory.path().join("known.json");
        Known::from_devices(&[crate::device::tests::device("a", "1:2")])
            .save(&known_path)
            .unwrap();
        let control_path = directory.path().join("control.json");
        let server = Server::start(control_path.clone()).unwrap();
        let mut live = Live::new(
            Some(server),
            directory.path().join("settings.json"),
            known_path,
        );
        assert_eq!(live.refresh(), None);
        let asker = thread::spawn(move || control::ask(&control_path, Request::Reload));
        let mut answered = false;
        for _ in 0..200 {
            live.serve(&mut |_| {
                answered = true;
                Response::Done("ok".into())
            });
            if answered {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(answered);
        assert!(asker.join().unwrap().is_ok());
        assert!(live.refresh().is_some());
        live.end();
    }

    #[test]
    fn the_old_copies_are_named_with_what_stays() {
        let files = state_files(
            std::path::Path::new("/c/known.json"),
            std::path::Path::new("/c/settings.json"),
            std::path::Path::new("/s/tripplug.log"),
        );
        let names: Vec<String> = files
            .iter()
            .map(|file| file.display().to_string())
            .collect();
        assert_eq!(
            names,
            [
                "/c/known.json",
                "/c/known.json.old",
                "/c/settings.json",
                "/s/tripplug.log",
                "/s/tripplug.log.1"
            ]
        );
    }

    #[test]
    fn switching_off_is_not_offered_on_windows_and_locking_is() {
        let refused = check_off_offered(true, true).unwrap_err().to_string();
        assert!(refused.contains("not offered on Windows"), "{refused}");
        assert!(check_off_offered(false, true).is_ok());
        assert!(check_off_offered(true, false).is_ok());
    }

    #[test]
    fn no_password_at_once_after_locking_is_refused_unless_it_is_accepted() {
        assert!(check_password(Some(true), false).is_ok());
        assert!(
            check_password(None, false).is_ok(),
            "not asked here, or not told"
        );
        let refused = check_password(Some(false), false).unwrap_err().to_string();
        assert!(refused.contains(probe::SCREENLOCK_PLACE), "{refused}");
        assert!(refused.contains("--accept-no-password"), "{refused}");
        assert!(check_password(Some(false), true).is_ok());
    }

    #[test]
    fn the_install_waits_for_the_rules_it_wrote_and_only_those() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.json");
        let server = Server::start(path.clone()).unwrap();
        let rules = vec!["a device that is not known appears: lock".to_string()];
        let answering = rules.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let helper = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                server.poll(&mut |_| {
                    Response::Status(Box::new(control::Snapshot {
                        rules: answering.clone(),
                        ..control::Snapshot::default()
                    }))
                });
                thread::sleep(Duration::from_millis(10));
            }
            server.end();
        });
        assert_eq!(
            wait_for_rules(&path, &rules, Duration::from_secs(5)),
            Ok(())
        );
        let other = vec!["the cord 1:2#x goes: lock".to_string()];
        let error = wait_for_rules(&path, &other, Duration::from_millis(600)).unwrap_err();
        assert!(error.contains("not with these rules"), "{error}");
        stop.store(true, Ordering::Relaxed);
        helper.join().unwrap();
        let none = wait_for_rules(&path, &rules, Duration::from_millis(300)).unwrap_err();
        assert!(none.contains("does not answer"), "{none}");
    }

    #[cfg(unix)]
    #[test]
    fn a_list_that_others_can_write_is_not_taken_over_while_on_runs() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let known_path = directory.path().join("known.json");
        Known::from_devices(&[crate::device::tests::device("a", "1:2")])
            .save(&known_path)
            .unwrap();
        let mut live = Live::new(
            None,
            directory.path().join("settings.json"),
            known_path.clone(),
        );
        Known::from_devices(&[
            crate::device::tests::device("a", "1:2"),
            crate::device::tests::device("evil", "6:6"),
        ])
        .save(&known_path)
        .unwrap();
        std::fs::set_permissions(&known_path, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(live.refresh(), None);
    }

    #[test]
    fn what_the_account_may_not_do_is_in_the_status() {
        let snapshot = with_note(
            control::Snapshot::default(),
            Some(&"this account may not switch off: it will only lock".to_string()),
        );
        assert_eq!(
            snapshot.notes,
            ["this account may not switch off: it will only lock"]
        );
    }

    /// Waits a little for real, so that a question from another thread can come.
    struct Sleepy(Script);
    impl Source for Sleepy {
        fn look(&mut self) -> Result<Vec<Reading>, Error> {
            self.0.look()
        }
        fn wait(&mut self, timeout: Duration) -> Result<Option<Notice>, Error> {
            thread::sleep(Duration::from_millis(4));
            self.0.wait(timeout)
        }
    }

    #[test]
    fn status_pause_and_the_action_work_through_the_real_loop_and_the_real_control() {
        use crate::run::tests::{Lines, Log, Recorder};

        let directory = tempfile::tempdir().unwrap();
        let control_path = directory.path().join("control.json");
        let clock = FakeClock::new();
        let mut script = Script::new(&clock, vec![read("k", "1:2#mine")]);
        script
            .timeline
            .push((Duration::from_secs(0), Ok(vec![read("k", "1:2#mine")])));
        script.timeline.push((
            Duration::from_secs(150),
            Ok(vec![read("k", "1:2#mine"), read("s", "9:9#evil")]),
        ));
        script.notices.push_back((
            Duration::from_secs(150),
            Notice {
                added: true,
                slot: Some("s".into()),
                vendor: None,
                product: None,
            },
        ));
        let known = Known::from_devices(&[crate::device::tests::device("k", "1:2#mine")]);
        let rules = Rules {
            unknown: Some(Action::Lock),
            cords: vec![],
        };
        let (mut monitor, readings) =
            Monitor::start(Sleepy(script), clock, Duration::from_secs(3600)).unwrap();
        let server = Server::start(control_path.clone()).unwrap();
        let mut live = Live::new(
            Some(server),
            directory.path().join("settings.json"),
            directory.path().join("known.json"),
        );
        let client = {
            let path = control_path.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(100));
                let first = control::ask(&path, Request::Status).unwrap();
                let paused = control::ask(&path, Request::Pause(3600)).unwrap();
                let second = control::ask(&path, Request::Status).unwrap();
                let ended = control::ask(&path, Request::EndPause).unwrap();
                (first, paused, second, ended)
            })
        };
        let settings = RunSettings {
            format: Format::Text,
            known: Some(&known),
            rules: Some(&rules),
            safety: safety(&Settings::default()),
            duration: Some(Duration::from_secs(200)),
            summary: describe_rules(&rules, None),
        };
        let log: Log = std::rc::Rc::default();
        let mut sink = Lines(std::rc::Rc::clone(&log), false);
        let mut recorder = Recorder {
            log: std::rc::Rc::clone(&log),
            fail: vec![],
        };
        let outcome = run::watch(
            &mut monitor,
            &readings,
            &settings,
            Some(&mut recorder),
            &mut sink,
            &mut live,
        )
        .unwrap();
        live.end();
        let (first, paused, second, ended) = client.join().unwrap();
        let phase = |response: &Response| match response {
            Response::Status(snapshot) => snapshot.phase.clone(),
            other => format!("{other:?}"),
        };
        assert_eq!(phase(&first), "guarding");
        assert!(matches!(paused, Response::Done(_)));
        assert_eq!(phase(&second), "paused");
        assert!(matches!(ended, Response::Done(_)));
        assert_eq!(
            outcome.done,
            [Action::Lock],
            "the stranger after the pause locked"
        );
        assert!(!control_path.exists(), "nothing answers after it ends");
        if let Response::Status(snapshot) = first {
            assert_eq!(
                snapshot.rules,
                ["a device that is not known, or cannot be read, appears: lock"]
            );
            assert_eq!(snapshot.pid, std::process::id());
        }
    }
}
