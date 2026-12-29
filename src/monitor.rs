//! Follows the devices that are plugged in, from notices of the system and from
//! looks at the list now and then.
//!
//! A device is present, gone or unknown. Only a device that two looks, a stated
//! time apart, both do not find is gone. A look that fails, and a device that
//! cannot be read, are never a device that is gone.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant, SystemTime};

use crate::device::Device;
use crate::error::Error;

/// How long after a notice the list is read, so that a device is complete.
pub const DEBOUNCE: Duration = Duration::from_millis(30);
/// How long after a look that did not find a device the next look comes. A device that
/// two looks this far apart both miss is gone.
pub const CONFIRM: Duration = Duration::from_millis(250);
/// How long after a failed look it is tried again.
pub const RETRY: Duration = Duration::from_secs(1);
/// How long a device that cannot be read is given to be set up before it is named.
pub const SETTLE: Duration = Duration::from_millis(1500);
/// A clock that runs this much faster than time that passed awake means a sleep.
pub const JUMP: Duration = Duration::from_secs(3);

/// A device that the system has and that cannot be read completely.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unreadable {
    pub slot: String,
    pub place: String,
    pub vendor: Option<u16>,
    pub product: Option<u16>,
    pub why: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    Read(Device),
    Unread(Unreadable),
}

impl Reading {
    pub fn slot(&self) -> &str {
        match self {
            Self::Read(device) => &device.slot,
            Self::Unread(unreadable) => &unreadable.slot,
        }
    }
}

/// A notice of the system. It says that something changed, and nothing more is trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub added: bool,
    /// Where, and what, when the notice says so.
    pub slot: Option<String>,
    pub vendor: Option<u16>,
    pub product: Option<u16>,
}

/// Where the devices come from. The system gives them, and tests give their own.
pub trait Source {
    /// Everything that the system has, readable or not.
    fn look(&mut self) -> Result<Vec<Reading>, Error>;

    /// The next notice within `timeout`, or none.
    fn wait(&mut self, timeout: Duration) -> Result<Option<Notice>, Error>;

    /// Whether notices still arrive.
    fn notices_alive(&self) -> bool {
        true
    }
}

pub trait Clock {
    /// Time that passed awake since the start.
    fn elapsed(&self) -> Duration;
    /// The clock on the wall. It also runs during a sleep.
    fn wall(&self) -> SystemTime;
}

pub struct SystemClock(Instant);

impl SystemClock {
    pub fn new() -> Self {
        Self(Instant::now())
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }

    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Plugged in when the watching began.
    Present,
    Plugged,
    /// Confirmed by a second look.
    Unplugged,
    /// New, and it cannot be read.
    Unreadable,
    /// A device that could not be read, and is not found any more.
    UnreadableGone,
    /// A device that could not be read, and can now.
    Read,
    /// A notice said that it came, and it was gone before it could be read.
    PluggedGone,
    /// The list cannot be read. Nothing is known until it can.
    Blind,
    Sighted,
    /// Notices do not arrive any more. Only the looks see changes.
    Deaf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// A notice of the system led to the look that showed it.
    Notice,
    /// The look came on its own, and the system had not said so.
    Rescan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    Device(Device),
    Unread(Unreadable),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: Kind,
    pub subject: Subject,
    pub via: Via,
    /// When this program learned of it.
    pub at: SystemTime,
}

impl Event {
    pub fn device(&self) -> Option<&Device> {
        match &self.subject {
            Subject::Device(device) => Some(device),
            _ => None,
        }
    }
}

struct Ghost {
    vendor: u16,
    product: u16,
    since: Duration,
}

/// Whether the same device, by all it states, is in another place now: it was moved, and is
/// not gone.
fn moved(device: &Device, readings: &[Reading]) -> bool {
    readings.iter().any(|reading| match reading {
        Reading::Read(other) => other.identity == device.identity && other.slot != device.slot,
        Reading::Unread(_) => false,
    })
}

pub struct Monitor<S, C> {
    source: S,
    clock: C,
    present: BTreeMap<String, Reading>,
    missing: BTreeMap<String, Duration>,
    changed: BTreeMap<String, Device>,
    unsettled: BTreeMap<String, (Unreadable, Duration)>,
    ghosts: BTreeMap<String, Ghost>,
    queue: VecDeque<Event>,
    rescan: Duration,
    due: Duration,
    via_notice: bool,
    blind_since: Option<Duration>,
    deaf_told: bool,
    last_seen: SystemTime,
    last_elapsed: Duration,
    last_wall: SystemTime,
    woke: Option<Duration>,
}

impl<S: Source, C: Clock> Monitor<S, C> {
    /// Takes the first look. `source` has to be watching already, so that nothing falls
    /// between the look and the notices. A first look that fails is an error.
    pub fn start(mut source: S, clock: C, rescan: Duration) -> Result<(Self, Vec<Reading>), Error> {
        let readings = source.look()?;
        let now = clock.elapsed();
        let present = readings
            .iter()
            .map(|reading| (reading.slot().to_string(), reading.clone()))
            .collect();
        let monitor = Self {
            source,
            present,
            missing: BTreeMap::new(),
            changed: BTreeMap::new(),
            unsettled: BTreeMap::new(),
            ghosts: BTreeMap::new(),
            queue: VecDeque::new(),
            rescan,
            due: now + rescan,
            via_notice: false,
            blind_since: None,
            deaf_told: false,
            last_seen: clock.wall(),
            last_elapsed: now,
            last_wall: clock.wall(),
            woke: None,
            clock,
        };
        Ok((monitor, readings))
    }

    /// The next change, waiting up to `wait` for it. It only fails when the source
    /// itself cannot go on.
    pub fn next(&mut self, wait: Duration) -> Result<Option<Event>, Error> {
        let ends = self.clock.elapsed() + wait;
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Ok(Some(event));
            }
            let now = self.clock.elapsed();
            self.notice_a_sleep(now);
            if now >= self.due {
                self.look(now);
                continue;
            }
            if now >= ends {
                return Ok(None);
            }
            let asked = ends.min(self.due).saturating_sub(now);
            let notice = self.source.wait(asked)?;
            self.notice_a_late_return(now, asked);
            if let Some(notice) = notice {
                self.on_notice(&notice);
            }
            if !self.deaf_told && !self.source.notices_alive() {
                self.deaf_told = true;
                let text = "the system sends no more notices of changes".to_string();
                self.push(Kind::Deaf, Subject::Text(text));
            }
        }
    }

    /// A look at every place, now, for a decision that cannot wait for the next one.
    pub fn recheck(&mut self) -> Result<Vec<Reading>, Error> {
        self.source.look()
    }

    /// The devices that are present now, not the ones that cannot be read.
    pub fn present_devices(&self) -> Vec<Device> {
        self.present
            .values()
            .filter_map(|reading| match reading {
                Reading::Read(device) => Some(device.clone()),
                Reading::Unread(_) => None,
            })
            .collect()
    }

    /// Time that passed awake since the start.
    pub fn elapsed(&self) -> Duration {
        self.clock.elapsed()
    }

    /// The clock on the wall.
    pub fn wall(&self) -> SystemTime {
        self.clock.wall()
    }

    /// When the clock last jumped ahead of the time awake, as after a sleep.
    pub fn last_wake(&self) -> Option<Duration> {
        self.woke
    }

    /// When the list was last read, and since when it cannot be.
    pub fn last_seen(&self) -> (SystemTime, Option<Duration>) {
        (self.last_seen, self.blind_since)
    }

    fn push(&mut self, kind: Kind, subject: Subject) {
        let via = if self.via_notice {
            Via::Notice
        } else {
            Via::Rescan
        };
        let at = self.clock.wall();
        self.queue.push_back(Event {
            kind,
            subject,
            via,
            at,
        });
    }

    /// The running clock may go on in sleep (it does on Windows), so a sleep is also seen when a
    /// wait came back much later than it was asked to. This is the one place for that, for
    /// every system.
    fn notice_a_late_return(&mut self, before: Duration, asked: Duration) {
        let after = self.clock.elapsed();
        if after.saturating_sub(before) > asked + JUMP {
            self.mark_a_jump(after);
        }
    }

    fn mark_a_jump(&mut self, now: Duration) {
        self.due = now;
        self.woke = Some(now);
        self.via_notice = true;
    }

    fn notice_a_sleep(&mut self, now: Duration) {
        let wall = self.clock.wall();
        let jumped = match wall.duration_since(self.last_wall) {
            Ok(passed) => passed > now.saturating_sub(self.last_elapsed) + JUMP,
            Err(back) => back.duration() > JUMP,
        };
        if jumped {
            self.mark_a_jump(now);
        }
        self.last_wall = wall;
        self.last_elapsed = now;
    }

    fn on_notice(&mut self, notice: &Notice) {
        let now = self.clock.elapsed();
        self.via_notice = true;
        self.due = self.due.min(now + DEBOUNCE);
        if let (true, Some(slot), Some(vendor), Some(product)) =
            (notice.added, &notice.slot, notice.vendor, notice.product)
        {
            self.ghosts.insert(
                slot.clone(),
                Ghost {
                    vendor,
                    product,
                    since: now,
                },
            );
        }
    }

    fn look(&mut self, now: Duration) {
        match self.source.look() {
            Err(error) => {
                if self.blind_since.is_none() {
                    self.blind_since = Some(now);
                    self.push(Kind::Blind, Subject::Text(error.to_string()));
                }
                self.due = now + RETRY;
            }
            Ok(readings) => {
                if let Some(since) = self.blind_since.take() {
                    let text = format!("blind for {} s", now.saturating_sub(since).as_secs());
                    self.push(Kind::Sighted, Subject::Text(text));
                }
                self.last_seen = self.clock.wall();
                let again = self.apply(&readings, now);
                if again {
                    self.due = now + CONFIRM;
                } else {
                    self.due = now + self.rescan;
                    self.via_notice = false;
                }
            }
        }
    }

    /// Returns whether another look is needed to be sure.
    fn apply(&mut self, readings: &[Reading], now: Duration) -> bool {
        let mut again = false;
        for reading in readings {
            let slot = reading.slot().to_string();
            self.missing.remove(&slot);
            self.ghosts.remove(&slot);
            again |= self.apply_one(&slot, reading, now);
        }
        again |= self.apply_ghosts(now);
        let absent: Vec<String> = self
            .present
            .keys()
            .chain(self.unsettled.keys())
            .filter(|slot| {
                !readings
                    .iter()
                    .any(|reading| reading.slot() == slot.as_str())
            })
            .cloned()
            .collect();
        for slot in absent {
            match self.missing.get(&slot) {
                Some(first) if now.saturating_sub(*first) >= CONFIRM => {
                    self.missing.remove(&slot);
                    self.changed.remove(&slot);
                    if let Some((unreadable, _)) = self.unsettled.remove(&slot) {
                        self.push(Kind::PluggedGone, Subject::Unread(unreadable));
                    }
                    match self.present.remove(&slot) {
                        Some(Reading::Read(device)) if moved(&device, readings) => {}
                        Some(Reading::Read(device)) => {
                            self.push(Kind::Unplugged, Subject::Device(device));
                        }
                        Some(Reading::Unread(unreadable)) => {
                            self.push(Kind::UnreadableGone, Subject::Unread(unreadable));
                        }
                        None => {}
                    }
                }
                Some(_) => again = true,
                None => {
                    self.missing.insert(slot, now);
                    again = true;
                }
            }
        }
        again
    }

    fn apply_one(&mut self, slot: &str, reading: &Reading, now: Duration) -> bool {
        match (self.present.get(slot).cloned(), reading) {
            (None, Reading::Read(device)) => {
                self.unsettled.remove(slot);
                self.present.insert(slot.into(), reading.clone());
                self.push(Kind::Plugged, Subject::Device(device.clone()));
            }
            (None, Reading::Unread(unreadable)) => {
                let since = self.unsettled.get(slot).map(|(_, since)| *since);
                match since {
                    Some(since) if now.saturating_sub(since) >= SETTLE => {
                        self.unsettled.remove(slot);
                        self.present.insert(slot.into(), reading.clone());
                        self.push(Kind::Unreadable, Subject::Unread(unreadable.clone()));
                    }
                    Some(_) => return true,
                    None => {
                        self.unsettled
                            .insert(slot.into(), (unreadable.clone(), now));
                        return true;
                    }
                }
            }
            (Some(Reading::Read(old)), Reading::Read(new)) => {
                if old.identity == new.identity && old.classes == new.classes {
                    self.changed.remove(slot);
                    self.present.insert(slot.into(), reading.clone());
                } else if self.changed.get(slot).is_some_and(|seen| {
                    seen.identity == new.identity && seen.classes == new.classes
                }) {
                    self.changed.remove(slot);
                    self.present.insert(slot.into(), reading.clone());
                    self.push(Kind::Unplugged, Subject::Device(old));
                    self.push(Kind::Plugged, Subject::Device(new.clone()));
                } else {
                    self.changed.insert(slot.into(), new.clone());
                    return true;
                }
            }
            (Some(Reading::Read(_)), Reading::Unread(_)) => {
                self.changed.remove(slot);
            }
            (Some(Reading::Unread(_)), Reading::Read(device)) => {
                self.present.insert(slot.into(), reading.clone());
                self.push(Kind::Read, Subject::Device(device.clone()));
            }
            (Some(Reading::Unread(_)), Reading::Unread(_)) => {}
        }
        false
    }

    fn apply_ghosts(&mut self, now: Duration) -> bool {
        let mut again = false;
        let slots: Vec<String> = self.ghosts.keys().cloned().collect();
        for slot in slots {
            let Some(ghost) = self.ghosts.get(&slot) else {
                continue;
            };
            if now.saturating_sub(ghost.since) < CONFIRM {
                again = true;
                continue;
            }
            let (vendor, product) = (ghost.vendor, ghost.product);
            self.ghosts.remove(&slot);
            if !self.present.contains_key(&slot) {
                let unreadable = Unreadable {
                    place: slot.clone(),
                    slot,
                    vendor: Some(vendor),
                    product: Some(product),
                    why: "it was gone before it could be read".into(),
                };
                self.push(Kind::PluggedGone, Subject::Unread(unreadable));
            }
        }
        again
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    /// A clock that only moves when the source waits or a test moves it.
    #[derive(Clone)]
    pub(crate) struct FakeClock {
        pub(crate) awake: Rc<Cell<Duration>>,
        pub(crate) asleep: Rc<Cell<Duration>>,
        pub(crate) back: Rc<Cell<Duration>>,
        base: SystemTime,
    }

    impl FakeClock {
        pub(crate) fn new() -> Self {
            Self {
                awake: Rc::new(Cell::new(Duration::ZERO)),
                asleep: Rc::new(Cell::new(Duration::ZERO)),
                back: Rc::new(Cell::new(Duration::ZERO)),
                base: SystemTime::UNIX_EPOCH + Duration::from_hours(500_000),
            }
        }
    }

    impl Clock for FakeClock {
        fn elapsed(&self) -> Duration {
            self.awake.get()
        }

        fn wall(&self) -> SystemTime {
            self.base + self.awake.get() + self.asleep.get() - self.back.get()
        }
    }

    /// A source that plays a script.
    pub(crate) struct Script {
        pub(crate) clock: FakeClock,
        pub(crate) looks: VecDeque<Result<Vec<Reading>, String>>,
        pub(crate) notices: VecDeque<(Duration, Notice)>,
        pub(crate) looked_at: Vec<Duration>,
        pub(crate) alive: bool,
        /// When the computer sleeps, and for how long.
        pub(crate) sleeps: VecDeque<(Duration, Duration)>,
        /// When the clock of the wall is set back, and by how much.
        pub(crate) set_backs: VecDeque<(Duration, Duration)>,
        /// When the computer sleeps on a system where the running clock goes on in sleep: both
        /// clocks go ahead.
        pub(crate) slumbers: VecDeque<(Duration, Duration)>,
        /// What the looks give from a time on. Used before the sequence of looks.
        pub(crate) timeline: Vec<(Duration, Result<Vec<Reading>, String>)>,
    }

    impl Script {
        pub(crate) fn new(clock: &FakeClock, first: Vec<Reading>) -> Self {
            Self {
                clock: clock.clone(),
                looks: VecDeque::from([Ok(first)]),
                notices: VecDeque::new(),
                looked_at: Vec::new(),
                alive: true,
                sleeps: VecDeque::new(),
                set_backs: VecDeque::new(),
                slumbers: VecDeque::new(),
                timeline: Vec::new(),
            }
        }

        /// What the next looks give. The last one is given again and again.
        pub(crate) fn then(mut self, look: Result<Vec<Reading>, String>) -> Self {
            self.looks.push_back(look);
            self
        }
    }

    impl Source for Script {
        fn look(&mut self) -> Result<Vec<Reading>, Error> {
            self.looked_at.push(self.clock.elapsed());
            if !self.timeline.is_empty() {
                let now = self.clock.elapsed();
                let current = self
                    .timeline
                    .iter()
                    .rev()
                    .find(|(from, _)| *from <= now)
                    .map(|(_, look)| look.clone());
                return current
                    .unwrap_or_else(|| self.looks.front().cloned().unwrap_or(Ok(vec![])))
                    .map_err(Error::List);
            }
            let next = if self.looks.len() > 1 {
                self.looks.pop_front()
            } else {
                self.looks.front().cloned()
            };
            next.unwrap_or(Ok(vec![])).map_err(Error::List)
        }

        fn wait(&mut self, timeout: Duration) -> Result<Option<Notice>, Error> {
            let now = self.clock.elapsed();
            if let Some((at, length)) = self.sleeps.front().copied()
                && at <= now + timeout
            {
                self.clock.awake.set(now.max(at));
                self.clock.asleep.set(self.clock.asleep.get() + length);
                self.sleeps.pop_front();
                return Ok(None);
            }
            if let Some((at, length)) = self.slumbers.front().copied()
                && at <= now + timeout
            {
                self.clock.awake.set(now.max(at) + length);
                self.slumbers.pop_front();
                return Ok(None);
            }
            if let Some((at, by)) = self.set_backs.front().copied()
                && at <= now + timeout
            {
                self.clock.awake.set(now.max(at));
                self.clock.back.set(self.clock.back.get() + by);
                self.set_backs.pop_front();
                return Ok(None);
            }
            if let Some((at, _)) = self.notices.front()
                && *at <= now + timeout
            {
                self.clock.awake.set(now.max(*at));
                return Ok(self.notices.pop_front().map(|(_, notice)| notice));
            }
            self.clock.awake.set(now + timeout);
            Ok(None)
        }

        fn notices_alive(&self) -> bool {
            self.alive
        }
    }

    pub(crate) fn read(slot: &str, spec: &str) -> Reading {
        Reading::Read(crate::device::tests::device(slot, spec))
    }

    pub(crate) fn unread(slot: &str) -> Reading {
        Reading::Unread(Unreadable {
            slot: slot.into(),
            place: format!("place {slot}"),
            vendor: Some(1),
            product: Some(2),
            why: "no serial number".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeClock, Script, read, unread};
    use super::*;

    const TEN: Duration = Duration::from_secs(10);

    fn run(
        clock: &FakeClock,
        source: Script,
        seconds: u64,
    ) -> (Vec<(Duration, Kind, String)>, Script) {
        let (mut monitor, _) = Monitor::start(source, clock.clone(), TEN).unwrap();
        let mut seen = Vec::new();
        let end = Duration::from_secs(seconds);
        while clock.elapsed() < end {
            while let Some(event) = monitor.next(end.saturating_sub(clock.elapsed())).unwrap() {
                let name = match &event.subject {
                    Subject::Device(device) => device.slot.clone(),
                    Subject::Unread(unreadable) => unreadable.slot.clone(),
                    Subject::Text(text) => text.clone(),
                };
                seen.push((clock.elapsed(), event.kind, name));
            }
        }
        (seen, monitor.source)
    }

    fn at(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    fn added(slot: &str) -> Notice {
        Notice {
            added: true,
            slot: Some(slot.into()),
            vendor: Some(9),
            product: Some(9),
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

    #[test]
    fn a_plug_is_seen_after_the_debounce() {
        let clock = FakeClock::new();
        let mut source = Script::new(&clock, vec![]).then(Ok(vec![read("a", "1:2")]));
        source.notices.push_back((at(1000), added("a")));
        let (seen, _) = run(&clock, source, 5);
        assert_eq!(seen, [(at(1030), Kind::Plugged, "a".to_string())]);
    }

    #[test]
    fn a_device_that_was_there_at_the_start_is_not_a_plug() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2")]);
        let (seen, _) = run(&clock, source, 25);
        assert_eq!(seen, []);
    }

    #[test]
    fn gone_needs_a_second_look_a_stated_time_after_the_first() {
        let clock = FakeClock::new();
        let mut source = Script::new(&clock, vec![read("a", "1:2")]).then(Ok(vec![]));
        source.notices.push_back((at(1000), removed()));
        let (seen, source) = run(&clock, source, 5);
        assert_eq!(
            seen,
            [(at(1030) + CONFIRM, Kind::Unplugged, "a".to_string())]
        );
        assert_eq!(source.looked_at[1..], [at(1030), at(1030) + CONFIRM]);
    }

    #[test]
    fn a_notice_in_between_does_not_shorten_the_time_that_two_looks_must_be_apart() {
        let clock = FakeClock::new();
        let mut source = Script::new(&clock, vec![read("a", "1:2")]).then(Ok(vec![]));
        source.notices.push_back((at(1000), removed()));
        source.notices.push_back((at(1100), removed()));
        let (seen, source) = run(&clock, source, 5);
        assert_eq!(
            seen,
            [(at(1130) + CONFIRM, Kind::Unplugged, "a".to_string())]
        );
        assert!(
            source.looked_at.contains(&at(1130)),
            "{:?}",
            source.looked_at
        );
    }

    #[test]
    fn a_device_that_moves_to_another_place_is_not_gone() {
        let clock = FakeClock::new();
        let source =
            Script::new(&clock, vec![read("a", "1:2#k")]).then(Ok(vec![read("b", "1:2#k")]));
        let (seen, _) = run(&clock, source, 60);
        let kinds: Vec<(Kind, String)> = seen
            .iter()
            .map(|event| (event.1, event.2.clone()))
            .collect();
        assert_eq!(kinds, [(Kind::Plugged, "b".to_string())]);
    }

    #[test]
    fn a_sleep_is_seen_when_the_running_clock_goes_on_in_sleep_too() {
        let clock = FakeClock::new();
        let mut source = Script::new(&clock, vec![read("a", "1:2#k")]);
        source
            .slumbers
            .push_back((Duration::from_secs(5), Duration::from_secs(3600)));
        let (mut monitor, _) = Monitor::start(source, clock.clone(), TEN).unwrap();
        assert_eq!(monitor.last_wake(), None);
        while clock.elapsed() < Duration::from_secs(4000) && monitor.last_wake().is_none() {
            let _ = monitor.next(Duration::from_secs(1)).unwrap();
        }
        assert!(monitor.last_wake().is_some(), "both clocks went ahead");
    }

    #[test]
    fn a_half_reading_between_two_looks_forgets_that_a_place_changed() {
        let clock = FakeClock::new();
        let mut source = Script::new(&clock, vec![read("a", "1:2#k")]);
        let secs = Duration::from_secs;
        source.timeline = vec![
            (secs(0), Ok(vec![read("a", "1:2#k")])),
            (secs(5), Ok(vec![read("a", "1:2#x")])),
            (at(10_100), Ok(vec![unread("a")])),
            (secs(15), Ok(vec![read("a", "1:2#x")])),
        ];
        let (seen, _) = run(&clock, source, 60);
        let times: Vec<Duration> = seen.iter().map(|event| event.0).collect();
        assert_eq!(
            times,
            [secs(20) + CONFIRM * 2, secs(20) + CONFIRM * 2],
            "{seen:?}"
        );
    }

    #[test]
    fn a_device_that_is_gone_while_another_one_looks_like_it_only_in_part_is_gone() {
        let clock = FakeClock::new();
        let source =
            Script::new(&clock, vec![read("a", "1:2#k")]).then(Ok(vec![read("b", "1:2#other")]));
        let (seen, _) = run(&clock, source, 60);
        let kinds: Vec<Kind> = seen.iter().map(|event| event.1).collect();
        assert_eq!(kinds, [Kind::Plugged, Kind::Unplugged]);
    }

    #[test]
    fn a_new_look_can_be_asked_for_at_any_time() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2")])
            .then(Ok(vec![read("a", "1:2"), read("b", "3:4")]));
        let (mut monitor, _) = Monitor::start(source, clock, Duration::from_secs(3600)).unwrap();
        assert_eq!(monitor.recheck().unwrap().len(), 2);
    }

    #[test]
    fn one_look_that_misses_a_device_is_no_unplug() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2")])
            .then(Ok(vec![]))
            .then(Ok(vec![read("a", "1:2")]));
        let (seen, source) = run(&clock, source, 60);
        assert_eq!(seen, []);
        assert!(source.looked_at.len() > 3);
    }

    #[test]
    fn a_device_that_cannot_be_read_is_never_gone() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2")]).then(Ok(vec![unread("a")]));
        let (seen, _) = run(&clock, source, 60);
        assert_eq!(seen, []);
    }

    #[test]
    fn a_device_that_cannot_be_read_is_named_when_it_is_new_and_when_it_can_be_read() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![])
            .then(Ok(vec![unread("a")]))
            .then(Ok(vec![unread("a")]))
            .then(Ok(vec![unread("a")]))
            .then(Ok(vec![unread("a")]))
            .then(Ok(vec![unread("a")]))
            .then(Ok(vec![unread("a")]))
            .then(Ok(vec![unread("a")]))
            .then(Ok(vec![read("a", "1:2")]));
        let (seen, _) = run(&clock, source, 35);
        let kinds: Vec<Kind> = seen.iter().map(|event| event.1).collect();
        assert_eq!(kinds, [Kind::Unreadable, Kind::Read]);
        assert!(seen[0].0 >= TEN + SETTLE, "{:?}", seen[0].0);
    }

    #[test]
    fn a_device_that_is_read_within_the_settling_time_is_a_plain_plug() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![])
            .then(Ok(vec![unread("a")]))
            .then(Ok(vec![read("a", "1:2")]));
        let (seen, _) = run(&clock, source, 15);
        let kinds: Vec<Kind> = seen.iter().map(|event| event.1).collect();
        assert_eq!(kinds, [Kind::Plugged]);
    }

    #[test]
    fn a_device_that_is_unreadable_and_gone_before_it_settles_is_named_as_gone_before_read() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![])
            .then(Ok(vec![unread("a")]))
            .then(Ok(vec![]));
        let (seen, _) = run(&clock, source, 15);
        let kinds: Vec<Kind> = seen.iter().map(|event| event.1).collect();
        assert_eq!(kinds, [Kind::PluggedGone]);
    }

    #[test]
    fn an_unreadable_device_that_goes_is_named_as_gone_after_two_looks() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![unread("a")]).then(Ok(vec![]));
        let (seen, _) = run(&clock, source, 25);
        let kinds: Vec<Kind> = seen.iter().map(|event| event.1).collect();
        assert_eq!(kinds, [Kind::UnreadableGone]);
    }

    #[test]
    fn a_failed_look_is_named_once_tried_again_and_never_counts_as_gone() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2")])
            .then(Err("sysfs is away".into()))
            .then(Err("sysfs is away".into()))
            .then(Err("sysfs is away".into()))
            .then(Ok(vec![read("a", "1:2")]));
        let (seen, source) = run(&clock, source, 60);
        let kinds: Vec<Kind> = seen.iter().map(|event| event.1).collect();
        assert_eq!(kinds, [Kind::Blind, Kind::Sighted]);
        assert_eq!(
            seen[0].2,
            "cannot read the list of USB devices: sysfs is away"
        );
        assert_eq!(source.looked_at[1..4], [at(10_000), at(11_000), at(12_000)]);
    }

    #[test]
    fn a_device_that_is_missing_when_the_list_comes_back_needs_two_looks_after_it() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2")])
            .then(Err("away".into()))
            .then(Ok(vec![]));
        let (seen, _) = run(&clock, source, 40);
        let kinds: Vec<(Kind, Duration)> = seen.iter().map(|event| (event.1, event.0)).collect();
        assert_eq!(kinds[0].0, Kind::Blind);
        assert_eq!(kinds[1].0, Kind::Sighted);
        assert_eq!(kinds[2].0, Kind::Unplugged);
        assert!(kinds[2].1 >= kinds[1].1 + CONFIRM);
    }

    #[test]
    fn another_identity_in_the_same_slot_counts_after_it_is_read_twice() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2#k")])
            .then(Ok(vec![read("a", "1:2")]))
            .then(Ok(vec![read("a", "1:2#k")]));
        let (seen, _) = run(&clock, source, 60);
        assert_eq!(seen, []);
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2#k")]).then(Ok(vec![read("a", "3:4")]));
        let (seen, _) = run(&clock, source, 60);
        let kinds: Vec<Kind> = seen.iter().map(|event| event.1).collect();
        assert_eq!(kinds, [Kind::Unplugged, Kind::Plugged]);
        assert_eq!(seen[0].0, TEN + CONFIRM);
    }

    #[test]
    fn a_device_that_came_and_went_before_it_was_read_is_named() {
        let clock = FakeClock::new();
        let mut source = Script::new(&clock, vec![]);
        source.notices.push_back((at(1000), added("b")));
        let (seen, _) = run(&clock, source, 5);
        assert_eq!(
            seen,
            [(at(1030) + CONFIRM, Kind::PluggedGone, "b".to_string())]
        );
    }

    #[test]
    fn a_noticed_device_that_is_there_is_no_ghost() {
        let clock = FakeClock::new();
        let mut source = Script::new(&clock, vec![]).then(Ok(vec![read("b", "1:2")]));
        source.notices.push_back((at(1000), added("b")));
        let (seen, _) = run(&clock, source, 5);
        let kinds: Vec<Kind> = seen.iter().map(|event| event.1).collect();
        assert_eq!(kinds, [Kind::Plugged]);
    }

    #[test]
    fn the_looks_come_at_the_interval_every_time() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2")]);
        let (_, source) = run(&clock, source, 45);
        assert_eq!(source.looked_at[1..], [TEN, TEN * 2, TEN * 3, TEN * 4]);
    }

    #[test]
    fn a_jump_of_the_wall_clock_is_a_sleep_and_gives_a_look_at_once() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2")])
            .then(Ok(vec![read("a", "1:2"), read("b", "3:4")]));
        let (mut monitor, _) =
            Monitor::start(source, clock.clone(), Duration::from_secs(3600)).unwrap();
        assert!(monitor.next(Duration::from_secs(1)).unwrap().is_none());
        assert_eq!(monitor.last_wake(), None);
        clock.asleep.set(Duration::from_secs(600));
        let event = monitor.next(Duration::from_secs(1)).unwrap().unwrap();
        assert_eq!(event.kind, Kind::Plugged);
        assert_eq!(event.via, Via::Notice);
        assert!(monitor.last_wake().is_some());
    }

    #[test]
    fn a_change_that_no_notice_announced_is_said_so() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![]).then(Ok(vec![read("a", "1:2")]));
        let (mut monitor, _) = Monitor::start(source, clock.clone(), TEN).unwrap();
        let event = monitor.next(Duration::from_secs(30)).unwrap().unwrap();
        assert_eq!(event.via, Via::Rescan);
    }

    #[test]
    fn notices_that_stop_are_named_once() {
        let clock = FakeClock::new();
        let mut source = Script::new(&clock, vec![]);
        source.alive = false;
        let (seen, _) = run(&clock, source, 25);
        let kinds: Vec<Kind> = seen.iter().map(|event| event.1).collect();
        assert_eq!(kinds, [Kind::Deaf]);
    }

    #[test]
    fn a_first_look_that_fails_is_an_error() {
        struct Blind;
        impl Source for Blind {
            fn look(&mut self) -> Result<Vec<Reading>, Error> {
                Err(Error::List("blind".into()))
            }
            fn wait(&mut self, _: Duration) -> Result<Option<Notice>, Error> {
                Ok(None)
            }
        }
        assert!(Monitor::start(Blind, SystemClock::new(), TEN).is_err());
    }

    #[test]
    fn tells_the_present_devices_and_when_it_last_looked() {
        let clock = FakeClock::new();
        let source = Script::new(&clock, vec![read("a", "1:2"), unread("b")]);
        let (mut monitor, readings) = Monitor::start(source, clock.clone(), TEN).unwrap();
        assert_eq!(readings.len(), 2);
        assert_eq!(monitor.present_devices().len(), 1);
        assert!(monitor.next(Duration::from_secs(11)).unwrap().is_none());
        assert_eq!(monitor.last_seen().1, None);
        assert_eq!(monitor.elapsed(), Duration::from_secs(11));
    }

    #[test]
    fn the_system_clock_runs() {
        let clock = SystemClock::default();
        assert!(clock.wall() > SystemTime::UNIX_EPOCH);
        assert!(clock.elapsed() < Duration::from_secs(60));
    }
}
