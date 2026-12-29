//! What a change calls for. Nothing here does anything.

use std::fmt::{self, Display};
use std::time::Duration;

use crate::device::{Identity, Role, is_controller_place};
use crate::known::Known;
use crate::monitor::{Event, Kind, Subject};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    Lock,
    Off,
}

impl Display for Action {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Lock => "lock",
            Self::Off => "off",
        })
    }
}

/// A device worn as a cord: when it goes, the action happens. It has a serial number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cord {
    pub device: Identity,
    pub action: Action,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// What happens when a device that is not known appears.
    pub unknown: Option<Action>,
    pub cords: Vec<Cord>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    UnknownDevice,
    /// A device that the system has and that this program cannot read.
    CannotRead,
    CordGone,
}

impl Display for Reason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnknownDevice => "unknown device",
            Self::CannotRead => "a device that cannot be read",
            Self::CordGone => "cord gone",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub action: Action,
    pub reason: Reason,
}

impl Rules {
    /// The action for a change, or none. Devices that are there when the watching begins
    /// never give one. Neither do controllers and hubs. When several cords go at once,
    /// off wins.
    pub fn decide(&self, known: &Known, event: &Event) -> Option<Verdict> {
        match (event.kind, &event.subject) {
            (Kind::Plugged, Subject::Device(device)) if device.role == Role::Device => self
                .unknown
                .filter(|_| !known.knows(device))
                .map(|action| Verdict {
                    action,
                    reason: Reason::UnknownDevice,
                }),
            (Kind::Unreadable, Subject::Unread(unreadable))
                if is_controller_place(&unreadable.slot) =>
            {
                None
            }
            // Not read, so not known: it locks, and never switches off.
            (Kind::Unreadable, _) => self.unknown.map(|_| Verdict {
                action: Action::Lock,
                reason: Reason::CannotRead,
            }),
            (Kind::Unplugged, Subject::Device(device)) if device.role == Role::Device => self
                .cords
                .iter()
                .filter(|cord| cord.device == device.identity)
                .map(|cord| cord.action)
                .max()
                .map(|action| Verdict {
                    action,
                    reason: Reason::CordGone,
                }),
            // Seen for too short a time to read (`PluggedGone`) is named, and never a reason by
            // itself, as are the rest.
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.unknown.is_none() && self.cords.is_empty()
    }

    /// Whether any rule switches the computer off.
    pub fn wants_off(&self) -> bool {
        self.unknown == Some(Action::Off)
            || self.cords.iter().any(|cord| cord.action == Action::Off)
    }
}

/// What the settings and the moment allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Safety {
    /// The user wrote it in the settings and confirmed it once.
    pub off_allowed: bool,
    /// Switching off waits this long after the start and after waking up.
    pub holdoff: Duration,
    /// Switching off waits this long, and a cord that is back stops it.
    pub grace: Duration,
}

/// What is done about a verdict, and why it is not what the rule says, if it is not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Nothing {
        why: String,
    },
    Do {
        action: Action,
        after: Duration,
        changed: Option<String>,
    },
}

impl Safety {
    pub fn plan(
        &self,
        verdict: Verdict,
        since_start: Duration,
        since_wake: Option<Duration>,
        paused: bool,
    ) -> Plan {
        if paused {
            return Plan::Nothing {
                why: "paused".into(),
            };
        }
        if verdict.action == Action::Lock {
            return Plan::Do {
                action: Action::Lock,
                after: Duration::ZERO,
                changed: None,
            };
        }
        let lock = |why: String| Plan::Do {
            action: Action::Lock,
            after: Duration::ZERO,
            changed: Some(why),
        };
        if !self.off_allowed {
            return lock("switching off is not allowed in the settings".into());
        }
        if since_start < self.holdoff {
            return lock(format!(
                "switching off waits until {} s after the start, and it is {} s",
                self.holdoff.as_secs(),
                since_start.as_secs()
            ));
        }
        if let Some(since) = since_wake.filter(|since| *since < self.holdoff) {
            return lock(format!(
                "switching off waits until {} s after waking up, and it is {} s",
                self.holdoff.as_secs(),
                since.as_secs()
            ));
        }
        Plan::Do {
            action: Action::Off,
            after: self.grace,
            changed: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::device::tests::{device, identity};
    use crate::monitor::{Unreadable, Via};

    fn event(kind: Kind, spec: &str) -> Event {
        Event {
            kind,
            subject: Subject::Device(device("slot", spec)),
            via: Via::Notice,
            at: SystemTime::now(),
        }
    }

    fn known() -> Known {
        Known::from_devices(&[device("a", "1:2#mine")])
    }

    fn cord(spec: &str, action: Action) -> Cord {
        Cord {
            device: identity(spec),
            action,
        }
    }

    fn rules(unknown: Option<Action>, cords: Vec<Cord>) -> Rules {
        Rules { unknown, cords }
    }

    #[test]
    fn an_unknown_device_that_is_plugged_in_calls_for_the_action() {
        let verdict = rules(Some(Action::Off), vec![])
            .decide(&known(), &event(Kind::Plugged, "9:9#x"))
            .unwrap();
        assert_eq!(
            (verdict.action, verdict.reason),
            (Action::Off, Reason::UnknownDevice)
        );
    }

    #[test]
    fn what_is_there_at_the_start_never_calls_for_anything() {
        let all = rules(Some(Action::Off), vec![cord("5:6#s", Action::Off)]);
        for spec in ["9:9#x", "5:6#s"] {
            assert_eq!(all.decide(&known(), &event(Kind::Present, spec)), None);
        }
    }

    #[test]
    fn a_known_device_does_not_and_the_same_model_with_another_serial_does() {
        let policy = rules(Some(Action::Lock), vec![]);
        assert_eq!(
            policy.decide(&known(), &event(Kind::Plugged, "1:2#mine")),
            None
        );
        assert!(
            policy
                .decide(&known(), &event(Kind::Plugged, "1:2#other"))
                .is_some()
        );
        assert!(
            policy
                .decide(&known(), &event(Kind::Plugged, "1:2"))
                .is_some()
        );
    }

    #[test]
    fn controllers_and_hubs_never_call_for_anything() {
        let policy = rules(Some(Action::Off), vec![cord("5:6#s", Action::Off)]);
        for role in [Role::Controller, Role::Hub] {
            for kind in [Kind::Plugged, Kind::Unplugged] {
                let mut event = event(kind, "5:6#s");
                if let Subject::Device(device) = &mut event.subject {
                    device.role = role;
                }
                assert_eq!(policy.decide(&known(), &event), None, "{role:?} {kind:?}");
            }
        }
    }

    fn unread_event(kind: Kind, slot: &str) -> Event {
        Event {
            kind,
            subject: Subject::Unread(Unreadable {
                slot: slot.into(),
                place: slot.into(),
                vendor: Some(1),
                product: Some(2),
                why: "w".into(),
            }),
            via: Via::Notice,
            at: SystemTime::now(),
        }
    }

    #[test]
    fn a_device_that_stays_unreadable_is_unknown_and_locks_but_never_switches_off() {
        for action in [Action::Lock, Action::Off] {
            let policy = rules(Some(action), vec![]);
            let verdict = policy
                .decide(&known(), &unread_event(Kind::Unreadable, "1-1"))
                .unwrap();
            assert_eq!(
                (verdict.action, verdict.reason),
                (Action::Lock, Reason::CannotRead)
            );
        }
        assert_eq!(
            rules(None, vec![]).decide(&known(), &unread_event(Kind::Unreadable, "1-1")),
            None
        );
    }

    #[test]
    fn a_device_seen_too_shortly_to_read_never_calls_for_anything() {
        let policy = rules(Some(Action::Off), vec![]);
        assert_eq!(
            policy.decide(&known(), &unread_event(Kind::PluggedGone, "1-1")),
            None
        );
        assert_eq!(
            policy.decide(&known(), &unread_event(Kind::UnreadableGone, "1-1")),
            None
        );
    }

    #[test]
    fn a_controller_by_its_name_never_calls_for_anything() {
        let policy = rules(Some(Action::Lock), vec![]);
        for kind in [Kind::Unreadable, Kind::PluggedGone] {
            assert_eq!(policy.decide(&known(), &unread_event(kind, "usb5")), None);
        }
        assert!(
            policy
                .decide(&known(), &unread_event(Kind::Unreadable, "usb5-1"))
                .is_some()
        );
    }

    #[test]
    fn a_cord_that_goes_calls_for_its_action_and_nothing_else_does() {
        let policy = rules(None, vec![cord("5:6#band", Action::Off)]);
        let gone = policy
            .decide(&known(), &event(Kind::Unplugged, "5:6#band"))
            .unwrap();
        assert_eq!((gone.action, gone.reason), (Action::Off, Reason::CordGone));
        for (kind, spec) in [
            (Kind::Plugged, "5:6#band"),
            (Kind::Read, "5:6#band"),
            (Kind::Unplugged, "5:6#other"),
            (Kind::Unplugged, "5:6"),
            (Kind::Unplugged, "5:7#band"),
        ] {
            assert_eq!(
                policy.decide(&known(), &event(kind, spec)),
                None,
                "{kind:?} {spec}"
            );
        }
    }

    #[test]
    fn when_several_cords_go_off_wins() {
        let a = rules(
            None,
            vec![cord("5:6#a", Action::Lock), cord("5:6#a", Action::Off)],
        );
        let b = rules(
            None,
            vec![cord("5:6#a", Action::Off), cord("5:6#a", Action::Lock)],
        );
        for policy in [a, b] {
            let verdict = policy
                .decide(&known(), &event(Kind::Unplugged, "5:6#a"))
                .unwrap();
            assert_eq!(verdict.action, Action::Off);
        }
    }

    #[test]
    fn events_about_the_watching_itself_call_for_nothing() {
        let policy = rules(Some(Action::Off), vec![]);
        for kind in [Kind::Blind, Kind::Sighted, Kind::Deaf] {
            let event = Event {
                kind,
                subject: Subject::Text("t".into()),
                via: Via::Rescan,
                at: SystemTime::now(),
            };
            assert_eq!(policy.decide(&known(), &event), None);
        }
    }

    #[test]
    fn says_whether_a_rule_switches_off_and_whether_there_is_a_rule() {
        assert!(Rules::default().is_empty());
        assert!(!rules(Some(Action::Lock), vec![cord("1:2#a", Action::Lock)]).wants_off());
        assert!(rules(Some(Action::Off), vec![]).wants_off());
        assert!(rules(None, vec![cord("1:2#a", Action::Off)]).wants_off());
        assert!(!rules(Some(Action::Lock), vec![]).is_empty());
    }

    const SAFETY: Safety = Safety {
        off_allowed: true,
        holdoff: Duration::from_secs(300),
        grace: Duration::from_secs(10),
    };

    fn verdict(action: Action) -> Verdict {
        Verdict {
            action,
            reason: Reason::CordGone,
        }
    }

    const LONG: Duration = Duration::from_secs(10_000);

    #[test]
    fn locking_is_done_at_once_and_always() {
        let safety = Safety {
            off_allowed: false,
            ..SAFETY
        };
        let plan = safety.plan(
            verdict(Action::Lock),
            Duration::ZERO,
            Some(Duration::ZERO),
            false,
        );
        assert_eq!(
            plan,
            Plan::Do {
                action: Action::Lock,
                after: Duration::ZERO,
                changed: None
            }
        );
    }

    #[test]
    fn switching_off_waits_for_the_grace_time_when_it_is_allowed_and_late_enough() {
        let plan = SAFETY.plan(verdict(Action::Off), LONG, None, false);
        assert_eq!(
            plan,
            Plan::Do {
                action: Action::Off,
                after: SAFETY.grace,
                changed: None
            }
        );
        let after_wake = SAFETY.plan(
            verdict(Action::Off),
            LONG,
            Some(Duration::from_secs(300)),
            false,
        );
        assert!(matches!(
            after_wake,
            Plan::Do {
                action: Action::Off,
                ..
            }
        ));
    }

    #[test]
    fn switching_off_becomes_locking_when_it_is_not_allowed_or_too_early() {
        let not_allowed = Safety {
            off_allowed: false,
            ..SAFETY
        };
        let cases = [
            (
                not_allowed.plan(verdict(Action::Off), LONG, None, false),
                "not allowed",
            ),
            (
                SAFETY.plan(verdict(Action::Off), Duration::from_secs(299), None, false),
                "after the start",
            ),
            (
                SAFETY.plan(
                    verdict(Action::Off),
                    LONG,
                    Some(Duration::from_secs(299)),
                    false,
                ),
                "after waking up",
            ),
        ];
        for (plan, word) in cases {
            match plan {
                Plan::Do {
                    action: Action::Lock,
                    after,
                    changed: Some(why),
                } => {
                    assert_eq!(after, Duration::ZERO);
                    assert!(why.contains(word), "{why}");
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_pause_means_nothing_is_done() {
        for action in [Action::Lock, Action::Off] {
            assert!(matches!(
                SAFETY.plan(verdict(action), LONG, None, true),
                Plan::Nothing { .. }
            ));
        }
    }

    #[test]
    fn names_the_actions_and_reasons() {
        assert_eq!(Action::Lock.to_string(), "lock");
        assert_eq!(Action::Off.to_string(), "off");
        assert_eq!(Reason::UnknownDevice.to_string(), "unknown device");
        assert_eq!(Reason::CordGone.to_string(), "cord gone");
        assert!(Reason::CannotRead.to_string().contains("cannot be read"));
    }
}
