//! Follows the devices that are plugged in, from notices of the system and from
//! a new look at the list now and then.

use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime};

use crate::device::Device;
use crate::error::Error;

/// A change that the system reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Plugged(Device),
    Unplugged(Device),
}

/// Where the devices come from. The system gives them, and tests give their own.
pub trait Source {
    /// The devices that are plugged in now.
    fn snapshot(&mut self) -> Result<Vec<Device>, Error>;

    /// The next change within `timeout`, or none when nothing happened.
    fn next(&mut self, timeout: Duration) -> Result<Option<Change>, Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Plugged in when the watching began.
    Present,
    Plugged,
    Unplugged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// The system said so.
    Notice,
    /// The system did not say so, and the list showed it.
    Rescan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: Kind,
    pub device: Device,
    pub via: Via,
    /// When this program learned of it.
    pub at: SystemTime,
}

pub struct Monitor<S> {
    source: S,
    present: BTreeMap<String, Device>,
    queue: VecDeque<Event>,
    rescan: Duration,
    next_rescan: Instant,
}

impl<S: Source> Monitor<S> {
    /// Takes the list of devices that are plugged in. `source` has to be
    /// watching already, so that nothing falls between the list and the notices.
    pub fn start(mut source: S, rescan: Duration) -> Result<(Self, Vec<Device>), Error> {
        let devices = source.snapshot()?;
        let present = devices
            .iter()
            .map(|device| (device.slot.clone(), device.clone()))
            .collect();
        let monitor = Self {
            source,
            present,
            queue: VecDeque::new(),
            rescan,
            next_rescan: Instant::now() + rescan,
        };
        Ok((monitor, devices))
    }

    /// The next change, waiting up to `wait` for it.
    pub fn next(&mut self, wait: Duration) -> Result<Option<Event>, Error> {
        let ends = Instant::now() + wait;
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Ok(Some(event));
            }
            if Instant::now() >= self.next_rescan {
                self.rescan()?;
                self.next_rescan = Instant::now() + self.rescan;
                if !self.queue.is_empty() {
                    continue;
                }
            }
            let until = ends
                .min(self.next_rescan)
                .saturating_duration_since(Instant::now());
            match self.source.next(until)? {
                Some(change) => self.apply(change, Via::Notice),
                None if Instant::now() >= ends => return Ok(None),
                None => {}
            }
        }
    }

    pub fn present(&self) -> impl Iterator<Item = &Device> {
        self.present.values()
    }

    fn apply(&mut self, change: Change, via: Via) {
        let at = SystemTime::now();
        match change {
            Change::Plugged(device) => self.plug(device, via, at),
            Change::Unplugged(device) => {
                if let Some(device) = self.present.remove(&device.slot) {
                    self.queue_event(Kind::Unplugged, device, via, at);
                }
            }
        }
    }

    fn plug(&mut self, device: Device, via: Via, at: SystemTime) {
        match self.present.get(&device.slot) {
            Some(known) if known.identity == device.identity => return,
            Some(_) => {
                if let Some(gone) = self.present.remove(&device.slot) {
                    self.queue_event(Kind::Unplugged, gone, via, at);
                }
            }
            None => {}
        }
        self.present.insert(device.slot.clone(), device.clone());
        self.queue_event(Kind::Plugged, device, via, at);
    }

    fn queue_event(&mut self, kind: Kind, device: Device, via: Via, at: SystemTime) {
        self.queue.push_back(Event {
            kind,
            device,
            via,
            at,
        });
    }

    fn rescan(&mut self) -> Result<(), Error> {
        let now = SystemTime::now();
        let seen = self.source.snapshot()?;
        let slots: Vec<&str> = seen.iter().map(|device| device.slot.as_str()).collect();
        let gone: Vec<Device> = self
            .present
            .values()
            .filter(|device| !slots.contains(&device.slot.as_str()))
            .cloned()
            .collect();
        for device in gone {
            self.apply(Change::Unplugged(device), Via::Rescan);
        }
        for device in seen {
            self.plug(device, Via::Rescan, now);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// A source that plays a script and then ends.
    pub(crate) struct Script {
        pub(crate) lists: VecDeque<Vec<Device>>,
        pub(crate) changes: VecDeque<Change>,
    }

    impl Script {
        pub(crate) fn new(list: Vec<Device>, changes: Vec<Change>) -> Self {
            Self {
                lists: VecDeque::from([list]),
                changes: changes.into(),
            }
        }
    }

    impl Source for Script {
        fn snapshot(&mut self) -> Result<Vec<Device>, Error> {
            if self.lists.len() > 1 {
                Ok(self.lists.pop_front().unwrap_or_default())
            } else {
                Ok(self.lists.front().cloned().unwrap_or_default())
            }
        }

        fn next(&mut self, _timeout: Duration) -> Result<Option<Change>, Error> {
            self.changes
                .pop_front()
                .map(Some)
                .ok_or_else(|| Error::Ended("the script is over".into()))
        }
    }

    pub(crate) fn device(slot: &str, identity: &str) -> Device {
        Device {
            slot: slot.into(),
            place: format!("place {slot}"),
            identity: identity.parse().unwrap(),
            manufacturer: None,
            name: None,
            class: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Script, device};
    use super::*;

    const FAR: Duration = Duration::from_secs(3600);

    fn kinds(monitor: &mut Monitor<Script>) -> Vec<(Kind, String, Via)> {
        let mut seen = Vec::new();
        while let Ok(Some(event)) = monitor.next(Duration::ZERO) {
            seen.push((event.kind, event.device.slot, event.via));
        }
        seen
    }

    #[test]
    fn reports_a_plug_and_an_unplug() {
        let mouse = device("a", "1:2");
        let script = Script::new(
            vec![],
            vec![Change::Plugged(mouse.clone()), Change::Unplugged(mouse)],
        );
        let (mut monitor, now) = Monitor::start(script, FAR).unwrap();
        assert_eq!(now.len(), 0);
        assert_eq!(
            kinds(&mut monitor),
            [
                (Kind::Plugged, "a".to_string(), Via::Notice),
                (Kind::Unplugged, "a".to_string(), Via::Notice)
            ]
        );
        assert_eq!(monitor.present().count(), 0);
    }

    #[test]
    fn a_device_that_was_there_at_the_start_is_not_a_plug() {
        let mouse = device("a", "1:2");
        let script = Script::new(vec![mouse.clone()], vec![Change::Plugged(mouse)]);
        let (mut monitor, now) = Monitor::start(script, FAR).unwrap();
        assert_eq!(now.len(), 1);
        assert_eq!(kinds(&mut monitor), []);
        assert_eq!(monitor.present().count(), 1);
    }

    #[test]
    fn an_unplug_of_a_device_never_seen_is_ignored() {
        let script = Script::new(vec![], vec![Change::Unplugged(device("a", "1:2"))]);
        let (mut monitor, _) = Monitor::start(script, FAR).unwrap();
        assert_eq!(kinds(&mut monitor), []);
    }

    #[test]
    fn another_device_in_the_same_slot_is_an_unplug_and_a_plug() {
        let script = Script::new(
            vec![device("a", "1:2")],
            vec![Change::Plugged(device("a", "3:4"))],
        );
        let (mut monitor, _) = Monitor::start(script, FAR).unwrap();
        assert_eq!(
            kinds(&mut monitor),
            [
                (Kind::Unplugged, "a".to_string(), Via::Notice),
                (Kind::Plugged, "a".to_string(), Via::Notice)
            ]
        );
    }

    #[test]
    fn a_new_look_finds_what_the_system_did_not_say() {
        let mut script = Script::new(vec![device("a", "1:2"), device("b", "3:4")], vec![]);
        script
            .lists
            .push_back(vec![device("b", "3:4"), device("c", "5:6")]);
        let (mut monitor, _) = Monitor::start(script, Duration::ZERO).unwrap();
        assert_eq!(
            kinds(&mut monitor),
            [
                (Kind::Unplugged, "a".to_string(), Via::Rescan),
                (Kind::Plugged, "c".to_string(), Via::Rescan)
            ]
        );
    }

    #[test]
    fn a_new_look_does_not_repeat_what_the_system_said() {
        let mouse = device("a", "1:2");
        let mut script = Script::new(vec![], vec![Change::Plugged(mouse.clone())]);
        script.lists.push_back(vec![mouse]);
        let (mut monitor, _) = Monitor::start(script, FAR).unwrap();
        assert_eq!(kinds(&mut monitor).len(), 1);
        monitor.next_rescan = Instant::now();
        assert_eq!(kinds(&mut monitor), []);
    }

    #[test]
    fn a_look_that_fails_is_an_error() {
        struct Blind;
        impl Source for Blind {
            fn snapshot(&mut self) -> Result<Vec<Device>, Error> {
                Err(Error::List("blind".into()))
            }
            fn next(&mut self, _: Duration) -> Result<Option<Change>, Error> {
                Ok(None)
            }
        }
        assert!(Monitor::start(Blind, FAR).is_err());
    }

    #[test]
    fn the_end_of_the_changes_is_an_error() {
        let (mut monitor, _) = Monitor::start(Script::new(vec![], vec![]), FAR).unwrap();
        assert!(matches!(
            monitor.next(Duration::from_millis(1)),
            Err(Error::Ended(_))
        ));
    }
}
