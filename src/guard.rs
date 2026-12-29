//! What the guard is doing, as a state machine that is written down in `docs/brief.md` and
//! tested as a table.
//!
//! - **guarding**: it watches and nothing has called for an action.
//! - **triggered**: something called for an action. It locked, or is trying to. Nothing that
//!   happens in between, another device or a wait, makes it forget. It is over when the lock
//!   is confirmed and no switch off waits.
//! - **paused**: for a stated time nothing is done. A pause does not forget a trigger.
//! - **not guarding**: there is nothing to guard yet: no rule that can fire.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crate::device::Identity;
use crate::policy::Reason;

/// How long after a lock that did not work the next try comes, for the first tries.
pub const RETRY_LOCK: Duration = Duration::from_secs(3);
/// How many times a lock is sent, 3 s apart, when the system does not confirm it. After
/// those it is not sent again.
pub const FAST_TRIES: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    NotGuarding,
    Guarding,
    Triggered,
    Paused,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Self::NotGuarding => "not guarding",
            Self::Guarding => "guarding",
            Self::Triggered => "triggered",
            Self::Paused => "paused",
        }
    }
}

/// What a reason is about: a cord, or a place with a stranger in it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Cord(Identity),
    Place(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    reason: Reason,
    /// When switching off is due, if it waits.
    off_due: Option<Duration>,
    /// What called for it is over (the stranger is gone). It stays until it can be forgotten.
    over: bool,
}

/// What the guard asks the program to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Lock now.
    Lock,
    /// The time to switch off has come for this one. Look once more at every place, and
    /// the settings, and then do it or not.
    CheckThenOff(Key),
}

#[derive(Clone, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is a fact of its own")]
pub struct Guard {
    reasons: BTreeMap<Key, Entry>,
    locked: bool,
    paused: bool,
    cords: Vec<Identity>,
    armed: BTreeSet<Identity>,
    unknown_rule: bool,
    next_lock: Option<Duration>,
    tries: u32,
    blind: bool,
}

impl Guard {
    /// `cords` are the devices that are worn, and `unknown_rule` whether a stranger calls for
    /// an action. A cord is armed when it has been seen plugged in.
    pub fn new(cords: Vec<Identity>, unknown_rule: bool) -> Self {
        Self {
            reasons: BTreeMap::new(),
            locked: false,
            paused: false,
            cords,
            armed: BTreeSet::new(),
            unknown_rule,
            next_lock: None,
            tries: 0,
            blind: false,
        }
    }

    pub fn phase(&self) -> Phase {
        let away = self.cords.iter().any(|cord| !self.armed.contains(cord));
        if !self.paused && !self.reasons.is_empty() {
            Phase::Triggered
        } else if self.blind || away || (!self.unknown_rule && self.armed.is_empty()) {
            Phase::NotGuarding
        } else if self.paused {
            Phase::Paused
        } else {
            Phase::Guarding
        }
    }

    /// Each cord, and whether it is armed: it was seen and has not gone since.
    pub fn cords(&self) -> Vec<(Identity, bool)> {
        self.cords
            .iter()
            .map(|cord| (cord.clone(), self.armed.contains(cord)))
            .collect()
    }

    /// The cord was seen plugged in. A cord that comes back also ends its own reason.
    pub fn arm(&mut self, cord: &Identity) {
        if self.cords.contains(cord) {
            self.armed.insert(cord.clone());
            if self.reasons.remove(&Key::Cord(cord.clone())).is_some() && self.reasons.is_empty() {
                self.next_lock = None;
                self.tries = 0;
            }
        }
    }

    /// A cord was seen going: it is not armed any more, in whatever phase.
    pub fn cord_left(&mut self, cord: &Identity) {
        self.armed.remove(cord);
    }

    /// Whether no device can be read at the moment.
    pub fn set_blind(&mut self, blind: bool) {
        self.blind = blind;
    }

    /// Whether the lock is not confirmed after the tries that were made.
    pub fn lock_unconfirmed(&self) -> bool {
        !self.locked && !self.reasons.is_empty() && self.tries >= FAST_TRIES
    }

    /// Whether this device is one of the cords.
    pub fn is_cord(&self, device: &Identity) -> bool {
        self.cords.contains(device)
    }

    /// The tries of the lock that did not work since the last trigger.
    pub fn tries(&self) -> u32 {
        self.tries
    }

    /// What waits for switching off is over, and what called for it stays called for.
    /// Whether anything waited.
    pub fn cancel_offs(&mut self) -> bool {
        let mut any = false;
        for entry in self.reasons.values_mut() {
            any |= entry.off_due.take().is_some();
        }
        self.clean();
        any
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// When the switch off that waits is due, the first of them.
    pub fn off_due(&self) -> Option<Duration> {
        self.reasons
            .values()
            .filter_map(|entry| entry.off_due)
            .min()
    }

    /// Something calls for an action. It locks at once, always. When `off_after` is given the
    /// switch off waits that long from `now`, and the lock comes first. While paused nothing
    /// is done and nothing is remembered.
    pub fn trigger(
        &mut self,
        key: Key,
        reason: Reason,
        off_after: Option<Duration>,
        now: Duration,
    ) -> Vec<Effect> {
        if self.paused {
            return Vec::new();
        }
        if let Key::Cord(cord) = &key {
            self.armed.remove(cord);
        }
        let due = off_after.map(|after| now + after);
        let entry = self.reasons.entry(key).or_insert(Entry {
            reason,
            off_due: None,
            over: false,
        });
        entry.reason = reason;
        entry.over = false;
        entry.off_due = match (entry.off_due, due) {
            (Some(old), Some(new)) => Some(old.min(new)),
            (old, new) => old.or(new),
        };
        self.locked = false;
        self.next_lock = None;
        self.tries = 0;
        vec![Effect::Lock]
    }

    /// What called for it is over. Only this reason loses its switch off. The lock that was
    /// asked for stays asked for.
    pub fn resolve(&mut self, key: &Key) {
        if let Some(entry) = self.reasons.get_mut(key) {
            entry.off_due = None;
            entry.over = true;
        }
        self.clean();
    }

    /// The result of a lock.
    pub fn lock_result(&mut self, worked: bool, now: Duration) {
        self.locked = worked;
        if worked {
            self.tries = 0;
            self.next_lock = None;
        } else {
            self.tries += 1;
            self.next_lock = (self.tries < FAST_TRIES).then(|| now + RETRY_LOCK);
        }
        self.clean();
    }

    /// A switch off was done, or was decided against for good.
    pub fn off_over(&mut self, key: &Key) {
        self.resolve(key);
    }

    pub fn pause(&mut self, on: bool, now: Duration) {
        self.paused = on;
        if on {
            for entry in self.reasons.values_mut() {
                entry.off_due = None;
            }
            self.next_lock = None;
            self.clean();
        } else if !self.locked && !self.reasons.is_empty() && self.tries < FAST_TRIES {
            self.next_lock = Some(now);
        }
    }

    /// What is due at `now`.
    pub fn due(&mut self, now: Duration) -> Vec<Effect> {
        if self.paused {
            return Vec::new();
        }
        let mut effects = Vec::new();
        if !self.locked && !self.reasons.is_empty() && self.next_lock.is_some_and(|at| now >= at) {
            self.next_lock = None;
            effects.push(Effect::Lock);
        }
        for (key, entry) in &self.reasons {
            if entry.off_due.is_some_and(|due| now >= due) {
                effects.push(Effect::CheckThenOff(key.clone()));
            }
        }
        effects
    }

    /// Delays the check for a reason, as when the places cannot be looked at.
    pub fn later(&mut self, key: &Key, at: Duration) {
        if let Some(entry) = self.reasons.get_mut(key) {
            entry.off_due = Some(at);
        }
    }

    /// Reasons that are over are forgotten only when the lock is confirmed.
    fn clean(&mut self) {
        if self.locked {
            self.reasons.retain(|_, entry| entry.off_due.is_some());
        } else if self.tries >= FAST_TRIES {
            self.reasons
                .retain(|_, entry| entry.off_due.is_some() || !entry.over);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::tests::identity;

    const T0: Duration = Duration::from_secs(1000);
    const WAIT: Duration = Duration::from_secs(10);

    fn cord() -> Identity {
        identity("5:6#cord")
    }

    fn guard() -> Guard {
        let mut guard = Guard::new(vec![cord()], true);
        guard.arm(&cord());
        guard
    }

    fn stranger(slot: &str) -> Key {
        Key::Place(slot.into())
    }

    #[derive(Clone, Debug)]
    enum Input {
        Cord(bool),
        Stranger(&'static str, bool),
        Pause(bool),
        LockWorked,
        LockFailed,
        Resolve(&'static str),
        CordBack,
        Wait(u64),
    }

    /// Plays inputs and returns the phase and the effects after each.
    fn play(mut guard: Guard, inputs: &[Input]) -> Vec<(Phase, Vec<Effect>)> {
        let mut now = T0;
        let mut out = Vec::new();
        for input in inputs {
            let effects = match input {
                Input::Cord(off) => guard.trigger(
                    Key::Cord(cord()),
                    Reason::CordGone,
                    off.then_some(WAIT),
                    now,
                ),
                Input::Stranger(slot, off) => guard.trigger(
                    stranger(slot),
                    Reason::UnknownDevice,
                    off.then_some(WAIT),
                    now,
                ),
                Input::Pause(on) => {
                    guard.pause(*on, now);
                    Vec::new()
                }
                Input::LockWorked => {
                    guard.lock_result(true, now);
                    Vec::new()
                }
                Input::LockFailed => {
                    guard.lock_result(false, now);
                    Vec::new()
                }
                Input::Resolve(slot) => {
                    guard.resolve(&stranger(slot));
                    Vec::new()
                }
                Input::CordBack => {
                    guard.arm(&cord());
                    Vec::new()
                }
                Input::Wait(seconds) => {
                    now += Duration::from_secs(*seconds);
                    guard.due(now)
                }
            };
            out.push((guard.phase(), effects));
        }
        out
    }

    fn phases(rows: &[(Phase, Vec<Effect>)]) -> Vec<Phase> {
        rows.iter().map(|row| row.0).collect()
    }

    use Phase::{Guarding, NotGuarding, Paused, Triggered};

    #[test]
    fn a_guard_with_nothing_that_can_fire_is_not_guarding() {
        assert_eq!(Guard::new(vec![cord()], false).phase(), NotGuarding);
        assert_eq!(Guard::new(vec![], true).phase(), Guarding);
        assert_eq!(guard().phase(), Guarding);
        assert_eq!(Guard::new(vec![], false).phase(), NotGuarding);
    }

    #[test]
    fn a_cord_is_armed_when_it_is_seen_and_not_before() {
        let mut guard = Guard::new(vec![cord()], false);
        assert_eq!(guard.cords(), [(cord(), false)]);
        guard.arm(&identity("9:9#other"));
        assert_eq!(guard.phase(), NotGuarding);
        guard.arm(&cord());
        assert_eq!(guard.cords(), [(cord(), true)]);
        assert_eq!(guard.phase(), Guarding);
    }

    #[test]
    fn a_trigger_locks_at_once_always_and_off_waits() {
        let rows = play(
            guard(),
            &[Input::Cord(true), Input::Wait(9), Input::Wait(1)],
        );
        assert_eq!(rows[0], (Triggered, vec![Effect::Lock]));
        assert_eq!(
            rows[1],
            (
                Triggered,
                vec![Effect::Lock].into_iter().filter(|_| false).collect()
            )
        );
        assert_eq!(
            rows[2],
            (Triggered, vec![Effect::CheckThenOff(Key::Cord(cord()))])
        );
        let lock_only = play(guard(), &[Input::Cord(false)]);
        assert_eq!(lock_only[0].1, [Effect::Lock]);
    }

    #[test]
    fn once_triggered_it_stays_triggered_until_the_lock_worked() {
        let rows = play(
            guard(),
            &[
                Input::Cord(false),
                Input::LockFailed,
                Input::Wait(1),
                Input::Wait(2),
                Input::LockWorked,
            ],
        );
        assert_eq!(
            phases(&rows),
            [Triggered, Triggered, Triggered, Triggered, NotGuarding]
        );
        assert_eq!(rows[2].1, []);
        assert_eq!(rows[3].1, [Effect::Lock]);
    }

    #[test]
    fn nothing_in_between_makes_it_forget() {
        let rows = play(
            guard(),
            &[
                Input::Cord(true),
                Input::Wait(3),
                Input::Stranger("s", true),
                Input::Wait(4),
                Input::Resolve("s"),
            ],
        );
        assert_eq!(phases(&rows), [Triggered; 5]);
        let mut again = guard();
        let _ = play(again.clone(), &[]);
        again.trigger(Key::Cord(cord()), Reason::CordGone, Some(WAIT), T0);
        again.trigger(
            stranger("s"),
            Reason::UnknownDevice,
            Some(WAIT),
            T0 + Duration::from_secs(3),
        );
        again.resolve(&stranger("s"));
        assert_eq!(
            again.off_due(),
            Some(T0 + WAIT),
            "the cord's switch off is still there"
        );
        assert_eq!(again.phase(), Triggered);
    }

    #[test]
    fn a_device_that_goes_does_not_erase_a_lock_that_has_not_worked() {
        let mut guard = guard();
        guard.trigger(stranger("a"), Reason::UnknownDevice, Some(WAIT), T0);
        guard.lock_result(false, T0);
        guard.resolve(&stranger("a"));
        assert_eq!(guard.phase(), Triggered);
        assert_eq!(guard.due(T0 + RETRY_LOCK), [Effect::Lock]);
        guard.lock_result(true, T0 + RETRY_LOCK);
        assert_eq!(guard.phase(), Guarding);
        assert_eq!(guard.due(T0 + WAIT), []);
    }

    #[test]
    fn a_reason_that_is_over_takes_away_only_itself() {
        let mut guard = guard();
        guard.trigger(Key::Cord(cord()), Reason::CordGone, Some(WAIT), T0);
        guard.trigger(stranger("a"), Reason::UnknownDevice, Some(WAIT), T0);
        guard.resolve(&Key::Cord(cord()));
        assert_eq!(guard.due(T0 + WAIT), [Effect::CheckThenOff(stranger("a"))]);
        guard.resolve(&stranger("a"));
        assert_eq!(guard.due(T0 + WAIT), []);
    }

    #[test]
    fn a_cord_that_is_back_ends_its_switch_off_and_is_armed_again() {
        let rows = play(
            guard(),
            &[
                Input::Cord(true),
                Input::LockWorked,
                Input::CordBack,
                Input::Wait(20),
            ],
        );
        assert_eq!(phases(&rows), [Triggered, Triggered, Guarding, Guarding]);
        assert_eq!(rows[3].1, []);
    }

    #[test]
    fn a_cord_that_went_is_not_armed_until_it_is_back() {
        let mut guard = guard();
        guard.trigger(Key::Cord(cord()), Reason::CordGone, None, T0);
        guard.lock_result(true, T0);
        assert_eq!(guard.cords(), [(cord(), false)]);
        assert_eq!(guard.phase(), NotGuarding, "the cord is away");
        let mut only_cord = Guard::new(vec![cord()], false);
        only_cord.arm(&cord());
        only_cord.trigger(Key::Cord(cord()), Reason::CordGone, None, T0);
        only_cord.lock_result(true, T0);
        assert_eq!(only_cord.phase(), NotGuarding);
    }

    #[test]
    fn a_pause_cancels_what_waits_and_remembers_the_trigger() {
        let rows = play(
            guard(),
            &[
                Input::Cord(true),
                Input::LockWorked,
                Input::Pause(true),
                Input::Wait(20),
                Input::Cord(true),
                Input::Pause(false),
                Input::Wait(20),
            ],
        );
        assert_eq!(
            phases(&rows),
            [
                Triggered,
                Triggered,
                NotGuarding,
                NotGuarding,
                NotGuarding,
                NotGuarding,
                NotGuarding
            ]
        );
        assert_eq!(rows[3].1, []);
        assert_eq!(rows[4].1, [], "nothing is done while paused");
        assert_eq!(
            rows[6].1,
            [],
            "the switch off that was cancelled does not come back"
        );
    }

    #[test]
    fn a_trigger_during_a_pause_is_not_remembered() {
        let mut guard = guard();
        guard.pause(true, T0);
        assert_eq!(
            guard.trigger(stranger("x"), Reason::UnknownDevice, None, T0),
            []
        );
        guard.pause(false, T0);
        assert_eq!(guard.phase(), Guarding);
        assert!(!guard.is_paused());
    }

    #[test]
    fn a_lock_that_does_not_work_is_sent_three_times_at_three_seconds_and_then_never_again() {
        let mut guard = guard();
        guard.trigger(stranger("a"), Reason::UnknownDevice, None, T0);
        guard.lock_result(false, T0);
        assert!(!guard.lock_unconfirmed());
        assert_eq!(guard.due(T0 + Duration::from_secs(2)), []);
        let second = T0 + Duration::from_secs(3);
        assert_eq!(guard.due(second), [Effect::Lock]);
        guard.lock_result(false, second);
        assert!(
            !guard.lock_unconfirmed(),
            "two tries are not enough to say it"
        );
        let third = T0 + Duration::from_secs(6);
        assert_eq!(guard.due(third), [Effect::Lock]);
        guard.lock_result(false, third);
        assert!(guard.lock_unconfirmed());
        for later in [1, 59, 61, 3600, 86_400] {
            assert_eq!(
                guard.due(third + Duration::from_secs(later)),
                [],
                "nothing is sent after the third try"
            );
        }
        assert_eq!(guard.phase(), Triggered, "the stranger is still a reason");
        guard.resolve(&stranger("a"));
        assert_eq!(guard.phase(), Guarding, "what is over is forgotten");
        assert!(!guard.lock_unconfirmed());
    }

    #[test]
    fn when_the_cord_is_back_nothing_is_sent_any_more_in_any_case() {
        let mut guard = guard();
        guard.trigger(Key::Cord(cord()), Reason::CordGone, None, T0);
        guard.lock_result(false, T0);
        guard.arm(&cord());
        assert_eq!(guard.due(T0 + Duration::from_secs(3)), []);
        assert_eq!(guard.due(T0 + Duration::from_secs(60)), []);
        assert_eq!(guard.phase(), Guarding);
        let mut with_other = Guard::new(vec![cord()], true);
        with_other.arm(&cord());
        with_other.trigger(Key::Cord(cord()), Reason::CordGone, None, T0);
        with_other.trigger(stranger("a"), Reason::UnknownDevice, None, T0);
        with_other.lock_result(false, T0);
        with_other.arm(&cord());
        assert_eq!(
            with_other.due(T0 + Duration::from_secs(3)),
            [Effect::Lock],
            "the stranger is still there"
        );
    }

    #[test]
    fn a_switch_off_that_waits_stays_when_the_lock_is_given_up() {
        let mut guard = guard();
        guard.trigger(Key::Cord(cord()), Reason::CordGone, Some(WAIT), T0);
        for second in [0, 3, 6] {
            guard.lock_result(false, T0 + Duration::from_secs(second));
        }
        assert!(guard.lock_unconfirmed());
        assert_eq!(guard.off_due(), Some(T0 + WAIT));
        assert_eq!(
            guard.due(T0 + WAIT),
            [Effect::CheckThenOff(Key::Cord(cord()))]
        );
    }

    #[test]
    fn a_new_trigger_starts_the_count_of_tries_again() {
        let mut guard = guard();
        guard.trigger(stranger("a"), Reason::UnknownDevice, None, T0);
        for second in [0, 3, 6] {
            guard.lock_result(false, T0 + Duration::from_secs(second));
        }
        assert!(guard.lock_unconfirmed());
        guard.trigger(stranger("b"), Reason::UnknownDevice, None, T0);
        assert!(!guard.lock_unconfirmed());
    }

    #[test]
    fn a_lock_that_did_not_work_is_done_at_once_when_the_pause_is_over() {
        let mut guard = guard();
        guard.trigger(stranger("a"), Reason::UnknownDevice, None, T0);
        guard.lock_result(false, T0);
        guard.pause(true, T0 + Duration::from_secs(1));
        assert_eq!(guard.due(T0 + Duration::from_secs(50)), []);
        let over = T0 + Duration::from_secs(100);
        guard.pause(false, over);
        assert_eq!(guard.due(over), [Effect::Lock]);
        let mut locked = Guard::new(vec![cord()], true);
        locked.trigger(stranger("a"), Reason::UnknownDevice, None, T0);
        locked.lock_result(true, T0);
        locked.pause(true, T0);
        locked.pause(false, over);
        assert_eq!(locked.due(over), [], "a lock that worked is not done again");
        let mut gave_up = Guard::new(vec![cord()], true);
        gave_up.trigger(stranger("a"), Reason::UnknownDevice, None, T0);
        for second in [0, 3, 6] {
            gave_up.lock_result(false, T0 + Duration::from_secs(second));
        }
        gave_up.pause(true, T0 + Duration::from_secs(7));
        gave_up.pause(false, over);
        assert_eq!(
            gave_up.due(over),
            [],
            "after three tries it does not send again"
        );
    }

    #[test]
    fn of_two_times_for_the_same_switch_off_the_first_is_kept() {
        let mut guard = guard();
        let key = Key::Cord(cord());
        guard.trigger(key.clone(), Reason::CordGone, Some(WAIT), T0);
        guard.trigger(
            key,
            Reason::CordGone,
            Some(WAIT * 3),
            T0 + Duration::from_secs(1),
        );
        assert_eq!(guard.off_due(), Some(T0 + WAIT));
    }

    #[test]
    fn a_cord_that_goes_is_not_armed_in_any_phase_and_then_nothing_is_guarding() {
        let mut only_cord = Guard::new(vec![cord()], false);
        only_cord.arm(&cord());
        only_cord.pause(true, T0);
        only_cord.cord_left(&cord());
        assert_eq!(only_cord.cords(), [(cord(), false)]);
        assert_eq!(only_cord.phase(), NotGuarding, "also during a pause");
        only_cord.pause(false, T0);
        assert_eq!(only_cord.phase(), NotGuarding);
        only_cord.arm(&cord());
        assert_eq!(only_cord.phase(), Guarding);
    }

    #[test]
    fn a_cord_that_is_away_means_not_guarding_even_with_a_rule_for_strangers() {
        let mut guard = guard();
        guard.cord_left(&cord());
        assert_eq!(guard.phase(), NotGuarding);
        guard.pause(true, T0);
        assert_eq!(guard.phase(), NotGuarding);
    }

    #[test]
    fn a_trigger_that_is_open_is_not_shown_as_triggered_during_a_pause() {
        let mut guard = Guard::new(vec![], true);
        guard.trigger(stranger("a"), Reason::UnknownDevice, None, T0);
        guard.lock_result(false, T0);
        assert_eq!(guard.phase(), Triggered);
        guard.pause(true, T0);
        assert_eq!(guard.phase(), Paused);
    }

    #[test]
    fn waking_up_ends_every_wait_for_switching_off_not_only_the_first() {
        let mut guard = guard();
        guard.trigger(Key::Cord(cord()), Reason::CordGone, Some(WAIT), T0);
        guard.trigger(stranger("a"), Reason::UnknownDevice, Some(WAIT), T0);
        guard.trigger(stranger("b"), Reason::UnknownDevice, Some(WAIT), T0);
        assert!(guard.cancel_offs());
        assert_eq!(guard.off_due(), None);
        assert_eq!(guard.due(T0 + WAIT * 10), []);
        assert!(!guard.cancel_offs(), "nothing waited any more");
    }

    #[test]
    fn when_no_device_can_be_read_nothing_is_guarding_unless_it_is_triggered() {
        let mut guard = guard();
        guard.set_blind(true);
        assert_eq!(guard.phase(), NotGuarding);
        guard.pause(true, T0);
        assert_eq!(guard.phase(), NotGuarding);
        guard.pause(false, T0);
        guard.set_blind(false);
        assert_eq!(guard.phase(), Guarding);
        guard.trigger(stranger("a"), Reason::UnknownDevice, None, T0);
        guard.set_blind(true);
        assert_eq!(guard.phase(), Triggered);
    }

    #[test]
    fn a_switch_off_that_cannot_be_checked_is_moved_and_one_that_is_done_is_over() {
        let mut guard = guard();
        guard.trigger(Key::Cord(cord()), Reason::CordGone, Some(WAIT), T0);
        guard.lock_result(true, T0);
        let key = Key::Cord(cord());
        guard.later(&key, T0 + WAIT + Duration::from_secs(1));
        assert_eq!(guard.due(T0 + WAIT), []);
        assert_eq!(
            guard.due(T0 + WAIT + Duration::from_secs(1)),
            [Effect::CheckThenOff(key.clone())]
        );
        guard.off_over(&key);
        assert_eq!(guard.phase(), NotGuarding, "the cord is away");
        assert_eq!(guard.off_due(), None);
    }

    #[test]
    fn a_new_trigger_asks_for_a_lock_again_even_when_it_is_locked() {
        let mut guard = guard();
        guard.trigger(stranger("a"), Reason::UnknownDevice, None, T0);
        guard.lock_result(true, T0);
        assert_eq!(guard.phase(), Guarding);
        assert_eq!(
            guard.trigger(stranger("b"), Reason::UnknownDevice, None, T0),
            [Effect::Lock]
        );
        assert_eq!(guard.phase(), Triggered);
    }

    #[test]
    fn names_the_phases() {
        for (phase, name) in [
            (NotGuarding, "not guarding"),
            (Guarding, "guarding"),
            (Triggered, "triggered"),
            (Paused, "paused"),
        ] {
            assert_eq!(phase.name(), name);
        }
    }
}
