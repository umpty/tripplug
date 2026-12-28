//! The commands, with their input and output given: no files and no system here.

use std::io::{self, Write};
use std::time::{Duration, Instant, SystemTime};

use crate::device::Device;
use crate::error::Error;
use crate::known::Known;
use crate::monitor::{Event, Kind, Monitor, Source, Via};
use crate::policy::{Judgement, Policy};
use crate::report::{Format, device_json, device_line, event_json, event_line};

/// How long to wait for a change before looking at the end time again.
const SLICE: Duration = Duration::from_secs(3600);

#[derive(Debug, thiserror::Error)]
pub enum Failure {
    #[error(transparent)]
    Error(#[from] Error),
    #[error("cannot write the output: {0}")]
    Output(#[from] io::Error),
}

pub struct Settings<'a> {
    pub format: Format,
    pub known: Option<&'a Known>,
    /// When set, every change is judged and what would happen is shown.
    pub policy: Option<&'a Policy>,
    /// How long to watch. Without it, until stopped.
    pub duration: Option<Duration>,
}

/// How a watch ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    /// How many changes, devices at the start included, would have made something happen.
    pub would_act: usize,
}

pub fn list(
    devices: &[Device],
    known: Option<&Known>,
    format: Format,
    out: &mut impl Write,
) -> io::Result<()> {
    for device in devices {
        let known = known.map(|known| known.contains(&device.identity));
        match format {
            Format::Text => writeln!(out, "{}", device_line(device, known))?,
            Format::Json => writeln!(out, "{}", device_json(device, known))?,
        }
    }
    out.flush()
}

/// Shows the changes as they come until `settings.duration` has passed.
///
/// With a policy it also shows the devices of the start that it would act on.
pub fn watch<S: Source>(
    monitor: &mut Monitor<S>,
    start: &[Device],
    settings: &Settings<'_>,
    out: &mut impl Write,
) -> Result<Outcome, Failure> {
    let ends = settings.duration.map(|duration| Instant::now() + duration);
    let mut would_act = 0;
    let empty = Known::default();
    let list = settings.known.unwrap_or(&empty);
    if settings.policy.is_some() {
        for device in start {
            let event = Event {
                kind: Kind::Present,
                device: device.clone(),
                via: Via::Notice,
                at: SystemTime::now(),
            };
            if show(&event, settings, list, out, true)? {
                would_act += 1;
            }
        }
    }
    loop {
        let wait = ends.map_or(SLICE, |ends| ends.saturating_duration_since(Instant::now()));
        match monitor.next(wait.min(SLICE))? {
            Some(event) => {
                if show(&event, settings, list, out, false)? {
                    would_act += 1;
                }
            }
            None if ends.is_some_and(|ends| Instant::now() >= ends) => {
                return Ok(Outcome { would_act });
            }
            None => {}
        }
    }
}

/// Writes one change. Returns whether something would happen for it.
fn show(
    event: &Event,
    settings: &Settings<'_>,
    list: &Known,
    out: &mut impl Write,
    only_when_acting: bool,
) -> io::Result<bool> {
    let known = settings
        .known
        .map(|known| known.contains(&event.device.identity));
    let judgement = match settings.policy {
        None => Judgement::Unjudged,
        Some(policy) => policy
            .decide(list, event)
            .map_or(Judgement::Nothing, Judgement::Would),
    };
    let acts = judgement.would().is_some();
    if only_when_acting && !acts {
        return Ok(false);
    }
    match settings.format {
        Format::Text => writeln!(out, "{}", event_line(event, known, judgement))?,
        Format::Json => writeln!(out, "{}", event_json(event, known, judgement))?,
    }
    out.flush()?;
    Ok(acts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::Change;
    use crate::monitor::fake::{Script, device};
    use crate::policy::{Action, Cord};

    fn run(
        start: Vec<Device>,
        changes: Vec<Change>,
        known: Option<&Known>,
        policy: Option<&Policy>,
        format: Format,
    ) -> (Result<Outcome, Failure>, String) {
        let (mut monitor, now) =
            Monitor::start(Script::new(start, changes), Duration::from_secs(3600)).unwrap();
        let settings = Settings {
            format,
            known,
            policy,
            duration: None,
        };
        let mut out = Vec::new();
        let result = watch(&mut monitor, &now, &settings, &mut out);
        (result, String::from_utf8(out).unwrap())
    }

    fn lock_unknown() -> Policy {
        Policy {
            unknown: Some(Action::Lock),
            cords: vec![],
        }
    }

    #[test]
    fn lists_devices_with_and_without_a_list_of_known_ones() {
        let devices = [device("a", "1:2"), device("b", "3:4")];
        let known = Known::from_devices(&devices[..1]);
        let mut out = Vec::new();
        list(&devices, Some(&known), Format::Text, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.lines().next().unwrap().ends_with("known"), "{text}");
        assert!(text.lines().nth(1).unwrap().ends_with("unknown"), "{text}");
        let mut out = Vec::new();
        list(&devices, None, Format::Json, &mut out).unwrap();
        let line: serde_json::Value =
            serde_json::from_slice(out.split(|byte| *byte == b'\n').next().unwrap()).unwrap();
        assert_eq!(line["id"], "0001:0002");
        assert_eq!(line["known"], serde_json::Value::Null);
    }

    #[test]
    fn a_watch_shows_changes_and_ends_when_the_changes_end() {
        let mouse = device("a", "1:2");
        let (result, text) = run(
            vec![],
            vec![Change::Plugged(mouse.clone()), Change::Unplugged(mouse)],
            None,
            None,
            Format::Text,
        );
        assert!(matches!(result, Err(Failure::Error(Error::Ended(_)))));
        let kinds: Vec<&str> = text
            .lines()
            .map(|line| line.split_whitespace().nth(1).unwrap())
            .collect();
        assert_eq!(kinds, ["plugged", "unplugged"]);
    }

    #[test]
    fn a_watch_ends_at_its_time_with_nothing_to_show() {
        struct Quiet;
        impl Source for Quiet {
            fn snapshot(&mut self) -> Result<Vec<Device>, Error> {
                Ok(vec![])
            }
            fn next(&mut self, timeout: Duration) -> Result<Option<Change>, Error> {
                std::thread::sleep(timeout.min(Duration::from_millis(5)));
                Ok(None)
            }
        }
        let (mut monitor, now) = Monitor::start(Quiet, Duration::from_secs(3600)).unwrap();
        let settings = Settings {
            format: Format::Text,
            known: None,
            policy: None,
            duration: Some(Duration::from_millis(30)),
        };
        let mut out = Vec::new();
        let outcome = watch(&mut monitor, &now, &settings, &mut out).unwrap();
        assert_eq!(outcome, Outcome { would_act: 0 });
        assert_eq!(out.len(), 0);
    }

    #[test]
    fn a_test_judges_each_change() {
        let known = Known::from_devices(&[device("a", "1:2")]);
        let policy = lock_unknown();
        let (_, text) = run(
            vec![],
            vec![
                Change::Plugged(device("a", "1:2")),
                Change::Plugged(device("b", "9:9#x")),
            ],
            Some(&known),
            Some(&policy),
            Format::Text,
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(!lines[0].contains("would"), "{text}");
        assert!(lines[1].ends_with("would lock (unknown device)"), "{text}");
    }

    #[test]
    fn a_test_shows_the_unknown_devices_that_are_there_at_the_start_and_only_those() {
        let known = Known::from_devices(&[device("a", "1:2")]);
        let policy = lock_unknown();
        let (result, text) = run(
            vec![device("a", "1:2"), device("b", "9:9")],
            vec![],
            Some(&known),
            Some(&policy),
            Format::Json,
        );
        assert!(result.is_err());
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["event"], "present");
        assert_eq!(lines[0]["id"], "0009:0009");
        assert_eq!(lines[0]["would"]["action"], "lock");
    }

    #[test]
    fn counts_what_would_act() {
        struct Two(Vec<Change>);
        impl Source for Two {
            fn snapshot(&mut self) -> Result<Vec<Device>, Error> {
                Ok(vec![])
            }
            fn next(&mut self, _: Duration) -> Result<Option<Change>, Error> {
                Ok(self.0.pop())
            }
        }
        let policy = Policy {
            unknown: Some(Action::Lock),
            cords: vec![Cord {
                device: "1:2".parse().unwrap(),
                action: Action::Off,
            }],
        };
        let known = Known::from_devices(&[device("a", "1:2")]);
        let changes = vec![
            Change::Unplugged(device("a", "1:2")),
            Change::Plugged(device("b", "9:9")),
            Change::Plugged(device("a", "1:2")),
        ];
        let (mut monitor, now) = Monitor::start(Two(changes), Duration::from_secs(3600)).unwrap();
        let settings = Settings {
            format: Format::Text,
            known: Some(&known),
            policy: Some(&policy),
            duration: Some(Duration::from_millis(20)),
        };
        let mut out = Vec::new();
        let outcome = watch(&mut monitor, &now, &settings, &mut out).unwrap();
        assert_eq!(outcome.would_act, 2, "{}", String::from_utf8_lossy(&out));
    }

    #[test]
    fn a_closed_output_is_a_failure_that_is_told() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (mut monitor, now) = Monitor::start(
            Script::new(vec![], vec![Change::Plugged(device("a", "1:2"))]),
            Duration::from_secs(3600),
        )
        .unwrap();
        let settings = Settings {
            format: Format::Text,
            known: None,
            policy: None,
            duration: None,
        };
        let failure = watch(&mut monitor, &now, &settings, &mut Closed).unwrap_err();
        assert!(
            matches!(failure, Failure::Output(error) if error.kind() == io::ErrorKind::BrokenPipe)
        );
    }
}
