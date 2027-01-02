//! Calls to the recovery store that wait for a limited time. The recovery folder can be on a drive that does not
//! answer, and a call to it can then take forever.
//!
//! [`super::store`] gives the store as a [`Limited`] one. Inside [`limited`] each of its calls runs on a thread of its
//! own, and the caller waits for the time that is left at most. After one call without an answer no time is left, and
//! every later one fails at once. Outside, and on any other thread, the calls go straight to the store.
//!
//! A call that was given up can still end later. What it got goes then, so a lock that comes too late is let go. Letting
//! a lock go counts as a call.

use std::cell::Cell;
use std::sync::{Arc, Condvar, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::kept::within;
use super::{AfterUnlock, Hold, Lock, RecoveryStore};

thread_local! {
    /// The time that is left for the calls of this thread. `None`: they wait for the answer.
    static LEFT: Cell<Option<Duration>> = const { Cell::new(None) };
}

/// The error of a call that got no answer in time.
pub(super) const NO_ANSWER: &str = "the recovery folder did not answer in time";

/// Does `work`, in which the calls to the recovery store ([`super::store`]) wait for `left` at most, all together. Their
/// time comes off `left`. Nothing is left after a call that got no answer.
pub fn limited<T>(left: &mut Duration, work: impl FnOnce() -> T) -> T {
    /// Puts the limit from before back, also when the work panics.
    struct Before(Option<Duration>);
    impl Drop for Before {
        fn drop(&mut self) {
            LEFT.set(self.0);
        }
    }
    let before = Before(LEFT.replace(Some(*left)));
    let done = work();
    *left = LEFT.get().unwrap_or_default();
    drop(before);
    done
}

/// Whether the limit of [`limited`] is used up, so that an answer can be missing.
pub(super) fn gave_up() -> bool {
    LEFT.get().is_some_and(|left| left.is_zero())
}

/// What `call` gives, or `None` when it did not answer in the time that is left.
fn answered<T: Send + 'static>(call: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let Some(mut left) = LEFT.get() else { return Some(call()) };
    let scope = crate::file_access::ScopeHandle::capture();
    let answer = within(&mut left, move || Some(scope.run(call)));
    LEFT.set(Some(if answer.is_some() { left } else { Duration::ZERO }));
    answer
}

/// How long [`wait_while`] waits at most outside [`limited`].
const OTHER_THREAD_WAIT: Duration = Duration::from_secs(2);

/// Waits for `changed` while `waits` holds for the value of `state`, for the time that is left at most, or for
/// [`OTHER_THREAD_WAIT`] without a limit → the value then.
pub(super) fn wait_while<'a, T>(changed: &Condvar, state: MutexGuard<'a, T>, waits: impl FnMut(&mut T) -> bool) -> MutexGuard<'a, T> {
    let left = LEFT.get();
    let asked = Instant::now();
    let (state, waited) = changed.wait_timeout_while(state, left.unwrap_or(OTHER_THREAD_WAIT), waits).unwrap_or_else(PoisonError::into_inner);
    LEFT.set(left.map(|left| if waited.timed_out() { Duration::ZERO } else { left.saturating_sub(asked.elapsed()) }));
    state
}

/// A hold that [`Limited`] got from its store. Letting it go can wait for the store too, and keeps to the same limit.
struct LimitedHold(Option<Hold>);

impl LimitedHold {
    fn around(hold: Hold) -> Hold {
        Arc::new(Self(Some(hold)))
    }
}

impl Drop for LimitedHold {
    fn drop(&mut self) {
        let Some(hold) = self.0.take() else { return };
        if gave_up() {
            // Nobody waits for it. A thread that can't start lets it go here.
            let _ = std::thread::Builder::new().name("vectorcraft-recovery-hold".into()).spawn(move || drop(hold));
        } else {
            answered(move || drop(hold));
        }
    }
}

/// The hold that the store itself gave for `hold`.
pub(super) fn given(hold: &Hold) -> &Hold {
    hold.downcast_ref::<LimitedHold>().and_then(|limited| limited.0.as_ref()).unwrap_or(hold)
}

/// A store whose calls keep to the limit of [`limited`]. No answer counts as the one that changes nothing: a hold still
/// holds, another app runs, an entry is neither this app's nor free.
pub(super) struct Limited(pub(super) Arc<dyn RecoveryStore>);

impl Limited {
    fn ask<T: Send + 'static>(&self, call: impl FnOnce(&dyn RecoveryStore) -> T + Send + 'static) -> Option<T> {
        let store = self.0.clone();
        answered(move || call(store.as_ref()))
    }

    /// [`Self::ask`] about the area or entry `name`.
    fn ask_of<T: Send + 'static>(&self, name: &str, call: impl FnOnce(&dyn RecoveryStore, &str) -> T + Send + 'static) -> Option<T> {
        let name = name.to_string();
        self.ask(move |store| call(store, &name))
    }
}

/// `answer`, or the error that there was none.
fn or_error<T>(answer: Option<Result<T, String>>) -> Result<T, String> {
    answer.unwrap_or_else(|| Err(NO_ANSWER.into()))
}

impl RecoveryStore for Limited {
    fn list(&self) -> Result<Vec<String>, String> {
        or_error(self.ask(|store| store.list()))
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        or_error(self.ask_of(name, |store, name| store.read(name)))
    }
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        // Only a call on another thread needs its own copy of the bytes.
        if LEFT.get().is_none() {
            return self.0.write(name, bytes);
        }
        let bytes = bytes.to_vec();
        or_error(self.ask_of(name, move |store, name| store.write(name, &bytes)))
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        or_error(self.ask_of(name, |store, name| store.remove(name)))
    }
    fn location(&self) -> String {
        self.0.location()
    }
    fn in_folder(&self) -> bool {
        self.0.in_folder()
    }
    fn areas(&self) -> Result<Vec<String>, String> {
        or_error(self.ask(|store| store.areas()))
    }
    fn list_area(&self, area: &str) -> Result<Vec<String>, String> {
        or_error(self.ask_of(area, |store, area| store.list_area(area)))
    }
    fn lock(&self, area: &str) -> Result<Lock, String> {
        Ok(match or_error(self.ask_of(area, |store, area| store.lock(area)))? {
            Lock::Held(hold) => Lock::Held(LimitedHold::around(hold)),
            other => other,
        })
    }
    fn still_held(&self, area: &str, hold: &Hold) -> bool {
        let hold = given(hold).clone();
        self.ask_of(area, move |store, area| store.still_held(area, &hold)).unwrap_or(true)
    }
    fn surely_held(&self, area: &str, hold: &Hold) -> bool {
        let hold = given(hold).clone();
        self.ask_of(area, move |store, area| store.surely_held(area, &hold)).unwrap_or(false)
    }
    fn announce(&self, area: &str) -> Option<Hold> {
        self.ask_of(area, |store, area| store.announce(area)).flatten().map(LimitedHold::around)
    }
    fn announced(&self, area: &str) -> Option<bool> {
        self.ask_of(area, |store, area| store.announced(area)).unwrap_or(Some(true))
    }
    fn made(&self, area: &str) -> bool {
        self.ask_of(area, |store, area| store.made(area)).unwrap_or(false)
    }
    fn owns(&self, name: &str) -> bool {
        self.ask_of(name, |store, name| store.owns(name)).unwrap_or(false)
    }
    fn recorded(&self, name: &str) -> bool {
        self.ask_of(name, |store, name| store.recorded(name)).unwrap_or(false)
    }
    fn free_entry(&self, name: &str) -> bool {
        self.ask_of(name, |store, name| store.free_entry(name)).unwrap_or(false)
    }
    fn available(&self, stem: &str) -> bool {
        self.ask_of(stem, |store, stem| store.available(stem)).unwrap_or(false)
    }
    fn retire(&self, area: &str, hold: Option<&Hold>) -> Result<Option<AfterUnlock>, String> {
        let hold = hold.map(given).cloned();
        let after_unlock = or_error(self.ask_of(area, move |store, area| store.retire(area, hold.as_ref())))?;
        Ok(after_unlock.map(|finish| Box::new(move || or_error(answered(finish))) as AfterUnlock))
    }
    fn remove_area(&self, area: &str) {
        self.ask_of(area, |store, area| store.remove_area(area));
    }
    fn remove_empty_area(&self, area: &str) {
        self.ask_of(area, |store, area| store.remove_empty_area(area));
    }
    fn now(&self) -> Option<i64> {
        self.0.now()
    }
}

#[cfg(test)]
mod tests;
