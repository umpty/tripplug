//! Turns devices and changes into text for people and JSON for programs.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::device::{Device, escape};
use crate::monitor::{Event, Kind, Via};
use crate::policy::Judgement;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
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

/// One line for a device. `known` is none when there is no list of known devices.
pub fn device_line(device: &Device, known: Option<bool>) -> String {
    let mut line = format!(
        "{}  {}  {}",
        device.identity,
        device.kind(),
        escape(&device.place)
    );
    push(&mut line, &device.label());
    match known {
        Some(true) => push(&mut line, "known"),
        Some(false) => push(&mut line, "unknown"),
        None => {}
    }
    line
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
        "class": device.class,
        "kind": device.kind(),
        "place": device.place,
        "known": known,
    })
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Present => "present",
        Kind::Plugged => "plugged",
        Kind::Unplugged => "unplugged",
    }
}

/// One line for a change.
pub fn event_line(event: &Event, known: Option<bool>, judgement: Judgement) -> String {
    let mut line = format!(
        "{}  {:<9}  {}",
        time(event.at),
        kind_name(event.kind),
        device_line(&event.device, known)
    );
    if event.via == Via::Rescan {
        push(&mut line, "found by a new look");
    }
    if let Judgement::Would(verdict) = judgement {
        push(
            &mut line,
            &format!("would {} ({})", verdict.action, verdict.reason),
        );
    }
    line
}

pub fn event_json(event: &Event, known: Option<bool>, judgement: Judgement) -> Value {
    let mut value = device_json(&event.device, known);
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
        match judgement {
            Judgement::Unjudged => {}
            Judgement::Nothing => {
                object.insert("would".into(), Value::Null);
            }
            Judgement::Would(verdict) => {
                object.insert(
                    "would".into(),
                    json!({"action": verdict.action.to_string(), "reason": verdict.reason.to_string()}),
                );
            }
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::monitor::fake::device;
    use crate::policy::{Action, Reason, Verdict};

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
        let mut device = device("1-2", "46d:c077#S");
        device.name = Some("Mouse\u{202e}".into());
        Event {
            kind,
            device,
            via,
            at: at(1_798_545_601, 234_000),
        }
    }

    #[test]
    fn a_line_for_a_device_has_no_hidden_characters() {
        let line = device_line(&event(Kind::Plugged, Via::Notice).device, Some(false));
        assert_eq!(
            line,
            "046d:c077#S  other  place 1-2  Mouse\\u{202e}  unknown"
        );
        assert_eq!(
            device_line(&device("a", "1:2"), None),
            "0001:0002  other  place a"
        );
    }

    #[test]
    fn a_line_for_a_change_says_how_it_was_found_and_what_would_happen() {
        let verdict = Verdict {
            action: Action::Lock,
            reason: Reason::UnknownDevice,
        };
        let line = event_line(
            &event(Kind::Plugged, Via::Rescan),
            None,
            Judgement::Would(verdict),
        );
        assert_eq!(
            line,
            "2026-12-29T12:00:01.234Z  plugged    046d:c077#S  other  place 1-2  Mouse\\u{202e}  found by a new look  would lock (unknown device)"
        );
        let quiet = event_line(
            &event(Kind::Unplugged, Via::Notice),
            None,
            Judgement::Nothing,
        );
        assert!(!quiet.contains("would"));
    }

    #[test]
    fn json_keeps_the_exact_text_and_adds_the_judgement_only_when_asked() {
        let plain = event_json(
            &event(Kind::Plugged, Via::Notice),
            None,
            Judgement::Unjudged,
        );
        assert_eq!(plain["name"], "Mouse\u{202e}");
        assert_eq!(plain["event"], "plugged");
        assert_eq!(plain["via"], "notice");
        assert_eq!(plain["unix_micros"], 1_798_545_601_234_000_u64);
        assert!(plain.get("would").is_none());
        let nothing = event_json(
            &event(Kind::Plugged, Via::Notice),
            Some(true),
            Judgement::Nothing,
        );
        assert_eq!(nothing["would"], Value::Null);
        assert_eq!(nothing["known"], true);
        let verdict = Verdict {
            action: Action::Off,
            reason: Reason::CordGone,
        };
        let cord = event_json(
            &event(Kind::Unplugged, Via::Rescan),
            None,
            Judgement::Would(verdict),
        );
        assert_eq!(cord["would"]["action"], "off");
        assert_eq!(cord["would"]["reason"], "cord gone");
        assert_eq!(cord["via"], "rescan");
    }
}
