//! The commands, with their input and output given: no files and no system here.
//!
//! What a change calls for is decided and done before a line about it is written. A
//! reader that does not read, or that goes away, never holds the watching up.

use std::io;
use std::time::{Duration, SystemTime};

use crate::device::Role;
use crate::error::Error;
use crate::known::Known;
use crate::monitor::{Clock, Event, Kind, Monitor, Reading, Source, Subject};
use crate::policy::{Action, Plan, Reason, Rules, Safety, Verdict};
use crate::report::{
    Format, Outcome, device_json, device_line, event_json, event_line, json_line, unreadable_json,
    unreadable_line,
};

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

/// What is around the watching: the pause, and a sign of life for `status`.
pub trait Around {
    fn paused(&mut self) -> bool {
        false
    }
    fn alive(&mut self, _seen: SystemTime, _blind: bool) {}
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

struct Pending {
    due: Duration,
    reason: Reason,
    cord: Option<crate::device::Identity>,
    slot: Option<String>,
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
    let empty = Known::default();
    let list = settings.known.unwrap_or(&empty);
    let mut outcome = Outcome2 {
        would_act: 0,
        done: Vec::new(),
    };
    let mut pending: Option<Pending> = None;
    if let Some(rules) = settings.rules {
        name_what_is_there(start, rules, list, settings, sink);
    }
    loop {
        if let Some(due) = pending.as_ref().map(|pending| pending.due)
            && monitor.elapsed() >= due
        {
            let waiting = pending.take();
            if around.paused() {
                sink.line("cancelled: paused");
            } else if let (Some(actor), Some(waiting)) = (actor.as_deref_mut(), waiting) {
                perform(actor, Action::Off, waiting.reason, sink, &mut outcome);
            }
        }
        let mut wait = ends
            .map_or(SLICE, |ends| ends.saturating_sub(monitor.elapsed()))
            .min(SLICE);
        if let Some(pending) = &pending {
            wait = wait.min(pending.due.saturating_sub(monitor.elapsed()));
        }
        let event = monitor.next(wait)?;
        let (seen, blind) = monitor.last_seen();
        around.alive(seen, blind.is_some());
        if let Some(event) = event {
            handle(
                &event,
                monitor,
                settings,
                list,
                &mut actor,
                sink,
                around,
                &mut pending,
                &mut outcome,
            );
            if sink.closed() && actor.is_none() {
                return Err(Failure::Output(io::ErrorKind::BrokenPipe.into()));
            }
        } else if ends.is_some_and(|ends| monitor.elapsed() >= ends) && pending.is_none() {
            return Ok(outcome);
        }
    }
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
            (Reading::Unread(unreadable), Format::Text) => {
                format!("present    {}  {note}", unreadable_line(unreadable))
            }
            (Reading::Unread(unreadable), Format::Json) => {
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

#[expect(
    clippy::too_many_arguments,
    reason = "one step of the loop, with what it needs"
)]
fn handle<S: Source, C: Clock>(
    event: &Event,
    monitor: &Monitor<S, C>,
    settings: &Settings<'_>,
    list: &Known,
    actor: &mut Option<&mut dyn Actor>,
    sink: &mut dyn Sink,
    around: &mut dyn Around,
    pending: &mut Option<Pending>,
    outcome: &mut Outcome2,
) {
    cancel_if_resolved(event, pending, sink);
    let mut shown = Outcome::Unjudged;
    let mut line_after: Option<String> = None;
    if let Some(rules) = settings.rules {
        shown = Outcome::Nothing;
        if let Some(verdict) = rules.decide(list, event) {
            outcome.would_act += 1;
            let plan = settings.safety.plan(
                verdict,
                monitor.elapsed(),
                monitor
                    .last_wake()
                    .map(|woke| monitor.elapsed().saturating_sub(woke)),
                around.paused(),
            );
            if let (Some(actor), Plan::Do { action, after, .. }) = (actor.as_deref_mut(), &plan) {
                if after.is_zero() {
                    perform(actor, *action, verdict.reason, sink, outcome);
                } else {
                    *pending = Some(pending_for(event, verdict, monitor.elapsed() + *after));
                    line_after = Some(format!(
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
        .and_then(|known| event.device().map(|device| known.knows(device)));
    let line = match settings.format {
        Format::Text => event_line(event, known, &shown),
        Format::Json => json_line(&event_json(event, known, &shown)),
    };
    sink.line(&line);
    if let Some(extra) = line_after {
        sink.line(&extra);
    }
}

fn pending_for(event: &Event, verdict: Verdict, due: Duration) -> Pending {
    let device = event.device();
    Pending {
        due,
        reason: verdict.reason,
        cord: device
            .filter(|_| verdict.reason == Reason::CordGone)
            .map(|device| device.identity.clone()),
        slot: match &event.subject {
            Subject::Device(device) => Some(device.slot.clone()),
            Subject::Unread(unreadable) => Some(unreadable.slot.clone()),
            Subject::Text(_) => None,
        },
    }
}

/// A cord that is back, or a stranger that is gone again, stops a switch off that waits.
fn cancel_if_resolved(event: &Event, pending: &mut Option<Pending>, sink: &mut dyn Sink) {
    let Some(waiting) = pending.as_ref() else {
        return;
    };
    let resolved = match (event.kind, &event.subject) {
        (Kind::Plugged | Kind::Read, Subject::Device(device)) => waiting
            .cord
            .as_ref()
            .is_some_and(|cord| *cord == device.identity),
        (Kind::Unplugged, Subject::Device(device)) => {
            waiting.cord.is_none() && waiting.slot.as_deref() == Some(device.slot.as_str())
        }
        (Kind::UnreadableGone, Subject::Unread(unreadable)) => {
            waiting.cord.is_none() && waiting.slot.as_deref() == Some(unreadable.slot.as_str())
        }
        _ => false,
    };
    if resolved {
        *pending = None;
        sink.line("cancelled: what called for it is over");
    }
}

/// Does the action. When switching off fails it says so and locks.
fn perform(
    actor: &mut dyn Actor,
    action: Action,
    reason: Reason,
    sink: &mut dyn Sink,
    outcome: &mut Outcome2,
) {
    sink.line(&format!("doing: {action} ({reason})"));
    outcome.done.push(action);
    match (action, actor.act(action)) {
        (_, Ok(())) => {}
        (Action::Lock, Err(error)) => sink.line(&format!("locking failed: {error}")),
        (Action::Off, Err(error)) => {
            sink.line(&format!("switching off failed: {error}. Locking instead"));
            outcome.done.push(Action::Lock);
            if let Err(error) = actor.act(Action::Lock) {
                sink.line(&format!("locking failed: {error}"));
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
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

    /// Not paused for the first `n` questions, then paused.
    struct PausedAfter(std::cell::Cell<u32>);

    impl Around for PausedAfter {
        fn paused(&mut self) -> bool {
            let left = self.0.get();
            self.0.set(left.saturating_sub(1));
            left == 0
        }
    }

    struct Paused(bool);

    impl Around for Paused {
        fn paused(&mut self) -> bool {
            self.0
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
        paused: bool,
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
                clock,
                log: Rc::default(),
                known,
                rules,
                start,
                script,
                fail: vec![],
                paused: false,
                acts: true,
                closed: false,
                seconds: 400,
                format: Format::Text,
            }
        }

        fn run(self) -> (Result<Outcome2, Failure>, Vec<String>) {
            let (mut monitor, readings) =
                Monitor::start(self.script, self.clock.clone(), Duration::from_secs(10)).unwrap();
            let settings = Settings {
                format: self.format,
                known: Some(&self.known),
                rules: Some(&self.rules),
                safety: SAFE,
                duration: Some(Duration::from_secs(self.seconds)),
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
                &mut Paused(self.paused),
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
        assert_eq!(result.unwrap().done, [Action::Off]);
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
        assert_eq!(result.unwrap().done, []);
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
        case.paused = true;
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
    fn a_pause_that_begins_during_the_grace_time_stops_the_switch_off() {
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
        let (mut monitor, readings) =
            Monitor::start(case.script, case.clock.clone(), Duration::from_secs(10)).unwrap();
        let settings = Settings {
            format: Format::Text,
            known: Some(&case.known),
            rules: Some(&case.rules),
            safety: SAFE,
            duration: Some(Duration::from_secs(400)),
        };
        let mut sink = Lines(Rc::clone(&case.log), false);
        let mut recorder = Recorder {
            log: Rc::clone(&case.log),
            fail: vec![],
        };
        let outcome = watch(
            &mut monitor,
            &readings,
            &settings,
            Some(&mut recorder),
            &mut sink,
            &mut PausedAfter(std::cell::Cell::new(1)),
        )
        .unwrap();
        assert_eq!(outcome.done, []);
        assert!(
            case.log
                .borrow()
                .iter()
                .any(|line| line.contains("cancelled: paused"))
        );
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
        assert_eq!(result.unwrap().done, [Action::Off, Action::Lock]);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("switching off failed: refused. Locking instead"))
        );
        assert_eq!(acts(&lines), ["act: off", "act: lock"]);
    }

    #[test]
    fn when_locking_fails_it_says_so() {
        let mut case = Case::new(vec![read("k", "1:2#mine")], rules(Some(Action::Lock), &[]));
        stranger_at(&mut case, 20);
        case.fail = vec![Action::Lock];
        let (result, lines) = case.run();
        assert_eq!(result.unwrap().done, [Action::Lock]);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("locking failed: refused"))
        );
        let mut both = Case::new(
            vec![read("c", "5:6#cord")],
            rules(None, &[("5:6#cord", Action::Off)]),
        );
        both.script
            .timeline
            .push((Duration::from_secs(350), Ok(vec![])));
        both.script
            .notices
            .push_back((Duration::from_secs(350), removed()));
        both.fail = vec![Action::Off, Action::Lock];
        let (_, lines) = both.run();
        assert!(
            lines
                .iter()
                .filter(|line| line.contains("locking failed"))
                .count()
                == 1,
            "{lines:?}"
        );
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
