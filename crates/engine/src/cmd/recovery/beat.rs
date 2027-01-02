//! What a running app does about once a minute for the area with its recovery copies, in three steps: [`heartbeat_work`]
//! notes what the session has there, [`Heartbeat::run`] asks the store, and [`HeartbeatDone::finish`] tells the session.
//! Only the second step waits for the store, so an app can run it on another thread.

use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};

use super::{Hold, Own, RecoveryStore, WeakHold, apart, beat, drop_left_done, holds, is_listed, kept, limit, lock_again, move_to, skip_reason};
use super::{take_area, wanted_marks, write_marks};
use crate::Session;

/// How many heartbeats follow each other at most while each says that another one is due at once
/// ([`HeartbeatDone::finish`]): for a hold that is lost, a new area, and the entries there.
pub const HEARTBEAT_ROUNDS: usize = 3;

/// The heartbeat of a session that is under way.
#[derive(Default)]
pub(super) struct Beat {
    /// Alive until the last [`Heartbeat`] is finished or dropped.
    runs: Weak<()>,
    /// A hold that holds nothing any more. Letting it go can wait for the store, so the next heartbeat does that.
    lost: Option<Hold>,
    /// The lock that the last heartbeat takes, when the session had none.
    relock: Option<Arc<Relock>>,
}

/// A new lock on the session's area, which a heartbeat on another thread takes. The session can need it before that
/// heartbeat is finished ([`Beat::locked_again`]).
struct Relock {
    location: String,
    area: String,
    state: Mutex<Relocking>,
    /// Told when `state` changes.
    changed: Condvar,
}

enum Relocking {
    /// The heartbeat did not ask for the lock yet, or did not get it.
    No,
    /// The heartbeat waits for the store's answer. The area can be locked already.
    Asks,
    Locked(WeakHold),
}

impl Relock {
    fn new(own: &Own) -> Arc<Self> {
        let (location, area) = (own.store.location(), own.area.clone());
        Arc::new(Self { location, area, state: Mutex::new(Relocking::No), changed: Condvar::new() })
    }

    fn state(&self) -> MutexGuard<'_, Relocking> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, state: Relocking) {
        *self.state() = state;
        self.changed.notify_all();
    }

    /// [`lock_again`] for the heartbeat.
    fn take(&self, store: &dyn RecoveryStore) -> Option<Hold> {
        /// Ends the wait of the session, also when the store panics.
        struct Ends<'a>(&'a Relock);
        impl Drop for Ends<'_> {
            fn drop(&mut self) {
                if matches!(*self.0.state(), Relocking::Asks) {
                    self.0.set(Relocking::No);
                }
            }
        }
        self.set(Relocking::Asks);
        let _ends = Ends(self);
        let hold = lock_again(store, &self.area)?;
        self.set(Relocking::Locked(Arc::downgrade(&hold)));
        Some(hold)
    }
}

impl Beat {
    /// Lets go of the hold that is lost.
    pub(super) fn let_go(&mut self) {
        self.lost = None;
    }

    /// The lock on the session's area `area` of `store` that the heartbeat under way took. While it asks the store for
    /// the lock, this waits for the answer for a limited time ([`limit::wait_while`]).
    pub(super) fn locked_again(&mut self, store: &dyn RecoveryStore, area: &str) -> Option<Hold> {
        if self.runs.strong_count() == 0 {
            return None;
        }
        let relock = self.relock.take_if(|relock| relock.area == area && relock.location == store.location())?;
        let state = limit::wait_while(&relock.changed, relock.state(), |state| matches!(state, Relocking::Asks));
        let hold = match &*state {
            Relocking::Locked(hold) => hold.upgrade(),
            Relocking::No | Relocking::Asks => None,
        };
        let asks = matches!(*state, Relocking::Asks);
        drop(state);
        if asks {
            // The next call of this can get the answer.
            self.relock = Some(relock);
        }
        hold
    }
}

/// The questions of one heartbeat to the store ([`heartbeat_work`]).
pub struct Heartbeat {
    /// The session's area; `None` when it has none.
    at: Option<At>,
    lost: Option<Hold>,
    /// The session leaves work on the store to another thread ([`super::Recovery::work_apart`]).
    apart: bool,
    /// The session starts no other heartbeat until this is dropped.
    runs: Arc<()>,
}

/// The session's area as a heartbeat finds it at its start.
struct At {
    store: Arc<dyn RecoveryStore>,
    area: String,
    hold: Option<WeakHold>,
    /// For the new lock, when the session has no hold.
    relock: Arc<Relock>,
    beats: bool,
    /// The documents' copies, by document uid.
    copies: Vec<(u64, String)>,
    /// The entries for the areas that the session left, and the ones that it needs ([`super::mark_left`]).
    marked: BTreeSet<String>,
    want: BTreeSet<String>,
}

/// What a heartbeat found.
enum Found {
    /// The session has the area: with a new lock, or as before (`None`).
    Ours { hold: Option<Hold>, marked: BTreeSet<String>, missing: Vec<(u64, String)> },
    /// The session's hold holds nothing any more.
    Lost,
    /// Another app has the area. The session gets this one, if one could be taken.
    Left(Option<Own>),
    /// The session let its hold go meanwhile.
    Changed,
}

/// Start a heartbeat, which refreshes this session's hold on its area (the app does this every
/// [`super::HEARTBEAT_EVERY`] seconds, so also on its first frame after its timers were paused). `None` while the one
/// before has no answer yet. In a session that leaves work on copies to another thread, the work that failed is due again
/// also then: the folder that does not answer can be another one than the folder that the work is for.
pub fn heartbeat_work(s: &mut Session) -> Option<Heartbeat> {
    let apart = s.recovery.apart.on();
    if apart {
        // This asks no store.
        drop_left_done(s);
        tend(s);
    }
    if s.recovery.beat.runs.strong_count() > 0 {
        return None;
    }
    if !apart {
        drop_left_done(s);
    }
    let at = s.recovery.own.as_ref().map(|own| At {
        store: own.store.clone(),
        area: own.area.clone(),
        hold: own.hold.as_ref().map(Arc::downgrade),
        relock: Relock::new(own),
        beats: own.beats,
        copies: s.docs.iter().filter_map(|st| Some((st.uid, st.recovery.as_ref()?.file.clone()))).collect(),
        marked: s.recovery.marked.clone(),
        want: wanted_marks(s, own),
    });
    let runs = Arc::new(());
    s.recovery.beat.runs = Arc::downgrade(&runs);
    s.recovery.beat.relock = at.as_ref().filter(|at| at.hold.is_none()).map(|at| at.relock.clone());
    Some(Heartbeat { at, lost: s.recovery.beat.lost.take(), apart: s.recovery.apart.on(), runs })
}

/// The copies kept for saves whose folder has been flushed since go ([`kept::settle`]), and the work on copies that
/// failed on another thread is due again ([`super::copy_work`]).
fn tend(s: &mut Session) {
    kept::settle(s);
    apart::retry(s);
}

impl Heartbeat {
    /// Whether [`Self::run`] is for another thread: it asks the store, and the session leaves such work to one.
    pub fn runs_apart(&self) -> bool {
        self.apart && (self.at.is_some() || self.lost.is_some())
    }

    /// Asks the store. This waits for it.
    pub fn run(self) -> HeartbeatDone {
        let Self { at, lost, apart: _, runs } = self;
        // It goes first: a removed file that this app still has open can keep a new lock file from being made.
        drop(lost);
        let found = at.map(|at| (at.look(), at));
        HeartbeatDone { found, runs }
    }
}

impl At {
    fn look(&self) -> Found {
        let hold = self.hold.as_ref().and_then(Weak::upgrade);
        if self.hold.is_some() && hold.is_none() {
            return Found::Changed;
        }
        let store = self.store.as_ref();
        if holds(store, &self.area, hold.as_ref(), self.beats) {
            return self.tend(hold.as_ref(), None);
        }
        if hold.is_some() {
            return Found::Lost;
        }
        match self.relock.take(store) {
            Some(hold) => self.tend(Some(&hold), Some(hold.clone())),
            None => Found::Left(take_area(&self.store).ok()),
        }
    }

    /// The entries of the area that `hold` holds: the ones for the areas that the session left, the heartbeat in a store
    /// without locks, and the copies. Best effort: a missed heartbeat only lets another app offer the copies once three
    /// intervals have passed.
    fn tend(&self, hold: Option<&Hold>, new: Option<Hold>) -> Found {
        let store = self.store.as_ref();
        let names = store.list().ok();
        let mut marked = self.marked.clone();
        // An entry that couldn't be written before, or that was removed since (by the user, a cleaner), is written now.
        marked.retain(|n| names.as_ref().is_none_or(|names| names.contains(n)));
        write_marks(store, &self.area, hold, &mut marked, &self.want);
        if self.beats {
            let _ = beat(store, &self.area);
        }
        let gone = |file: &str| names.as_ref().is_some_and(|names| !is_listed(names, file));
        let missing = self.copies.iter().filter(|(_, file)| gone(file)).cloned().collect();
        Found::Ours { hold: new, marked, missing }
    }

    /// Whether the session still has this area with the same hold.
    fn is(&self, own: &Own) -> bool {
        let same_hold = match (&self.hold, &own.hold) {
            (Some(then), Some(now)) => Weak::ptr_eq(then, &Arc::downgrade(now)),
            (then, now) => then.is_none() && now.is_none(),
        };
        same_hold && own.area == self.area && own.store.location() == self.store.location()
    }
}

/// What came of a [`Heartbeat`].
pub struct HeartbeatDone {
    found: Option<(Found, At)>,
    runs: Arc<()>,
}

impl HeartbeatDone {
    /// Tells the session what the heartbeat found → the documents whose copies went missing, or whose only copy is in an
    /// area that the session left (write them now), and whether another heartbeat is due at once. What the session
    /// changed since [`heartbeat_work`] stays as it is.
    pub fn finish(self, s: &mut Session) -> (Vec<u64>, bool) {
        let Self { found, runs } = self;
        drop(runs);
        let (mut lost, mut again) = (vec![], false);
        if let Some((found, at)) = found
            && let Some(own) = s.recovery.own.as_mut().filter(|own| at.is(own))
        {
            match found {
                Found::Ours { hold, marked, missing } => {
                    own.hold = hold.or(own.hold.take());
                    let removed = at.marked.difference(&marked);
                    removed.for_each(|n| {
                        s.recovery.marked.remove(n);
                    });
                    s.recovery.marked.extend(marked);
                    lost.extend(forget_missing(s, &missing));
                }
                Found::Lost => {
                    s.recovery.beat.lost = own.hold.take();
                    again = true;
                }
                Found::Left(taken) => {
                    again = taken.is_some();
                    lost.extend(move_to(s, taken));
                }
                Found::Changed => {}
            }
        }
        if !again && !s.recovery.apart.on() {
            tend(s);
        }
        // A copy that was being written when the session left its area finished there. A document
        // that gets no copy now (a complex one) keeps the copy it has.
        let uncopied = |uid: u64| s.documents().iter().any(|d| d.uid == uid && d.recovery.is_none() && skip_reason(s, d).is_none());
        lost.extend(s.recovery.left.keys().copied().filter(|&uid| uncopied(uid)));
        lost.sort_unstable();
        lost.dedup();
        (lost, again)
    }
}

/// The documents forget their copies `missing` from the store, unless they have other ones by now → their uids.
fn forget_missing(s: &mut Session, missing: &[(u64, String)]) -> Vec<u64> {
    let mut lost = vec![];
    for st in &mut s.docs {
        if st.recovery.as_ref().is_some_and(|copy| missing.iter().any(|(uid, file)| *uid == st.uid && *file == copy.file)) {
            st.recovery = None;
            lost.push(st.uid);
        }
    }
    lost
}

/// A whole heartbeat on this thread, which waits for the store → the documents whose copies are to be written now
/// ([`HeartbeatDone::finish`]).
pub fn heartbeat(s: &mut Session) -> Vec<u64> {
    let mut lost = vec![];
    for _ in 0..HEARTBEAT_ROUNDS {
        let Some(work) = heartbeat_work(s) else { break };
        let (found, again) = work.run().finish(s);
        lost.extend(found);
        if !again {
            break;
        }
    }
    lost.sort_unstable();
    lost.dedup();
    lost
}
