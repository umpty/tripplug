//! Turns devices and changes into text for people and JSON for programs.

use std::fmt::Write as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::device::{Device, escape_spaces, is_unsafe_for_terminal, quote};
use crate::monitor::{Event, Kind, Subject, Unreadable, Via};
use crate::policy::{Plan, Verdict};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
}

/// What a change is judged to call for, when it is judged at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing is judged, as in `watch`.
    Unjudged,
    /// Judged, and nothing is called for.
    Nothing,
    Does(Verdict, Plan),
}

/// The time as `2026-12-29T12:00:01.234Z`, in UTC.
pub fn time(at: SystemTime) -> String {
    let micros = unix_micros(at);
    let seconds = i64::try_from(micros / 1_000_000).unwrap_or(i64::MAX / 2);
    let (year, month, day) = civil(seconds.div_euclid(86_400));
    let in_day = seconds.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        in_day / 3600,
        in_day % 3600 / 60,
        in_day % 60,
        micros % 1_000_000 / 1000
    )
}

/// Microseconds since 1970, which is what to subtract to measure a delay.
pub fn unix_micros(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
    })
}

/// Year, month and day of a day counted from 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    };
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

/// The id of a device that cannot be read: what is known of it.
fn unreadable_id(unreadable: &Unreadable) -> String {
    match (unreadable.vendor, unreadable.product) {
        (Some(vendor), Some(product)) => format!("{vendor:04x}:{product:04x}"),
        _ => "????:????".into(),
    }
}

/// One line for a device. `known` is none when there is no list of known devices.
pub fn device_line(device: &Device, known: Option<bool>) -> String {
    let mut line = format!(
        "{}  {}  {}",
        device.identity,
        device.kinds(),
        escape_spaces(&device.place)
    );
    match known {
        Some(true) => push(&mut line, "known"),
        Some(false) => push(&mut line, "unknown"),
        None => {}
    }
    push(&mut line, &device.label());
    line
}

/// One line for a device that cannot be read.
pub fn unreadable_line(unreadable: &Unreadable) -> String {
    format!(
        "{}  not readable  {}  {}",
        unreadable_id(unreadable),
        escape_spaces(&unreadable.place),
        quote(&unreadable.why)
    )
}

fn push(line: &mut String, text: &str) {
    if !text.is_empty() {
        line.push_str("  ");
        line.push_str(text);
    }
}

pub fn device_json(device: &Device, known: Option<bool>) -> Value {
    json!({
        "id": device.identity.spec(),
        "vendor": device.identity.vendor,
        "product": device.identity.product,
        "serial": device.identity.serial,
        "manufacturer": device.manufacturer,
        "name": device.name,
        "classes": device.classes,
        "kind": device.kinds(),
        "role": device.role.name(),
        "place": device.place,
        "known": known,
    })
}

pub fn unreadable_json(unreadable: &Unreadable) -> Value {
    json!({
        "readable": false,
        "slot": unreadable.slot,
        "place": unreadable.place,
        "vendor": unreadable.vendor,
        "product": unreadable.product,
        "why": unreadable.why,
    })
}

/// A line of JSON. What a terminal could obey is written as `\uXXXX`: the same value for
/// a program, and nothing to obey for a terminal.
pub fn json_line(value: &Value) -> String {
    let mut line = String::new();
    for character in value.to_string().chars() {
        if is_unsafe_for_terminal(character) {
            let mut units = [0u16; 2];
            for unit in character.encode_utf16(&mut units) {
                let _ = write!(line, "\\u{unit:04x}");
            }
        } else {
            line.push(character);
        }
    }
    line
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Present => "present",
        Kind::Plugged => "plugged",
        Kind::Unplugged => "unplugged",
        Kind::Unreadable => "unreadable",
        Kind::UnreadableGone => "unreadable_gone",
        Kind::Read => "read",
        Kind::PluggedGone => "plugged_gone",
        Kind::Blind => "blind",
        Kind::Sighted => "sighted",
        Kind::Deaf => "deaf",
    }
}

fn seconds(duration: Duration) -> u64 {
    duration.as_secs()
}

/// What would happen, in words.
pub fn describe_outcome(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Unjudged | Outcome::Nothing => None,
        Outcome::Does(verdict, Plan::Nothing { why }) => {
            Some(format!("would do nothing: {why} ({})", verdict.reason))
        }
        Outcome::Does(
            verdict,
            Plan::Do {
                action,
                after,
                changed,
            },
        ) => {
            let what = match (action, after.is_zero()) {
                (crate::policy::Action::Lock, _) => "lock".to_string(),
                (crate::policy::Action::Off, _) => {
                    format!("switch off in {} s unless it is cancelled", seconds(*after))
                }
            };
            Some(match changed {
                Some(why) => format!(
                    "would {what} instead of switching off, because {why} ({})",
                    verdict.reason
                ),
                None => format!("would {what} ({})", verdict.reason),
            })
        }
    }
}

/// One line for a change.
pub fn event_line(event: &Event, known: Option<bool>, outcome: &Outcome) -> String {
    let name = kind_name(event.kind).replace('_', " ");
    let mut line = format!("{}  {name:<9}  ", time(event.at));
    match &event.subject {
        Subject::Device(device) => line.push_str(&device_line(device, known)),
        Subject::Unread(unreadable) => line.push_str(&unreadable_line(unreadable)),
        Subject::Text(text) => line.push_str(&quote(text)),
    }
    if event.via == Via::Rescan
        && !matches!(
            event.kind,
            Kind::Present | Kind::Blind | Kind::Sighted | Kind::Deaf
        )
    {
        push(&mut line, "found by a new look");
    }
    if let Some(words) = describe_outcome(outcome) {
        push(&mut line, &words);
    }
    line
}

pub fn event_json(event: &Event, known: Option<bool>, outcome: &Outcome) -> Value {
    let mut value = match &event.subject {
        Subject::Device(device) => device_json(device, known),
        Subject::Unread(unreadable) => unreadable_json(unreadable),
        Subject::Text(text) => json!({ "text": text }),
    };
    if let Some(object) = value.as_object_mut() {
        object.insert("event".into(), kind_name(event.kind).into());
        object.insert("at".into(), time(event.at).into());
        object.insert("unix_micros".into(), unix_micros(event.at).into());
        object.insert(
            "via".into(),
            match event.via {
                Via::Notice => "notice",
                Via::Rescan => "rescan",
            }
            .into(),
        );
        match outcome {
            Outcome::Unjudged => {}
            Outcome::Nothing => {
                object.insert("would".into(), Value::Null);
            }
            Outcome::Does(verdict, plan) => {
                let would = match plan {
                    Plan::Nothing { why } => {
                        json!({"action": null, "reason": verdict.reason.to_string(), "why": why})
                    }
                    Plan::Do {
                        action,
                        after,
                        changed,
                    } => json!({
                        "action": action.to_string(),
                        "reason": verdict.reason.to_string(),
                        "after_seconds": seconds(*after),
                        "instead_of_off_because": changed,
                    }),
                };
                object.insert("would".into(), would);
            }
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::tests::device;
    use crate::policy::{Action, Reason};

    fn at(seconds: u64, micros: u32) -> SystemTime {
        UNIX_EPOCH + Duration::new(seconds, micros * 1000)
    }

    #[test]
    fn writes_the_time_in_utc() {
        assert_eq!(time(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(time(at(951_782_400, 0)), "2000-02-29T00:00:00.000Z");
        assert_eq!(time(at(1_798_545_601, 234_999)), "2026-12-29T12:00:01.234Z");
        assert_eq!(time(at(4_102_444_799, 999_000)), "2099-12-31T23:59:59.999Z");
        assert_eq!(time(at(1_709_164_800, 0)), "2024-02-29T00:00:00.000Z");
        assert_eq!(time(at(1_709_251_200, 0)), "2024-03-01T00:00:00.000Z");
    }

    #[test]
    fn a_time_before_1970_is_the_start_of_1970() {
        assert_eq!(
            time(UNIX_EPOCH - Duration::from_secs(5)),
            "1970-01-01T00:00:00.000Z"
        );
    }

    #[test]
    fn counts_microseconds() {
        assert_eq!(unix_micros(at(2, 5)), 2_000_005);
    }

    fn event(kind: Kind, via: Via) -> Event {
        let mut one = device("1-2", "46d:c077#S");
        one.name = Some("Mouse\u{202e}".into());
        Event {
            kind,
            subject: Subject::Device(one),
            via,
            at: at(1_798_545_601, 234_000),
        }
    }

    fn lock() -> Outcome {
        Outcome::Does(
            Verdict {
                action: Action::Lock,
                reason: Reason::UnknownDevice,
            },
            Plan::Do {
                action: Action::Lock,
                after: Duration::ZERO,
                changed: None,
            },
        )
    }

    #[test]
    fn a_line_for_a_device_puts_the_mark_before_the_name_and_writes_the_name_out() {
        let line = device_line(
            &event(Kind::Plugged, Via::Notice).device().unwrap().clone(),
            Some(false),
        );
        assert_eq!(
            line,
            "046d:c077#S  keyboard or mouse  place\u{20}1-2  unknown  \"Mouse\\u{202e}\""
        );
        assert_eq!(
            device_line(&device("a", "1:2"), None),
            "0001:0002  keyboard or mouse  place\u{20}a"
        );
    }

    #[test]
    fn a_place_is_written_out_too() {
        let mut one = device("a", "1:2");
        one.place = "usb 1\u{1b}[2J  x".into();
        let line = device_line(&one, None);
        assert!(
            !line.contains('\u{1b}') && line.contains("usb 1\\u{1b}[2J \\u{20}x"),
            "{line}"
        );
        let unreadable = Unreadable {
            slot: "s".into(),
            place: "p\u{1b}".into(),
            vendor: None,
            product: None,
            why: "w".into(),
        };
        assert!(!unreadable_line(&unreadable).contains('\u{1b}'));
    }

    #[test]
    fn a_name_cannot_imitate_the_mark_or_the_columns() {
        for name in [
            "Stick  known",
            "Stick\u{2003}\u{2003}known",
            "x\u{2800}known",
            "a\"  known\"",
        ] {
            let mut one = device("a", "1:2");
            one.name = Some(name.into());
            for known in [None, Some(true), Some(false)] {
                let line = device_line(&one, known);
                let (head, tail) = line.split_once('"').unwrap();
                assert!(!tail.is_empty() && line.ends_with('"'), "{line}");
                assert!(
                    !head.contains("known")
                        || head.ends_with("known  ")
                        || head.ends_with("unknown  "),
                    "{line}"
                );
                assert_eq!(tail.matches('"').count(), 1, "{line}");
                assert!(
                    !line.chars().any(|c| c != ' ' && c.is_whitespace()),
                    "{line}"
                );
            }
        }
    }

    #[test]
    fn a_line_for_a_change_says_how_it_was_found_and_what_would_happen() {
        let line = event_line(&event(Kind::Plugged, Via::Rescan), None, &lock());
        assert_eq!(
            line,
            "2026-12-29T12:00:01.234Z  plugged    046d:c077#S  keyboard or mouse  place\u{20}1-2  \"Mouse\\u{202e}\"  found by a new look  would lock (unknown device)"
        );
        let quiet = event_line(
            &event(Kind::Unplugged, Via::Notice),
            None,
            &Outcome::Nothing,
        );
        assert!(!quiet.contains("would"));
    }

    #[test]
    fn says_what_a_changed_plan_and_a_pause_would_do() {
        let verdict = Verdict {
            action: Action::Off,
            reason: Reason::CordGone,
        };
        let off = Outcome::Does(
            verdict,
            Plan::Do {
                action: Action::Off,
                after: Duration::from_secs(10),
                changed: None,
            },
        );
        assert_eq!(
            describe_outcome(&off).unwrap(),
            "would switch off in 10 s unless it is cancelled (cord gone)"
        );
        let changed = Outcome::Does(
            verdict,
            Plan::Do {
                action: Action::Lock,
                after: Duration::ZERO,
                changed: Some("it is early".into()),
            },
        );
        assert_eq!(
            describe_outcome(&changed).unwrap(),
            "would lock instead of switching off, because it is early (cord gone)"
        );
        let paused = Outcome::Does(
            verdict,
            Plan::Nothing {
                why: "paused".into(),
            },
        );
        assert_eq!(
            describe_outcome(&paused).unwrap(),
            "would do nothing: paused (cord gone)"
        );
        assert_eq!(describe_outcome(&Outcome::Nothing), None);
    }

    #[test]
    fn lines_for_what_cannot_be_read_and_for_the_watching_itself() {
        let unreadable = Unreadable {
            slot: "1-1".into(),
            place: "usb 1-1".into(),
            vendor: Some(0x46d),
            product: None,
            why: "serial: denied".into(),
        };
        assert_eq!(
            unreadable_line(&unreadable),
            "????:????  not readable  usb\u{20}1-1  \"serial: denied\""
        );
        let full = Unreadable {
            product: Some(0xc077),
            ..unreadable.clone()
        };
        assert!(unreadable_line(&full).starts_with("046d:c077  not readable"));
        let event = Event {
            kind: Kind::UnreadableGone,
            subject: Subject::Unread(full),
            via: Via::Rescan,
            at: at(0, 0),
        };
        assert!(event_line(&event, None, &Outcome::Nothing).contains("unreadable gone"));
        let blind = Event {
            kind: Kind::Blind,
            subject: Subject::Text("sysfs\n".into()),
            via: Via::Rescan,
            at: at(0, 0),
        };
        let text = event_line(&blind, None, &Outcome::Nothing);
        assert!(text.ends_with("blind      \"sysfs\\u{a}\""), "{text}");
        assert_eq!(
            event_json(&blind, None, &Outcome::Unjudged)["text"],
            "sysfs\n"
        );
    }

    #[test]
    fn json_keeps_the_exact_text_and_adds_the_judgement_only_when_asked() {
        let plain = event_json(&event(Kind::Plugged, Via::Notice), None, &Outcome::Unjudged);
        assert_eq!(plain["name"], "Mouse\u{202e}");
        assert_eq!(plain["event"], "plugged");
        assert_eq!(plain["via"], "notice");
        assert_eq!(plain["role"], "device");
        assert_eq!(plain["unix_micros"], 1_798_545_601_234_000_u64);
        assert!(plain.get("would").is_none());
        let nothing = event_json(
            &event(Kind::Plugged, Via::Notice),
            Some(true),
            &Outcome::Nothing,
        );
        assert_eq!(nothing["would"], Value::Null);
        assert_eq!(nothing["known"], true);
        let verdict = Verdict {
            action: Action::Off,
            reason: Reason::CordGone,
        };
        let off = Plan::Do {
            action: Action::Off,
            after: Duration::from_secs(10),
            changed: None,
        };
        let cord = event_json(
            &event(Kind::Unplugged, Via::Rescan),
            None,
            &Outcome::Does(verdict, off),
        );
        assert_eq!(cord["would"]["action"], "off");
        assert_eq!(cord["would"]["after_seconds"], 10);
        assert_eq!(cord["would"]["reason"], "cord gone");
        assert_eq!(cord["via"], "rescan");
        let held = Plan::Nothing {
            why: "paused".into(),
        };
        let paused = event_json(
            &event(Kind::Unplugged, Via::Rescan),
            None,
            &Outcome::Does(verdict, held),
        );
        assert_eq!(paused["would"]["action"], Value::Null);
        assert_eq!(paused["would"]["why"], "paused");
    }

    #[test]
    fn json_for_a_terminal_writes_out_what_a_terminal_could_obey() {
        let value = json!({"a": "x\u{9b}2J\u{7f}\u{202e}\u{1b}[\u{85}\u{1f600}\u{e9}"});
        let line = json_line(&value);
        assert!(line.is_ascii() || line.contains('\u{e9}'));
        for bad in ['\u{9b}', '\u{7f}', '\u{202e}', '\u{1b}', '\u{85}'] {
            assert!(!line.contains(bad), "{bad:?}");
        }
        let back: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(back, value);
        assert!(line.contains("\\u009b") && line.contains("\\u202e") && line.contains('\u{1f600}'));
    }

    #[test]
    fn a_json_line_is_one_line() {
        assert!(!json_line(&json!({"a": "x\ny"})).contains('\n'));
    }
}
