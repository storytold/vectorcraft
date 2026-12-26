//! [`ProcessSetting`]: a setting of the whole process that several sessions set, from which one session can take back
//! what it set.

use std::sync::atomic::{AtomicU64, Ordering};

/// Who sets a [`ProcessSetting`]: a session, told from every other one in the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setter(u64);

impl Setter {
    /// A setter that no earlier call returned.
    pub fn unique() -> Self {
        static MADE: AtomicU64 = AtomicU64::new(0);
        Self(MADE.fetch_add(1, Ordering::Relaxed))
    }
}

/// A value that the last set decides. While a [`SavedSetting`] of it is kept, it also keeps the earlier values that can
/// be in force again, so that taking some back leaves the last one that was not taken back, whoever set it.
///
/// It has no lock of its own: it goes in a static with the lock its readers use.
#[derive(Debug)]
pub struct ProcessSetting<T> {
    /// The last value that nobody can take back.
    base: T,
    /// The values set after `base` that can be in force again, the oldest first. Each can be taken back.
    sets: Vec<Set<T>>,
    /// The number of the last set.
    last: u64,
    /// The [`SavedSetting`]s kept: whose each is, and the number of the last set by then.
    saves: Vec<(Setter, u64)>,
}

#[derive(Debug)]
struct Set<T> {
    number: u64,
    /// `None` when nobody can take it back.
    setter: Option<Setter>,
    value: T,
}

impl<T> ProcessSetting<T> {
    pub const fn new(value: T) -> Self {
        Self { base: value, sets: Vec::new(), last: 0, saves: Vec::new() }
    }

    /// The value in force.
    pub fn get(&self) -> &T {
        self.sets.last().map_or(&self.base, |set| &set.value)
    }

    /// Every value kept, the one in force last, to change without a set of its own: a change goes when the set that made
    /// the value is taken back.
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        std::iter::once(&mut self.base).chain(self.sets.iter_mut().map(|set| &mut set.value))
    }

    /// Puts `value` in force. Only `setter` can take it back, with an earlier [`Self::save`] of its own.
    pub fn set(&mut self, value: T, setter: Option<Setter>) {
        self.last += 1;
        self.sets.push(Set { number: self.last, setter, value });
        self.forget_covered();
    }

    /// Puts `value`, which nobody can take back, under the first value that `later` holds for and the ones set after
    /// it: `value` is in force once they are taken back, and right away when there is none. `value` is dropped when
    /// `later` holds for the last value that nobody can take back.
    pub fn set_under(&mut self, value: T, later: impl Fn(&T) -> bool) {
        if later(&self.base) {
            return;
        }
        let first = self.sets.iter().position(|set| later(&set.value)).unwrap_or(self.sets.len());
        self.sets.drain(..first);
        self.base = value;
    }

    /// Marks this time for a later [`Self::take_back`] of what `setter` sets from now on. `close` runs when the result
    /// is dropped, and calls [`Self::close`] on this setting; it takes the setting's lock, so the result is not dropped
    /// under it.
    pub fn save(&mut self, setter: Setter, close: fn(&SavedSetting)) -> SavedSetting {
        self.saves.push((setter, self.last));
        SavedSetting { setter, since: self.last, close }
    }

    /// Takes back every value that the setter of `saved` set since → whether another one is in force now. Values set by
    /// others stay, and one of them that was set later than the setter's stays in force.
    pub fn take_back(&mut self, saved: &SavedSetting) -> bool {
        let in_force = |sets: &[Set<T>]| sets.last().map(|set| set.number);
        let before = in_force(&self.sets);
        self.sets.retain(|set| !saved.covers(set));
        in_force(&self.sets) != before
    }

    /// Whether [`Self::take_back`] has something to take back.
    pub fn is_set_since(&self, saved: &SavedSetting) -> bool {
        self.sets.iter().any(|set| saved.covers(set))
    }

    /// `saved` is gone, and with it the earlier values that only it could put in force again.
    pub fn close(&mut self, saved: &SavedSetting) {
        if let Some(i) = self.saves.iter().position(|save| *save == (saved.setter, saved.since)) {
            self.saves.swap_remove(i);
        }
        self.forget_covered();
    }

    /// Drops the values that no take-back can put in force again.
    fn forget_covered(&mut self) {
        let saves = &self.saves;
        // Nobody can take the last of these back, so it covers the ones before it for good.
        let stays = |set: &Set<T>| !saves.iter().any(|(setter, since)| set.setter == Some(*setter) && set.number > *since);
        if let Some(i) = self.sets.iter().rposition(stays)
            && let Some(set) = self.sets.drain(..=i).next_back()
        {
            self.base = set.value;
        }
        // A value is taken back with a later one of the same setter unless a save of that setter is between them.
        let made: Vec<(Option<Setter>, u64)> = self.sets.iter().map(|set| (set.setter, set.number)).collect();
        self.sets.retain(|set| {
            !made.iter().any(|(setter, later)| {
                *setter == set.setter
                    && *later > set.number
                    && !saves.iter().any(|(saver, since)| Some(*saver) == set.setter && (set.number..*later).contains(since))
            })
        });
    }
}

/// A time that a setter can take a [`ProcessSetting`] back to ([`ProcessSetting::save`]), for as long as it is kept.
#[derive(Debug)]
#[must_use]
pub struct SavedSetting {
    setter: Setter,
    /// The number of the last set by then.
    since: u64,
    close: fn(&SavedSetting),
}

impl SavedSetting {
    /// Its setter made `set` after it.
    fn covers<T>(&self, set: &Set<T>) -> bool {
        set.number > self.since && set.setter == Some(self.setter)
    }
}

impl Drop for SavedSetting {
    fn drop(&mut self) {
        (self.close)(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two setters whose saves overlap both take back what they set: the value from before both is in force, whichever
    /// goes first.
    #[test]
    fn overlapping_sets_taken_back_leave_the_value_from_before_both() {
        for first_goes_first in [true, false] {
            let (a, b) = (Setter::unique(), Setter::unique());
            let mut setting = ProcessSetting::new("before");
            let saved_a = setting.save(a, |_| {});
            setting.set("a", Some(a));
            let saved_b = setting.save(b, |_| {});
            setting.set("b", Some(b));
            if first_goes_first {
                assert!(!setting.take_back(&saved_a), "the later value stays in force");
                assert_eq!(*setting.get(), "b");
                assert!(setting.take_back(&saved_b));
            } else {
                assert!(setting.take_back(&saved_b));
                assert_eq!(*setting.get(), "a");
                assert!(setting.take_back(&saved_a));
            }
            assert_eq!(*setting.get(), "before", "the first setter goes first: {first_goes_first}");
        }
    }

    /// Of the values one setter set on both sides of another's, none is left once they are taken back. One that nobody
    /// can take back stays, and so does one from before the save.
    #[test]
    fn a_take_back_leaves_what_others_set_and_what_was_set_before_the_save() {
        let (a, b) = (Setter::unique(), Setter::unique());
        let mut setting = ProcessSetting::new(0);
        setting.set(1, Some(a));
        let saved = setting.save(a, |_| {});
        assert!(!setting.is_set_since(&saved) && !setting.take_back(&saved));
        assert_eq!(*setting.get(), 1);
        setting.set(2, Some(a));
        assert!(setting.is_set_since(&saved));
        setting.set(3, Some(b));
        assert!(!setting.is_set_since(&saved), "b's stays, so the one before it can't be in force again");
        setting.set(4, Some(a));
        assert!(setting.take_back(&saved));
        assert_eq!(*setting.get(), 3);
        setting.set(5, None);
        setting.set(6, Some(a));
        assert!(setting.take_back(&saved));
        assert_eq!(*setting.get(), 5);
    }

    /// A save inside another of the same setter goes back to the value between them, and the outer one to the value
    /// before both.
    #[test]
    fn a_save_inside_another_of_its_setter_goes_back_to_the_value_between_them() {
        let a = Setter::unique();
        let mut setting = ProcessSetting::new(0);
        let outer = setting.save(a, |_| {});
        setting.set(1, Some(a));
        let inner = setting.save(a, |_| {});
        setting.set(2, Some(a));
        assert!(setting.take_back(&inner));
        assert_eq!(*setting.get(), 1);
        setting.close(&inner);
        assert!(setting.take_back(&outer));
        assert_eq!(*setting.get(), 0);
    }

    /// A value put under later ones covers the earlier ones, and is in force once the later ones are taken back. Under a
    /// later one that nobody can take back it is dropped.
    #[test]
    fn a_value_set_under_later_ones_is_in_force_once_they_are_taken_back() {
        let (a, b) = (Setter::unique(), Setter::unique());
        let mut setting = ProcessSetting::new(1);
        let (saved_a, saved_b) = (setting.save(a, |_| {}), setting.save(b, |_| {}));
        setting.set(2, Some(a));
        setting.set(4, Some(b));
        setting.set_under(3, |value| *value > 3);
        assert_eq!(*setting.get(), 4);
        assert!(!setting.take_back(&saved_a), "3 covers 2");
        assert!(setting.take_back(&saved_b));
        assert_eq!(*setting.get(), 3);
        setting.set_under(2, |value| *value > 2);
        assert_eq!(*setting.get(), 3, "nobody can take 3 back");
        setting.set_under(5, |value| *value > 5);
        assert_eq!(*setting.get(), 5, "nothing is later");
    }

    /// A change of the values kept is no set: the ones changed under a later value have it once that is taken back.
    #[test]
    fn values_changed_in_place_keep_the_change_after_a_take_back() {
        let (a, b) = (Setter::unique(), Setter::unique());
        let mut setting = ProcessSetting::new(1);
        let (saved_a, saved_b) = (setting.save(a, |_| {}), setting.save(b, |_| {}));
        setting.set(2, Some(a));
        setting.set(3, Some(b));
        setting.values_mut().for_each(|value| *value *= 10);
        assert_eq!(*setting.get(), 30);
        assert!(setting.take_back(&saved_b));
        assert_eq!(*setting.get(), 20);
        assert!(setting.take_back(&saved_a));
        assert_eq!(*setting.get(), 10);
    }

    /// Only the values that can be in force again are kept: none without a save, one for each time between the saves of a
    /// setter, and none under a value that nobody can take back.
    #[test]
    fn values_that_cannot_be_in_force_again_are_not_kept() {
        let (a, b) = (Setter::unique(), Setter::unique());
        let mut setting = ProcessSetting::new(0);
        setting.set(1, Some(a));
        assert!(setting.sets.is_empty());
        let outer = setting.save(a, |_| {});
        setting.set(2, Some(a));
        setting.set(3, Some(a));
        assert_eq!(setting.sets.len(), 1, "2 is taken back with 3");
        let inner = setting.save(a, |_| {});
        setting.set(4, Some(a));
        assert_eq!(setting.sets.len(), 2, "the inner save goes back to 3");
        setting.close(&inner);
        assert_eq!(setting.sets.len(), 1);
        setting.set(5, Some(b));
        assert!(setting.sets.is_empty(), "b has no save to take 5 back to");
        setting.set(6, Some(a));
        assert_eq!((setting.sets.len(), setting.base), (1, 5));
        setting.close(&outer);
        assert_eq!((setting.sets.len(), *setting.get()), (0, 6));
    }
}
