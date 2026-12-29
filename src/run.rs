//! The commands, with their input and output given: no files and no system here.
//!
//! What a change calls for is decided and done before a line about it is written. A
//! reader that does not read, or that goes away, never holds the watching up.

use std::io;
use std::time::{Duration, SystemTime};

use crate::control::{CordState, Request, Response, Snapshot};
use crate::device::{Role, is_controller_place};
use crate::error::Error;
use crate::guard::{Effect, FAST_TRIES, Guard, Key};
use crate::known::Known;
use crate::monitor::{Clock, Event, Kind, Monitor, Reading, Source, Subject};
use crate::policy::{Action, Plan, Reason, Rules, Safety, Verdict};
use crate::report::{
    Format, Outcome, device_json, device_line, event_json, event_line, json_line, unreadable_json,
    unreadable_line,
};
use crate::settings::MAX_PAUSE;

/// How long to wait for a change before looking at the end time again.
const SLICE: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum Failure {
    #[error(transparent)]
    Error(#[from] Error),
    #[error("cannot write the output: {0}")]
    Output(#[from] io::Error),
}

/// Where lines for people go. It never blocks: a line that cannot go is dropped.
pub trait Sink {
    fn line(&mut self, text: &str);
    /// Whether the reader of the lines has gone.
    fn closed(&self) -> bool {
        false
    }
}

/// What carries out an action. Only the real one touches the system.
pub trait Actor {
    fn act(&mut self, action: Action) -> Result<(), String>;
}

/// What is around the watching: what `status` and `pause` ask, and what may have changed
/// in the files since the start.
pub trait Around {
    /// Answers what was asked since the last time.
    fn serve(&mut self, _handle: &mut dyn FnMut(Request) -> Response) {}
    /// Whether the settings allow switching off now. They are read again for each switch off.
    fn off_allowed(&mut self) -> Option<bool> {
        None
    }
    /// The list of known devices, when it is another one than before.
    fn refresh(&mut self) -> Option<Known> {
        None
    }
}

pub struct Alone;

impl Around for Alone {}

pub struct Settings<'a> {
    pub format: Format,
    pub known: Option<&'a Known>,
    /// When set, every change is judged and what would happen is shown.
    pub rules: Option<&'a Rules>,
    pub safety: Safety,
    /// How long to watch. Without it, until stopped.
    pub duration: Option<Duration>,
    /// What the rules say, for `status`.
    pub summary: Vec<String>,
}

/// How a watch ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome2 {
    /// How many changes would have made something happen.
    pub would_act: usize,
    /// What was done, in order.
    pub done: Vec<Action>,
}

pub fn list(
    readings: &[Reading],
    known: Option<&Known>,
    format: Format,
    out: &mut impl io::Write,
) -> io::Result<()> {
    for reading in readings {
        let line = match (reading, format) {
            (Reading::Read(device), Format::Text) => {
                device_line(device, known.map(|known| known.knows(device)))
            }
            (Reading::Read(device), Format::Json) => {
                json_line(&device_json(device, known.map(|known| known.knows(device))))
            }
            (Reading::Unread(unreadable), Format::Text) => unreadable_line(unreadable),
            (Reading::Unread(unreadable), Format::Json) => json_line(&unreadable_json(unreadable)),
        };
        writeln!(out, "{line}")?;
    }
    out.flush()
}

/// A pause: it ends when the time awake or the clock says so, whichever is first, so that a
/// clock that is set back cannot make it longer.
struct Pause {
    awake_end: Duration,
    wall_end: SystemTime,
}

struct State {
    guard: Guard,
    pause: Option<Pause>,
    /// The strangers that were here when the last pause ended, and the cords that went in it.
    strangers_after_pause: Vec<String>,
    cords_after_pause: Vec<String>,
    /// The cords that go while it is paused.
    left_in_pause: Vec<String>,
    /// The waking up that was already dealt with.
    woke_seen: Option<Duration>,
}

/// Shows the changes as they come, and with rules judges them. With an actor it does what
/// the rules call for. Ends only at `settings.duration`, or with an error that is not about
/// one look.
pub fn watch<S: Source, C: Clock>(
    monitor: &mut Monitor<S, C>,
    start: &[Reading],
    settings: &Settings<'_>,
    mut actor: Option<&mut dyn Actor>,
    sink: &mut dyn Sink,
    around: &mut dyn Around,
) -> Result<Outcome2, Failure> {
    let ends = settings
        .duration
        .map(|duration| monitor.elapsed() + duration);
    let mut list = settings.known.cloned().unwrap_or_default();
    let mut outcome = Outcome2 {
        would_act: 0,
        done: Vec::new(),
    };
    let cords = settings.rules.map_or_else(Vec::new, |rules| {
        rules.cords.iter().map(|cord| cord.device.clone()).collect()
    });
    let mut state = State {
        guard: Guard::new(
            cords,
            settings.rules.is_some_and(|rules| rules.unknown.is_some()),
        ),
        pause: None,
        strangers_after_pause: Vec::new(),
        cords_after_pause: Vec::new(),
        left_in_pause: Vec::new(),
        woke_seen: None,
    };
    for reading in start {
        if let Reading::Read(device) = reading {
            state.guard.arm(&device.identity);
        }
    }
    if let Some(rules) = settings.rules {
        name_what_is_there(start, rules, &list, settings, sink);
    }
    loop {
        if let Some(new) = around.refresh() {
            sink.line(&format!(
                "the list of known devices changed: {} entries",
                new.len()
            ));
            list = new;
        }
        end_a_pause_that_is_over(monitor, &mut state, &list, sink);
        state.guard.set_blind(monitor.last_seen().1.is_some());
        end_the_wait_after_a_jump(monitor, &mut state, sink);
        if actor.is_some() {
            let now = monitor.elapsed();
            for effect in state.guard.due(now) {
                if let Some(actor) = actor.as_deref_mut() {
                    carry_out(
                        effect,
                        monitor,
                        &mut state.guard,
                        actor,
                        around,
                        sink,
                        &mut outcome,
                    );
                }
            }
        }
        around.serve(&mut |request| answer(&request, monitor, &mut state, settings, &list, sink));
        let mut wait = SLICE;
        if let Some(due) = state.guard.off_due() {
            wait = wait.min(due.saturating_sub(monitor.elapsed()));
        } else if let Some(ends) = ends {
            wait = wait.min(ends.saturating_sub(monitor.elapsed()));
        }
        let event = monitor.next(wait)?;
        if let Some(event) = event {
            handle(
                &event,
                monitor,
                settings,
                &list,
                &mut actor,
                sink,
                around,
                &mut state,
                &mut outcome,
            );
            if sink.closed() && actor.is_none() {
                return Err(Failure::Output(io::ErrorKind::BrokenPipe.into()));
            }
        } else if ends.is_some_and(|ends| monitor.elapsed() >= ends)
            && state.guard.off_due().is_none()
        {
            return Ok(outcome);
        }
    }
}

/// After waking up, or any jump of the clock, a wait for switching off is over: it stays
/// locked and does not switch off.
fn end_the_wait_after_a_jump<S: Source, C: Clock>(
    monitor: &Monitor<S, C>,
    state: &mut State,
    sink: &mut dyn Sink,
) {
    let woke = monitor.last_wake();
    if woke == state.woke_seen {
        return;
    }
    state.woke_seen = woke;
    if state.guard.cancel_offs() {
        sink.line("the computer woke up or the clock jumped: not switching off. It stays locked");
    }
}

fn seconds_text(at: SystemTime) -> String {
    crate::report::time(at)
}

/// What `on` says when it is asked.
fn answer<S: Source, C: Clock>(
    request: &Request,
    monitor: &Monitor<S, C>,
    state: &mut State,
    settings: &Settings<'_>,
    list: &Known,
    sink: &mut dyn Sink,
) -> Response {
    match request {
        Request::Status => {
            let (seen, blind) = monitor.last_seen();
            let now = monitor.elapsed();
            Response::Status(Box::new(Snapshot {
                phase: state.guard.phase().name().into(),
                pid: std::process::id(),
                rules: settings.summary.clone(),
                cords: state
                    .guard
                    .cords()
                    .into_iter()
                    .map(|(cord, armed)| CordState {
                        id: cord.to_string(),
                        armed,
                    })
                    .collect(),
                paused_until: state
                    .pause
                    .as_ref()
                    .map(|pause| seconds_text(pause.wall_end)),
                seen: seconds_text(seen),
                blind_seconds: blind.map(|since| now.saturating_sub(since).as_secs()),
                off_allowed: settings.safety.off_allowed,
                known_entries: list.len(),
                off_in_seconds: state
                    .guard
                    .off_due()
                    .map(|due| due.saturating_sub(now).as_secs()),
                off_held_back_seconds: settings
                    .rules
                    .is_some_and(Rules::wants_off)
                    .then(|| {
                        let since_wake = monitor.last_wake().map(|woke| now.saturating_sub(woke));
                        let left = |since: Duration| settings.safety.holdoff.saturating_sub(since);
                        left(now)
                            .max(since_wake.map_or(Duration::ZERO, left))
                            .as_secs()
                    })
                    .filter(|seconds| *seconds > 0),
                lock_unconfirmed: state.guard.lock_unconfirmed(),
                notes: notes_of_the_pause(state, &monitor.present_devices()),
            }))
        }
        Request::Pause(seconds) => {
            let length = Duration::from_secs((*seconds).min(MAX_PAUSE.as_secs()));
            let wall_end = monitor.wall() + length;
            state.pause = Some(Pause {
                awake_end: monitor.elapsed() + length,
                wall_end,
            });
            state.guard.pause(true, monitor.elapsed());
            Response::Done(format!("paused until {}", seconds_text(wall_end)))
        }
        Request::EndPause => {
            if state.pause.is_some() {
                finish_the_pause(monitor, state, list, sink);
            }
            Response::Done("the pause is over".into())
        }
        Request::Reload => Response::Done("it reads the list and the settings again".into()),
    }
}

fn end_a_pause_that_is_over<S: Source, C: Clock>(
    monitor: &Monitor<S, C>,
    state: &mut State,
    list: &Known,
    sink: &mut dyn Sink,
) {
    let over = state.pause.as_ref().is_some_and(|pause| {
        monitor.elapsed() >= pause.awake_end || monitor.wall() >= pause.wall_end
    });
    if over {
        finish_the_pause(monitor, state, list, sink);
    }
}

/// The pause is over, by the time or by hand: what came during it and stays is named, and
/// not acted on.
fn finish_the_pause<S: Source, C: Clock>(
    monitor: &Monitor<S, C>,
    state: &mut State,
    list: &Known,
    sink: &mut dyn Sink,
) {
    state.pause = None;
    state.guard.pause(false, monitor.elapsed());
    let new: Vec<String> = monitor
        .present_devices()
        .iter()
        .filter(|device| device.role == Role::Device && !list.knows(device))
        .map(|device| device.identity.to_string())
        .collect();
    state.strangers_after_pause = new;
    state.cords_after_pause = std::mem::take(&mut state.left_in_pause);
    sink.line("the pause is over");
    for note in notes_of_the_pause(state, &monitor.present_devices()) {
        sink.line(&note);
    }
}

/// What the last pause left, as far as it is still so: a stranger that stays, and a cord that
/// is still away. What is over is not said any more.
fn notes_of_the_pause(state: &State, present: &[crate::device::Device]) -> Vec<String> {
    let mut notes = Vec::new();
    let strangers: Vec<&String> = state
        .strangers_after_pause
        .iter()
        .filter(|id| {
            present
                .iter()
                .any(|device| device.identity.to_string() == **id)
        })
        .collect();
    if !strangers.is_empty() {
        notes.push(format!(
            "here after the last pause and not acted on: {}",
            strangers
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for (cord, armed) in state.guard.cords() {
        let id = cord.to_string();
        if !armed && state.cords_after_pause.contains(&id) {
            notes.push(format!(
                "the cord {id} went during the pause and is not guarded until it is back"
            ));
        }
    }
    notes
}

fn name_what_is_there(
    start: &[Reading],
    rules: &Rules,
    list: &Known,
    settings: &Settings<'_>,
    sink: &mut dyn Sink,
) {
    if rules.unknown.is_none() {
        return;
    }
    for reading in start {
        let note = "not acted on: it was here when the watching began";
        let line = match (reading, settings.format) {
            (Reading::Read(device), Format::Text)
                if device.role == Role::Device && !list.knows(device) =>
            {
                format!("present    {}  {note}", device_line(device, Some(false)))
            }
            (Reading::Read(device), Format::Json)
                if device.role == Role::Device && !list.knows(device) =>
            {
                let mut value = device_json(device, Some(false));
                value["event"] = "present".into();
                value["note"] = note.into();
                json_line(&value)
            }
            (Reading::Unread(unreadable), Format::Text)
                if !is_controller_place(&unreadable.slot) =>
            {
                format!("present    {}  {note}", unreadable_line(unreadable))
            }
            (Reading::Unread(unreadable), Format::Json)
                if !is_controller_place(&unreadable.slot) =>
            {
                let mut value = unreadable_json(unreadable);
                value["event"] = "present".into();
                value["note"] = note.into();
                json_line(&value)
            }
            _ => continue,
        };
        sink.line(&line);
    }
}

fn key_of(event: &Event, verdict: Verdict) -> Key {
    match (&event.subject, verdict.reason) {
        (Subject::Device(device), Reason::CordGone) => Key::Cord(device.identity.clone()),
        (Subject::Device(device), _) => Key::Place(device.slot.clone()),
        (Subject::Unread(unreadable), _) => Key::Place(unreadable.slot.clone()),
        (Subject::Text(text), _) => Key::Place(text.clone()),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "one step of the loop, with what it needs"
)]
fn handle<S: Source, C: Clock>(
    event: &Event,
    monitor: &mut Monitor<S, C>,
    settings: &Settings<'_>,
    list: &Known,
    actor: &mut Option<&mut dyn Actor>,
    sink: &mut dyn Sink,
    around: &mut dyn Around,
    state: &mut State,
    outcome: &mut Outcome2,
) {
    resolve_what_is_over(event, state, sink);
    let mut shown = Outcome::Unjudged;
    let mut after_the_line: Vec<String> = Vec::new();
    if let Some(rules) = settings.rules {
        shown = Outcome::Nothing;
        if let Some(verdict) = rules.decide(list, event) {
            outcome.would_act += 1;
            let safety = Safety {
                off_allowed: around.off_allowed().unwrap_or(settings.safety.off_allowed),
                ..settings.safety
            };
            let plan = safety.plan(
                verdict,
                monitor.elapsed(),
                monitor
                    .last_wake()
                    .map(|woke| monitor.elapsed().saturating_sub(woke)),
                state.guard.is_paused(),
            );
            if let (Some(actor), Plan::Do { action, after, .. }) = (actor.as_deref_mut(), &plan) {
                let off_after = (*action == Action::Off).then_some(*after);
                let now = monitor.elapsed();
                for effect in
                    state
                        .guard
                        .trigger(key_of(event, verdict), verdict.reason, off_after, now)
                {
                    carry_out(
                        effect,
                        monitor,
                        &mut state.guard,
                        actor,
                        around,
                        sink,
                        outcome,
                    );
                }
                if off_after.is_some() {
                    after_the_line.push(format!(
                        "switching off in {} s unless it is cancelled",
                        after.as_secs()
                    ));
                }
            }
            shown = Outcome::Does(verdict, plan);
        }
    }
    let known = settings
        .known
        .map(|_| ())
        .and_then(|()| event.device().map(|device| list.knows(device)));
    let line = match settings.format {
        Format::Text => event_line(event, known, &shown),
        Format::Json => json_line(&event_json(event, known, &shown)),
    };
    sink.line(&line);
    for extra in after_the_line {
        sink.line(&extra);
    }
}

/// A cord that is back is armed again and stops its own switch off; a stranger that is gone
/// stops the switch off that waited for it. Nothing else is forgotten.
fn resolve_what_is_over(event: &Event, state: &mut State, sink: &mut dyn Sink) {
    let before = state.guard.off_due();
    match (event.kind, &event.subject) {
        (Kind::Present | Kind::Plugged | Kind::Read, Subject::Device(device)) => {
            state.guard.arm(&device.identity);
        }
        (Kind::Unplugged, Subject::Device(device)) => {
            state.guard.resolve(&Key::Place(device.slot.clone()));
            if state.guard.is_cord(&device.identity) {
                state.guard.cord_left(&device.identity);
                if state.guard.is_paused() {
                    state.left_in_pause.push(device.identity.to_string());
                }
            }
        }
        (Kind::UnreadableGone | Kind::PluggedGone, Subject::Unread(unreadable)) => {
            state.guard.resolve(&Key::Place(unreadable.slot.clone()));
        }
        _ => {}
    }
    if before.is_some() && state.guard.off_due() != before {
        sink.line("cancelled: what called for it is over");
    }
}

fn carry_out<S: Source, C: Clock>(
    effect: Effect,
    monitor: &mut Monitor<S, C>,
    guard: &mut Guard,
    actor: &mut dyn Actor,
    around: &mut dyn Around,
    sink: &mut dyn Sink,
    outcome: &mut Outcome2,
) {
    match effect {
        Effect::Lock => lock(monitor.elapsed(), guard, actor, sink, outcome),
        Effect::CheckThenOff(key) => {
            check_then_off(&key, monitor, guard, actor, around, sink, outcome);
        }
    }
}

/// Locks, and says so afterwards. A lock that does not work is tried again.
fn lock(
    now: Duration,
    guard: &mut Guard,
    actor: &mut dyn Actor,
    sink: &mut dyn Sink,
    outcome: &mut Outcome2,
) {
    outcome.done.push(Action::Lock);
    match actor.act(Action::Lock) {
        Ok(()) => {
            guard.lock_result(true, now);
            sink.line("locked");
        }
        Err(error) => {
            guard.lock_result(false, now);
            sink.line(&format!("locking failed: {error}. It tries again"));
            if guard.tries() == FAST_TRIES {
                sink.line(&format!(
                    "the system does not confirm the lock after {FAST_TRIES} tries, and it does not send it again. A command of your own for lock in the settings counts by its exit code"
                ));
            }
        }
    }
}

/// Just before switching off: the settings again, and a look at every place. A cord that is
/// plugged in anywhere stops it.
fn check_then_off<S: Source, C: Clock>(
    key: &Key,
    monitor: &mut Monitor<S, C>,
    guard: &mut Guard,
    actor: &mut dyn Actor,
    around: &mut dyn Around,
    sink: &mut dyn Sink,
    outcome: &mut Outcome2,
) {
    if around.off_allowed() == Some(false) {
        guard.off_over(key);
        sink.line("not switching off: the settings do not allow it any more. It stays locked");
        return;
    }
    let places = match monitor.recheck() {
        Ok(places) => places,
        Err(error) => {
            guard.later(key, monitor.elapsed() + Duration::from_secs(1));
            sink.line(&format!(
                "cannot look before switching off: {error}. It tries again"
            ));
            return;
        }
    };
    let present = match key {
        Key::Cord(cord) => places.iter().any(|reading| match reading {
            Reading::Read(device) => device.identity == *cord,
            Reading::Unread(unreadable) => {
                unreadable.vendor == Some(cord.vendor) && unreadable.product == Some(cord.product)
            }
        }),
        Key::Place(slot) => !places.iter().any(|reading| reading.slot() == slot),
    };
    if present {
        match key {
            Key::Cord(cord) => guard.arm(cord),
            Key::Place(_) => guard.off_over(key),
        }
        sink.line("cancelled: what called for it is over, looked at again at every place");
        return;
    }
    guard.off_over(key);
    outcome.done.push(Action::Off);
    match actor.act(Action::Off) {
        Ok(()) => sink.line("switched off"),
        Err(error) => {
            sink.line(&format!(
                "switching off failed: {error}. It stays locked, and locks again"
            ));
            lock(monitor.elapsed(), guard, actor, sink, outcome);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::control::{Request, Response, Snapshot};
    use crate::device::tests::device;
    use crate::monitor::fake::{FakeClock, Script, read, unread};
    use crate::monitor::{CONFIRM, DEBOUNCE, Notice};
    use crate::policy::Cord;

    pub(crate) type Log = Rc<RefCell<Vec<String>>>;

    pub(crate) struct Lines(pub(crate) Log, pub(crate) bool);

    impl Sink for Lines {
        fn line(&mut self, text: &str) {
            self.0.borrow_mut().push(format!("line: {text}"));
        }

        fn closed(&self) -> bool {
            self.1
        }
    }

    pub(crate) struct Recorder {
        pub(crate) log: Log,
        pub(crate) fail: Vec<Action>,
    }

    impl Actor for Recorder {
        fn act(&mut self, action: Action) -> Result<(), String> {
            self.log.borrow_mut().push(format!("act: {action}"));
            if self.fail.contains(&action) {
                Err("refused".into())
            } else {
                Ok(())
            }
        }
    }

    /// What is around `on` in a test: questions that come when the time has come, what it
    /// answered, and what the settings say.
    pub(crate) struct Scripted {
        clock: FakeClock,
        pub(crate) requests: Vec<(Duration, Request)>,
        pub(crate) answers: Rc<RefCell<Vec<Response>>>,
        pub(crate) off_allowed: Option<bool>,
        pub(crate) off_allowed_from: Option<(Duration, bool)>,
    }

    impl Scripted {
        pub(crate) fn new(clock: &FakeClock) -> Self {
            Self {
                clock: clock.clone(),
                requests: Vec::new(),
                answers: Rc::default(),
                off_allowed: None,
                off_allowed_from: None,
            }
        }
    }

    impl Around for Scripted {
        fn serve(&mut self, handle: &mut dyn FnMut(Request) -> Response) {
            let now = self.clock.elapsed();
            let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.requests)
                .into_iter()
                .partition(|(at, _)| *at <= now);
            self.requests = later;
            for (_, request) in due {
                let answer = handle(request);
                self.answers.borrow_mut().push(answer);
            }
        }

        fn off_allowed(&mut self) -> Option<bool> {
            match self.off_allowed_from {
                Some((from, value)) if self.clock.elapsed() >= from => Some(value),
                _ => self.off_allowed,
            }
        }
    }

    const SAFE: Safety = Safety {
        off_allowed: true,
        holdoff: Duration::from_secs(300),
        grace: Duration::from_secs(10),
    };

    fn rules(unknown: Option<Action>, cords: &[(&str, Action)]) -> Rules {
        Rules {
            unknown,
            cords: cords
                .iter()
                .map(|(spec, action)| Cord {
                    device: spec.parse().unwrap(),
                    action: *action,
                })
                .collect(),
        }
    }

    fn removed() -> Notice {
        Notice {
            added: false,
            slot: None,
            vendor: None,
            product: None,
        }
    }

    struct Case {
        clock: FakeClock,
        log: Log,
        known: Known,
        rules: Rules,
        start: Vec<Reading>,
        script: Script,
        fail: Vec<Action>,
        around: Scripted,
        acts: bool,
        closed: bool,
        seconds: u64,
        format: Format,
    }

    impl Case {
        fn new(start: Vec<Reading>, rules: Rules) -> Self {
            let clock = FakeClock::new();
            let known = Known::from_devices(&[device("k", "1:2#mine"), device("c", "5:6#cord")]);
            let script = Script::new(&clock, start.clone());
            Self {
                around: Scripted::new(&clock),
                clock,
                log: Rc::default(),
                known,
                rules,
                start,
                script,
                fail: vec![],
                acts: true,
                closed: false,
                seconds: 400,
                format: Format::Text,
            }
        }

        fn run(mut self) -> (Result<Outcome2, Failure>, Vec<String>) {
            let (mut monitor, readings) =
                Monitor::start(self.script, self.clock.clone(), Duration::from_secs(10)).unwrap();
            let settings = Settings {
                format: self.format,
                known: Some(&self.known),
                rules: Some(&self.rules),
                safety: SAFE,
                duration: Some(Duration::from_secs(self.seconds)),
                summary: Vec::new(),
            };
            let mut sink = Lines(Rc::clone(&self.log), self.closed);
            let mut recorder = Recorder {
                log: Rc::clone(&self.log),
                fail: self.fail.clone(),
            };
            let actor: Option<&mut dyn Actor> = if self.acts { Some(&mut recorder) } else { None };
            let result = watch(
                &mut monitor,
                &readings,
                &settings,
                actor,
                &mut sink,
                &mut self.around,
            );
            let lines = self.log.borrow().clone();
            let _ = &self.start;
            (result, lines)
        }
    }

    fn stranger_at(case: &mut Case, seconds: u64) {
        let mut next = case.start.clone();
        next.push(read("s", "9:9#evil"));
        case.script
            .timeline
            .push((Duration::from_secs(seconds), Ok(next)));
        case.script.notices.push_back((
            Duration::from_secs(seconds),
            Notice {
                added: true,
                slot: Some("s".into()),
                vendor: Some(9),
                product: Some(9),
            },
        ));
    }

    fn acts(lines: &[String]) -> Vec<&str> {
        lines
            .iter()
            .filter(|line| line.starts_with("act:"))
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn an_unknown_device_is_locked_at_once_and_before_the_line_is_written() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        stranger_at(&mut case, 20);
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock]);
        let act = lines.iter().position(|line| line == "act: lock").unwrap();
        let shown = lines
            .iter()
            .position(|line| line.contains("plugged") && line.contains("would lock"))
            .unwrap();
        assert!(act < shown, "{lines:?}");
    }

    #[test]
    fn a_device_that_is_known_and_a_test_do_nothing() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        case.script.timeline.push((
            Duration::from_secs(20),
            Ok(vec![read("k", "1:2#mine"), read("n", "1:2#mine")]),
        ));
        case.script.notices.push_back((
            Duration::from_secs(20),
            Notice {
                added: true,
                slot: Some("n".into()),
                vendor: None,
                product: None,
            },
        ));
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, []);
        assert_eq!(acts(&lines), Vec::<&str>::new());
        let mut test = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        stranger_at(&mut test, 20);
        test.acts = false;
        let (result, lines) = test.run();
        let result = result.unwrap();
        assert_eq!((result.would_act, result.done), (1, vec![]));
        assert_eq!(acts(&lines), Vec::<&str>::new());
        assert!(
            lines
                .iter()
                .any(|line| line.contains("would lock (unknown device)"))
        );
    }

    #[test]
    fn what_is_there_at_the_start_is_named_and_never_acted_on() {
        let case = Case::new(
            vec![read("k", "1:2#mine"), read("s", "9:9#evil"), unread("u")],
            rules(Some(Action::Off), &[]),
        );
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, []);
        assert_eq!(acts(&lines), Vec::<&str>::new());
        let named: Vec<&String> = lines
            .iter()
            .filter(|line| line.contains("not acted on"))
            .collect();
        assert_eq!(named.len(), 2, "{lines:?}");
        assert!(named[0].contains("9:9") || named[0].contains("0009:0009"));
        assert!(lines.iter().all(|line| !line.contains("mine")));
    }

    #[test]
    fn what_is_there_at_the_start_is_named_as_json_too() {
        let mut case = Case::new(vec![read("s", "9:9#evil")], rules(Some(Action::Lock), &[]));
        case.format = Format::Json;
        let (_, lines) = case.run();
        let value: serde_json::Value =
            serde_json::from_str(lines[0].strip_prefix("line: ").unwrap()).unwrap();
        assert_eq!(value["event"], "present");
        assert!(value["note"].as_str().unwrap().contains("not acted on"));
    }

    #[test]
    fn a_cord_that_goes_switches_off_after_the_grace_time_when_it_is_late_enough() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        case.script
            .timeline
            .push((Duration::from_secs(350), Ok(vec![])));
        case.script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock, Action::Off]);
        let say = lines
            .iter()
            .position(|line| line.contains("switching off in 10 s"))
            .unwrap();
        let act = lines.iter().position(|line| line == "act: off").unwrap();
        assert!(say < act, "{lines:?}");
    }

    #[test]
    fn a_cord_that_goes_too_early_locks_instead() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        case.script
            .timeline
            .push((Duration::from_secs(100), Ok(vec![])));
        case.script
            .notices
            .push_back((Duration::from_secs(100), removed()));
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock]);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("instead of switching off")),
            "{lines:?}"
        );
    }

    #[test]
    fn waking_up_holds_switching_off_back_and_the_start_alone_does_not() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        case.script
            .timeline
            .push((Duration::from_secs(600), Ok(vec![])));
        case.script
            .sleeps
            .push_back((Duration::from_secs(590), Duration::from_secs(100)));
        case.script
            .notices
            .push_back((Duration::from_secs(600), removed()));
        case.seconds = 700;
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock]);
        assert!(
            lines.iter().any(|line| line.contains("after waking up")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_cord_that_comes_back_during_the_grace_time_stops_the_switch_off() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        case.script
            .timeline
            .push((Duration::from_secs(350), Ok(vec![])));
        case.script
            .timeline
            .push((Duration::from_secs(356), Ok(vec![read("c", "5:6#cord")])));
        case.script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        case.script.notices.push_back((
            Duration::from_secs(356),
            Notice {
                added: true,
                slot: Some("c".into()),
                vendor: None,
                product: None,
            },
        ));
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock]);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("cancelled: what called for it is over")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_pause_stops_the_action_before_it_and_during_the_grace_time() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        stranger_at(&mut case, 20);
        case.around
            .requests
            .push((Duration::from_secs(1), Request::Pause(3600)));
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, []);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("would do nothing: paused")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_pause_that_begins_during_the_grace_time_stops_the_switch_off_and_not_the_lock_before_it() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        case.script
            .timeline
            .push((Duration::from_secs(350), Ok(vec![])));
        case.script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        case.around
            .requests
            .push((Duration::from_secs(355), Request::Pause(3600)));
        let (result, _) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock]);
    }

    #[test]
    fn the_settings_that_say_no_before_the_switch_off_leave_it_locked() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        case.script
            .timeline
            .push((Duration::from_secs(350), Ok(vec![])));
        case.script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        case.around.off_allowed_from = Some((Duration::from_secs(355), false));
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock]);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("do not allow it any more")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_cord_that_is_in_another_place_just_before_the_switch_off_stops_it() {
        let clock = FakeClock::new();
        let mut script = Script::new(&clock, vec![read("c", "5:6#cord")]);
        script
            .timeline
            .push((Duration::ZERO, Ok(vec![read("c", "5:6#cord")])));
        script.timeline.push((Duration::from_secs(350), Ok(vec![])));
        script
            .timeline
            .push((Duration::from_secs(355), Ok(vec![read("d", "5:6#cord")])));
        script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        let known = Known::from_devices(&[device("c", "5:6#cord")]);
        let rules = rules(None, &[("5:6#cord", Action::Off)]);
        let (mut monitor, readings) =
            Monitor::start(script, clock.clone(), Duration::from_secs(3600)).unwrap();
        let settings = Settings {
            format: Format::Text,
            known: Some(&known),
            rules: Some(&rules),
            safety: SAFE,
            duration: Some(Duration::from_secs(400)),
            summary: Vec::new(),
        };
        let log: Log = Rc::default();
        let mut sink = Lines(Rc::clone(&log), false);
        let mut recorder = Recorder {
            log: Rc::clone(&log),
            fail: vec![],
        };
        let outcome = watch(
            &mut monitor,
            &readings,
            &settings,
            Some(&mut recorder),
            &mut sink,
            &mut Alone,
        )
        .unwrap();
        assert_eq!(outcome.done, [Action::Lock]);
        assert!(
            log.borrow()
                .iter()
                .any(|line| line.contains("looked at again at every place")),
            "{:?}",
            log.borrow()
        );
    }

    #[test]
    fn a_stranger_that_comes_and_goes_does_not_make_it_forget_the_cord() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord"), read("k", "1:2#mine")],
            rules(Some(Action::Off), &[("5:6#cord", Action::Off)]),
        );
        let mut with = case.start.clone();
        with.retain(|reading| reading.slot() != "c");
        let mut with_stranger = with.clone();
        with_stranger.push(read("s", "9:9#evil"));
        case.script
            .timeline
            .push((Duration::from_secs(350), Ok(with.clone())));
        case.script
            .timeline
            .push((Duration::from_secs(353), Ok(with_stranger)));
        case.script
            .timeline
            .push((Duration::from_secs(357), Ok(with)));
        case.script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        case.script.notices.push_back((
            Duration::from_secs(353),
            Notice {
                added: true,
                slot: Some("s".into()),
                vendor: None,
                product: None,
            },
        ));
        case.script
            .notices
            .push_back((Duration::from_secs(357), removed()));
        let (result, lines) = case.run();
        let done = result.unwrap().done;
        assert!(done.contains(&Action::Off), "{done:?} {lines:?}");
        assert!(
            done.iter()
                .filter(|action| **action == Action::Lock)
                .count()
                >= 2,
            "each trigger locks: {done:?}"
        );
    }

    #[test]
    fn a_device_seen_for_a_moment_does_nothing_even_when_it_looks_like_the_known_one() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Off), &[]));
        case.script.notices.push_back((
            Duration::from_secs(20),
            Notice {
                added: true,
                slot: Some("m".into()),
                vendor: Some(1),
                product: Some(2),
            },
        ));
        case.script.notices.push_back((
            Duration::from_secs(300),
            Notice {
                added: true,
                slot: Some("usb9".into()),
                vendor: Some(0x1d6b),
                product: Some(2),
            },
        ));
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, []);
        assert!(
            lines.iter().any(|line| line.contains("plugged gone")),
            "{lines:?}"
        );
    }

    #[test]
    fn status_says_what_is_true_at_this_moment() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord"), read("k", "1:2#mine")],
            rules(Some(Action::Lock), &[("5:6#cord", Action::Lock)]),
        );
        let mut gone = case.start.clone();
        gone.retain(|reading| reading.slot() != "c");
        case.script
            .timeline
            .push((Duration::from_secs(350), Ok(gone)));
        case.script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        for second in [10, 360] {
            case.around
                .requests
                .push((Duration::from_secs(second), Request::Status));
        }
        case.around
            .requests
            .push((Duration::from_secs(370), Request::Pause(600)));
        case.around
            .requests
            .push((Duration::from_secs(371), Request::Status));
        case.around
            .requests
            .push((Duration::from_secs(372), Request::EndPause));
        case.around
            .requests
            .push((Duration::from_secs(373), Request::Status));
        let answers = Rc::clone(&case.around.answers);
        let (result, _) = case.run();
        result.unwrap();
        let snapshots: Vec<Box<Snapshot>> = answers
            .borrow()
            .iter()
            .filter_map(|answer| {
                if let Response::Status(snapshot) = answer {
                    Some(snapshot.clone())
                } else {
                    None
                }
            })
            .collect();
        let phases: Vec<&str> = snapshots
            .iter()
            .map(|snapshot| snapshot.phase.as_str())
            .collect();
        assert_eq!(
            phases,
            ["guarding", "not guarding", "not guarding", "not guarding"]
        );
        assert!(snapshots[0].cords[0].armed);
        assert!(
            !snapshots[1].cords[0].armed,
            "the cord is away, and status says so"
        );
        assert!(snapshots[2].paused_until.is_some());
        assert_eq!(snapshots[3].paused_until, None);
        assert!(
            snapshots
                .iter()
                .all(|snapshot| snapshot.pid == std::process::id())
        );
    }

    #[test]
    fn a_pause_ends_and_names_what_came_during_it_and_acts_on_nothing_of_it() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        case.around
            .requests
            .push((Duration::from_secs(1), Request::Pause(60)));
        stranger_at(&mut case, 30);
        case.seconds = 100;
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [], "{lines:?}");
        assert!(lines.iter().any(|line| line.contains("the pause is over")));
        assert!(
            lines.iter().any(|line| line
                .contains("here after the last pause and not acted on: 9999")
                || line.contains("here after the last pause and not acted on: 0009")),
            "{lines:?}"
        );
    }

    #[test]
    fn status_counts_the_time_that_switching_off_is_held_back_again_after_waking_up() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        case.script
            .sleeps
            .push_back((Duration::from_secs(400), Duration::from_secs(3600)));
        status_at(&mut case, 390);
        status_at(&mut case, 410);
        case.seconds = 420;
        let answers = Rc::clone(&case.around.answers);
        let (result, _) = case.run();
        result.unwrap();
        let both = snapshots(&answers);
        assert_eq!(both[0].off_held_back_seconds, None, "300 s are over");
        let left = both[1].off_held_back_seconds.unwrap();
        assert!((280..=300).contains(&left), "{left}");
    }

    #[test]
    fn what_the_pause_left_is_not_said_any_more_when_it_is_over() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord"), read("k", "1:2#mine")],
            rules(Some(Action::Lock), &[("5:6#cord", Action::Lock)]),
        );
        case.around
            .requests
            .push((Duration::from_secs(10), Request::Pause(60)));
        let both = vec![read("k", "1:2#mine"), read("s", "9:9#evil")];
        case.script
            .timeline
            .push((Duration::from_secs(20), Ok(both)));
        case.script
            .notices
            .push_back((Duration::from_secs(20), removed()));
        let back = vec![read("c", "5:6#cord"), read("k", "1:2#mine")];
        case.script
            .timeline
            .push((Duration::from_secs(100), Ok(back)));
        case.script
            .notices
            .push_back((Duration::from_secs(100), removed()));
        status_at(&mut case, 80);
        status_at(&mut case, 120);
        let answers = Rc::clone(&case.around.answers);
        case.seconds = 130;
        let (result, _) = case.run();
        result.unwrap();
        let both = snapshots(&answers);
        assert_eq!(both[0].notes.len(), 2, "{:?}", both[0].notes);
        assert_eq!(both[1].notes, Vec::<String>::new(), "it is over");
    }

    #[test]
    fn a_pause_ended_by_hand_names_what_came_during_it_too() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        case.around
            .requests
            .push((Duration::from_secs(1), Request::Pause(3600)));
        case.around
            .requests
            .push((Duration::from_secs(60), Request::EndPause));
        stranger_at(&mut case, 30);
        case.seconds = 100;
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [], "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|line| line.contains("here after the last pause and not acted on")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_pause_ends_when_the_clock_says_so_even_when_the_time_awake_does_not() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        case.around
            .requests
            .push((Duration::from_secs(1), Request::Pause(3600)));
        case.script
            .sleeps
            .push_back((Duration::from_secs(10), Duration::from_secs(7200)));
        stranger_at(&mut case, 40);
        case.seconds = 100;
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock], "{lines:?}");
    }

    #[test]
    fn a_pause_ends_by_the_time_awake_when_the_clock_is_set_back() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        case.around
            .requests
            .push((Duration::from_secs(1), Request::Pause(3600)));
        case.script
            .set_backs
            .push_back((Duration::from_secs(10), Duration::from_secs(7200)));
        stranger_at(&mut case, 3700);
        case.seconds = 3800;
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock], "{lines:?}");
    }

    fn status_at(case: &mut Case, second: u64) {
        case.around
            .requests
            .push((Duration::from_secs(second), Request::Status));
    }

    fn snapshots(answers: &Rc<RefCell<Vec<Response>>>) -> Vec<Snapshot> {
        answers
            .borrow()
            .iter()
            .filter_map(|answer| match answer {
                Response::Status(snapshot) => Some((**snapshot).clone()),
                _ => None,
            })
            .collect()
    }

    fn cord_goes_at(case: &mut Case, second: u64) {
        case.script
            .timeline
            .push((Duration::from_secs(second), Ok(vec![])));
        case.script
            .notices
            .push_back((Duration::from_secs(second), removed()));
    }

    #[test]
    fn the_end_of_the_time_given_does_not_cut_off_a_switch_off_that_waits() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        cord_goes_at(&mut case, 350);
        case.seconds = 355;
        let (result, _) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock, Action::Off]);
    }

    #[test]
    fn a_look_that_fails_just_before_switching_off_is_tried_again_until_it_works() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        cord_goes_at(&mut case, 350);
        case.script
            .timeline
            .push((Duration::from_secs(359), Err("busy".into())));
        case.script
            .timeline
            .push((Duration::from_secs(365), Ok(vec![])));
        let (result, lines) = case.run();
        assert_eq!(
            result.unwrap().done,
            [Action::Lock, Action::Off],
            "{lines:?}"
        );
        assert!(lines.iter().any(|line| line.contains("It tries again")));
    }

    #[test]
    fn status_gives_the_time_of_the_last_look_that_worked_and_says_when_no_look_works() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        let first = case.clock.wall();
        case.script
            .timeline
            .push((Duration::from_secs(25), Err("gone".into())));
        status_at(&mut case, 15);
        status_at(&mut case, 60);
        let answers = Rc::clone(&case.around.answers);
        case.seconds = 100;
        let (result, _) = case.run();
        result.unwrap();
        let both = snapshots(&answers);
        assert_eq!(both[0].phase, "guarding");
        assert_eq!(both[0].blind_seconds, None);
        assert_eq!(both[1].seen, seconds_text(first + Duration::from_secs(20)));
        assert!(both[1].blind_seconds.unwrap() >= 30, "{:?}", both[1]);
        assert_eq!(both[1].phase, "not guarding");
    }

    #[test]
    fn a_cord_that_goes_during_a_pause_is_not_armed_and_the_end_of_the_pause_says_so() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord"), read("k", "1:2#mine")],
            rules(Some(Action::Lock), &[("5:6#cord", Action::Lock)]),
        );
        let mut gone = case.start.clone();
        gone.retain(|reading| reading.slot() != "c");
        case.script
            .timeline
            .push((Duration::from_secs(30), Ok(gone)));
        case.script
            .notices
            .push_back((Duration::from_secs(30), removed()));
        case.around
            .requests
            .push((Duration::from_secs(10), Request::Pause(40)));
        status_at(&mut case, 35);
        status_at(&mut case, 60);
        let answers = Rc::clone(&case.around.answers);
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [], "{lines:?}");
        let both = snapshots(&answers);
        assert_eq!(both[0].phase, "not guarding", "during the pause");
        assert_eq!(both[1].phase, "not guarding", "after it");
        assert!(!both[1].cords[0].armed);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("went during the pause")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_lock_that_is_not_confirmed_is_tried_three_times_then_once_a_minute_and_said() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        case.fail = vec![Action::Lock];
        stranger_at(&mut case, 20);
        status_at(&mut case, 22);
        status_at(&mut case, 30);
        case.seconds = 150;
        let answers = Rc::clone(&case.around.answers);
        let (result, lines) = case.run();
        assert_eq!(
            result.unwrap().done.len(),
            3,
            "three times and then never again: {lines:?}"
        );
        let both = snapshots(&answers);
        assert!(!both[0].lock_unconfirmed);
        assert!(both[1].lock_unconfirmed);
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("does not confirm the lock"))
                .count(),
            1,
            "{lines:?}"
        );
    }

    #[test]
    fn when_the_cord_is_back_a_lock_that_did_not_work_is_not_sent_again() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Lock)]),
        );
        case.fail = vec![Action::Lock];
        cord_goes_at(&mut case, 350);
        case.script
            .timeline
            .push((Duration::from_secs(351), Ok(vec![read("c", "5:6#cord")])));
        case.script.notices.push_back((
            Duration::from_secs(351),
            Notice {
                added: true,
                slot: Some("c".into()),
                vendor: None,
                product: None,
            },
        ));
        case.seconds = 500;
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock], "{lines:?}");
    }

    #[test]
    fn a_lock_that_did_not_work_is_tried_at_once_when_the_pause_is_over() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        case.fail = vec![Action::Lock];
        stranger_at(&mut case, 20);
        case.around
            .requests
            .push((Duration::from_secs(22), Request::Pause(3)));
        case.seconds = 40;
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done.len(), 3, "{lines:?}");
    }

    #[test]
    fn waking_up_or_a_jump_of_the_clock_ends_the_wait_for_switching_off_and_it_stays_locked() {
        for jump in ["sleep", "clock set back", "both clocks go on"] {
            let mut case = Case::new(
                vec![read("c", "5:6#cord")],
                rules(None, &[("5:6#cord", Action::Off)]),
            );
            cord_goes_at(&mut case, 350);
            let (at, length) = (Duration::from_secs(353), Duration::from_secs(3600));
            match jump {
                "sleep" => case.script.sleeps.push_back((at, length)),
                "clock set back" => case.script.set_backs.push_back((at, length)),
                _ => case.script.slumbers.push_back((at, length)),
            }
            let (result, lines) = case.run();
            assert_eq!(result.unwrap().done, [Action::Lock], "{jump} {lines:?}");
            assert!(
                lines.iter().any(|line| line.contains("stays locked")),
                "{lines:?}"
            );
        }
    }

    #[test]
    fn status_says_for_how_long_switching_off_is_held_back() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        status_at(&mut case, 10);
        status_at(&mut case, 400);
        case.seconds = 410;
        let answers = Rc::clone(&case.around.answers);
        let (result, _) = case.run();
        result.unwrap();
        let both = snapshots(&answers);
        assert_eq!(both[0].off_held_back_seconds, Some(290));
        assert_eq!(both[1].off_held_back_seconds, None);
    }

    #[test]
    fn a_stranger_in_the_place_of_the_cord_that_goes_again_does_not_stop_the_switch_off() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(Some(Action::Lock), &[("5:6#cord", Action::Off)]),
        );
        case.known = Known::from_devices(&[device("c", "5:6#cord"), device("k", "1:2#mine")]);
        case.script
            .timeline
            .push((Duration::from_secs(350), Ok(vec![])));
        case.script
            .timeline
            .push((Duration::from_secs(352), Ok(vec![read("c", "9:9#evil")])));
        case.script
            .timeline
            .push((Duration::from_secs(354), Ok(vec![])));
        case.script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        case.script.notices.push_back((
            Duration::from_secs(352),
            Notice {
                added: true,
                slot: Some("c".into()),
                vendor: None,
                product: None,
            },
        ));
        case.script
            .notices
            .push_back((Duration::from_secs(354), removed()));
        let (result, lines) = case.run();
        let done = result.unwrap().done;
        assert!(done.contains(&Action::Off), "{done:?} {lines:?}");
        assert!(done.contains(&Action::Lock), "{done:?}");
    }

    #[test]
    fn when_switching_off_fails_it_says_so_and_locks() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        case.script
            .timeline
            .push((Duration::from_secs(350), Ok(vec![])));
        case.script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        case.fail = vec![Action::Off];
        let (result, lines) = case.run();
        assert_eq!(
            result.unwrap().done,
            [Action::Lock, Action::Off, Action::Lock]
        );
        assert!(lines.iter().any(|line| {
            line.contains("switching off failed: refused. It stays locked, and locks again")
        }));
        assert_eq!(acts(&lines), ["act: lock", "act: off", "act: lock"]);
    }

    #[test]
    fn a_lock_that_does_not_work_is_said_and_tried_again_until_it_does() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        stranger_at(&mut case, 20);
        case.fail = vec![Action::Lock];
        case.seconds = 40;
        let (result, lines) = case.run();
        let done = result.unwrap().done;
        assert!(
            done.len() == 3 && done.iter().all(|action| *action == Action::Lock),
            "{done:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("locking failed: refused. It tries again"))
        );
        assert!(!lines.iter().any(|line| line == "line: locked"));
    }

    struct Second(u32);
    impl Actor for Second {
        fn act(&mut self, _: Action) -> Result<(), String> {
            self.0 += 1;
            if self.0 == 2 {
                Ok(())
            } else {
                Err("busy".into())
            }
        }
    }

    #[test]
    fn a_lock_that_works_the_second_time_ends_the_trying() {
        let clock = FakeClock::new();
        let mut script = Script::new(&clock, vec![read("k", "1:2#mine")]);
        script
            .timeline
            .push((Duration::ZERO, Ok(vec![read("k", "1:2#mine")])));
        script.timeline.push((
            Duration::from_secs(20),
            Ok(vec![read("k", "1:2#mine"), read("s", "9:9#evil")]),
        ));
        script.notices.push_back((
            Duration::from_secs(20),
            Notice {
                added: true,
                slot: Some("s".into()),
                vendor: None,
                product: None,
            },
        ));
        let known = Known::from_devices(&[device("k", "1:2#mine")]);
        let rules = rules(Some(Action::Lock), &[]);
        let (mut monitor, readings) =
            Monitor::start(script, clock, Duration::from_secs(10)).unwrap();
        let settings = Settings {
            format: Format::Text,
            known: Some(&known),
            rules: Some(&rules),
            safety: SAFE,
            duration: Some(Duration::from_secs(60)),
            summary: Vec::new(),
        };
        let log: Log = Rc::default();
        let mut sink = Lines(Rc::clone(&log), false);
        let mut actor = Second(0);
        let outcome = watch(
            &mut monitor,
            &readings,
            &settings,
            Some(&mut actor),
            &mut sink,
            &mut Alone,
        )
        .unwrap();
        assert_eq!(outcome.done.len(), 2);
        assert!(log.borrow().iter().any(|line| line == "line: locked"));
    }

    #[test]
    fn a_failed_look_does_not_end_the_watching_and_nothing_is_done_about_it() {
        let mut case = Case::new(
            vec![read("c", "5:6#cord")],
            rules(Some(Action::Off), &[("5:6#cord", Action::Off)]),
        );
        case.script
            .timeline
            .push((Duration::ZERO, Ok(vec![read("c", "5:6#cord")])));
        case.script
            .timeline
            .push((Duration::from_secs(20), Err("sysfs away".into())));
        case.script
            .timeline
            .push((Duration::from_secs(50), Ok(vec![read("c", "5:6#cord")])));
        case.seconds = 100;
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, []);
        assert!(lines.iter().any(|line| line.contains("blind")));
        assert!(lines.iter().any(|line| line.contains("sighted")));
    }

    #[test]
    fn a_reader_that_has_gone_ends_a_test_and_not_the_watch_that_acts() {
        let mut test = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        stranger_at(&mut test, 20);
        test.acts = false;
        test.closed = true;
        let (result, _) = test.run();
        assert!(
            matches!(result, Err(Failure::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe)
        );
        let mut on = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        stranger_at(&mut on, 20);
        on.closed = true;
        let (result, _) = on.run();
        assert_eq!(result.unwrap().done, [Action::Lock]);
    }

    #[test]
    fn a_list_is_flushed_when_it_is_done() {
        struct Counting(usize);
        impl io::Write for Counting {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0 += 1;
                Ok(())
            }
        }
        let mut out = Counting(0);
        list(&[read("a", "1:2")], None, Format::Text, &mut out).unwrap();
        assert_eq!(out.0, 1);
    }

    #[test]
    fn lists_devices_marked_and_in_json() {
        let readings = [read("a", "1:2"), read("b", "3:4"), unread("u")];
        let known = Known::from_devices(&[device("a", "1:2")]);
        let mut out = Vec::new();
        list(&readings, Some(&known), Format::Text, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("  known"), "{text}");
        assert!(lines[1].contains("  unknown"), "{text}");
        assert!(lines[2].contains("not readable"), "{text}");
        let mut out = Vec::new();
        list(&readings, None, Format::Json, &mut out).unwrap();
        let rows: Vec<serde_json::Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows[0]["id"], "0001:0002");
        assert_eq!(rows[0]["known"], serde_json::Value::Null);
        assert_eq!(rows[2]["readable"], false);
    }

    #[test]
    fn a_watch_without_rules_shows_changes_and_judges_nothing() {
        let clock = FakeClock::new();
        let mut script = Script::new(&clock, vec![]).then(Ok(vec![read("a", "1:2")]));
        script.notices.push_back((
            Duration::from_secs(2),
            Notice {
                added: true,
                slot: None,
                vendor: None,
                product: None,
            },
        ));
        let (mut monitor, start) = Monitor::start(script, clock, Duration::from_secs(10)).unwrap();
        let settings = Settings {
            format: Format::Text,
            known: None,
            rules: None,
            safety: SAFE,
            duration: Some(Duration::from_secs(5)),
            summary: Vec::new(),
        };
        let log: Log = Rc::default();
        let mut sink = Lines(Rc::clone(&log), false);
        let outcome = watch(&mut monitor, &start, &settings, None, &mut sink, &mut Alone).unwrap();
        assert_eq!(outcome.would_act, 0);
        let lines = log.borrow();
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].contains("plugged") && !lines[0].contains("would"),
            "{lines:?}"
        );
    }

    #[test]
    fn something_that_cannot_be_read_is_unknown_and_acted_on() {
        let mut case = Case::new(vec![], rules(Some(Action::Lock), &[]));
        case.script
            .timeline
            .push((Duration::from_secs(20), Ok(vec![unread("u")])));
        case.script.notices.push_back((
            Duration::from_secs(20),
            Notice {
                added: true,
                slot: Some("u".into()),
                vendor: None,
                product: None,
            },
        ));
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock]);
        assert!(
            lines.iter().any(|line| line.contains("cannot be read")),
            "{lines:?}"
        );
        let _ = (CONFIRM, DEBOUNCE);
    }
}
