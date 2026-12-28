//! What would happen for a change. Nothing here does anything.

use std::fmt::{self, Display};

use crate::device::Identity;
use crate::known::Known;
use crate::monitor::{Event, Kind};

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

/// A device worn as a cord: when it goes, the action happens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cord {
    pub device: Identity,
    pub action: Action,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    /// What happens when a device that is not known appears.
    pub unknown: Option<Action>,
    pub cords: Vec<Cord>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    UnknownDevice,
    CordGone,
}

impl Display for Reason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnknownDevice => "unknown device",
            Self::CordGone => "cord gone",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub action: Action,
    pub reason: Reason,
}

impl Policy {
    /// The action for a change, or none. When several cords go at once, off wins.
    pub fn decide(&self, known: &Known, event: &Event) -> Option<Verdict> {
        let identity = &event.device.identity;
        match event.kind {
            Kind::Present | Kind::Plugged => self
                .unknown
                .filter(|_| !known.contains(identity))
                .map(|action| Verdict {
                    action,
                    reason: Reason::UnknownDevice,
                }),
            Kind::Unplugged => self
                .cords
                .iter()
                .filter(|cord| cord.device.covers(identity))
                .map(|cord| cord.action)
                .max()
                .map(|action| Verdict {
                    action,
                    reason: Reason::CordGone,
                }),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.unknown.is_none() && self.cords.is_empty()
    }
}

/// What a change is judged to do, when it is judged at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judgement {
    /// Nothing is judged, as in `watch`.
    Unjudged,
    /// Judged, and nothing would happen.
    Nothing,
    Would(Verdict),
}

impl Judgement {
    pub fn would(self) -> Option<Verdict> {
        match self {
            Self::Would(verdict) => Some(verdict),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::monitor::Via;
    use crate::monitor::fake::device;

    fn event(kind: Kind, identity: &str) -> Event {
        Event {
            kind,
            device: device("slot", identity),
            via: Via::Notice,
            at: SystemTime::now(),
        }
    }

    fn known() -> Known {
        Known::from_devices(&[device("a", "1:2#mine")])
    }

    fn cord(identity: &str, action: Action) -> Cord {
        Cord {
            device: identity.parse().unwrap(),
            action,
        }
    }

    #[test]
    fn an_unknown_device_that_is_plugged_in_triggers_the_action() {
        let policy = Policy {
            unknown: Some(Action::Off),
            cords: vec![],
        };
        for kind in [Kind::Plugged, Kind::Present] {
            let verdict = policy.decide(&known(), &event(kind, "9:9#x")).unwrap();
            assert_eq!(verdict.action, Action::Off);
            assert_eq!(verdict.reason, Reason::UnknownDevice);
        }
    }

    #[test]
    fn a_known_device_does_not_trigger() {
        let policy = Policy {
            unknown: Some(Action::Lock),
            cords: vec![],
        };
        assert_eq!(
            policy.decide(&known(), &event(Kind::Plugged, "1:2#mine")),
            None
        );
    }

    #[test]
    fn the_same_model_with_another_serial_number_is_unknown() {
        let policy = Policy {
            unknown: Some(Action::Lock),
            cords: vec![],
        };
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
    fn an_unknown_device_that_goes_does_nothing() {
        let policy = Policy {
            unknown: Some(Action::Lock),
            cords: vec![],
        };
        assert_eq!(
            policy.decide(&known(), &event(Kind::Unplugged, "9:9")),
            None
        );
    }

    #[test]
    fn without_an_unknown_rule_nothing_is_judged_unknown() {
        let policy = Policy {
            unknown: None,
            cords: vec![cord("1:2", Action::Lock)],
        };
        assert_eq!(policy.decide(&known(), &event(Kind::Plugged, "9:9")), None);
    }

    #[test]
    fn a_cord_that_goes_triggers_and_one_that_comes_does_not() {
        let policy = Policy {
            unknown: None,
            cords: vec![cord("5:6#band", Action::Off)],
        };
        let gone = policy
            .decide(&known(), &event(Kind::Unplugged, "5:6#band"))
            .unwrap();
        assert_eq!((gone.action, gone.reason), (Action::Off, Reason::CordGone));
        assert_eq!(
            policy.decide(&known(), &event(Kind::Plugged, "5:6#band")),
            None
        );
        assert_eq!(
            policy.decide(&known(), &event(Kind::Present, "5:6#band")),
            None
        );
        assert_eq!(
            policy.decide(&known(), &event(Kind::Unplugged, "5:6#other")),
            None
        );
        assert_eq!(
            policy.decide(&known(), &event(Kind::Unplugged, "5:7#band")),
            None
        );
    }

    #[test]
    fn a_cord_without_a_serial_number_is_any_device_of_that_model() {
        let policy = Policy {
            unknown: None,
            cords: vec![cord("5:6", Action::Lock)],
        };
        assert!(
            policy
                .decide(&known(), &event(Kind::Unplugged, "5:6#any"))
                .is_some()
        );
        assert!(
            policy
                .decide(&known(), &event(Kind::Unplugged, "5:6"))
                .is_some()
        );
    }

    #[test]
    fn when_several_cords_go_off_wins() {
        let policy = Policy {
            unknown: None,
            cords: vec![cord("5:6", Action::Off), cord("5:6#a", Action::Lock)],
        };
        let verdict = policy
            .decide(&known(), &event(Kind::Unplugged, "5:6#a"))
            .unwrap();
        assert_eq!(verdict.action, Action::Off);
        let reversed = Policy {
            unknown: None,
            cords: vec![cord("5:6#a", Action::Lock), cord("5:6", Action::Off)],
        };
        let verdict = reversed
            .decide(&known(), &event(Kind::Unplugged, "5:6#a"))
            .unwrap();
        assert_eq!(verdict.action, Action::Off);
    }

    #[test]
    fn an_empty_policy_never_acts() {
        let policy = Policy::default();
        assert!(policy.is_empty());
        for kind in [Kind::Present, Kind::Plugged, Kind::Unplugged] {
            assert_eq!(policy.decide(&known(), &event(kind, "9:9")), None);
        }
    }

    #[test]
    fn names_the_action_and_the_reason() {
        assert_eq!(Action::Lock.to_string(), "lock");
        assert_eq!(Action::Off.to_string(), "off");
        assert_eq!(Reason::UnknownDevice.to_string(), "unknown device");
        assert_eq!(Reason::CordGone.to_string(), "cord gone");
        assert!(Judgement::Nothing.would().is_none());
        assert!(Judgement::Unjudged.would().is_none());
    }
}
