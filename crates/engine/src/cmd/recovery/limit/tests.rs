//! What an app does with a recovery store that gives no answer: at the end of the session, and in its heartbeat.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::json;

use super::super::apart::tests::{draw, run};
use super::super::{DOC_EXT, MemoryStore, heartbeat, heartbeat_work, round_jobs, save_within, store};
use super::*;
use crate::Session;

/// Longer than any test takes.
const LONG: Duration = Duration::from_secs(600);
/// For a call that gets no answer, however long it waits.
const SHORT: Duration = Duration::from_millis(20);

/// The calls that can wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Hold,
    Names,
    Claim,
    /// As `Claim`, with the area locked already. It goes on when another call finds the area locked.
    Claimed,
    Write,
    Remove,
}

/// A store in memory in which one kind of call waits until the test lets it go on.
struct Stuck {
    memory: MemoryStore,
    waits: Mutex<Option<Call>>,
    goes_on: Condvar,
    /// Told when a call starts to wait.
    began: Sender<()>,
    /// Told when a hold that [`RecoveryStore::lock`] gave after it waited is let go.
    let_go: Sender<()>,
    /// The documents written, in order.
    written: Mutex<Vec<String>>,
    /// The title of a document for whose copy the store has no free name.
    full: Mutex<Option<String>>,
    /// How often the store was asked for its names.
    names_asked: AtomicUsize,
    /// The store is a folder, whose locks can be lost.
    folder: AtomicBool,
    /// No hold holds its area any more.
    lost: AtomicBool,
    /// The next hold is let go once this says so.
    slow: Mutex<Option<Receiver<()>>>,
}

/// A hold that tells when it is let go.
struct Told {
    hold: Option<Hold>,
    let_go: Sender<()>,
    /// What letting it go waits for. The thread of the test does not wait, so that the test fails there instead of
    /// hanging.
    waits: Option<Mutex<Receiver<()>>>,
    test: std::thread::ThreadId,
}

impl Drop for Told {
    fn drop(&mut self) {
        if let Some(waits) = self.waits.take().filter(|_| std::thread::current().id() != self.test) {
            waits.into_inner().unwrap().recv().unwrap();
        }
        self.hold = None;
        // A test that ended does not listen.
        let _ = self.let_go.send(());
    }
}

impl Stuck {
    /// The store, what tells that a call waits, and what tells that a late hold is let go.
    fn new() -> (Arc<Self>, Receiver<()>, Receiver<()>) {
        let ((began, begins), (let_go, goes)) = (channel(), channel());
        let (memory, waits, goes_on, written, full, names_asked) = Default::default();
        let (folder, lost, slow) = Default::default();
        (Arc::new(Self { memory, waits, goes_on, began, let_go, written, full, names_asked, folder, lost, slow }), begins, goes)
    }

    /// From now on `call` waits, or nothing does.
    fn set(&self, call: Option<Call>) {
        *self.waits.lock().unwrap() = call;
        self.goes_on.notify_all();
    }

    /// Waits while `call` is the one that gets no answer → whether it did.
    fn wait(&self, call: Call) -> bool {
        let waits = self.waits.lock().unwrap();
        let waited = *waits == Some(call);
        if waited {
            let _ = self.began.send(());
        }
        drop(self.goes_on.wait_while(waits, |waits| *waits == Some(call)).unwrap());
        waited
    }

    fn copies(&self) -> Vec<String> {
        self.memory.list().unwrap().iter().filter_map(|name| name.strip_suffix(DOC_EXT)).map(str::to_string).collect()
    }

    fn written(&self) -> Vec<String> {
        self.written.lock().unwrap().clone()
    }
}

impl RecoveryStore for Stuck {
    fn list(&self) -> Result<Vec<String>, String> {
        self.names_asked.fetch_add(1, Ordering::SeqCst);
        self.wait(Call::Names);
        self.memory.list()
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.memory.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        if let Some(copy) = name.strip_suffix(DOC_EXT) {
            self.written.lock().unwrap().push(copy.into());
            self.wait(Call::Write);
        }
        self.memory.write(name, bytes)
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        if name.ends_with(DOC_EXT) {
            self.wait(Call::Remove);
        }
        self.memory.remove(name)
    }
    fn available(&self, stem: &str) -> bool {
        !self.full.lock().unwrap().as_ref().is_some_and(|title| stem.contains(title.as_str()))
    }
    fn location(&self) -> String {
        format!("memory:{self:p}")
    }
    fn lock(&self, area: &str) -> Result<Lock, String> {
        let late = self.wait(Call::Claim);
        let Lock::Held(hold) = self.memory.lock(area)? else {
            if *self.waits.lock().unwrap() == Some(Call::Claimed) {
                self.set(None);
            }
            return Ok(Lock::Busy);
        };
        self.wait(Call::Claimed);
        let waits = self.slow.lock().unwrap().take().map(Mutex::new);
        if !late && waits.is_none() {
            return Ok(Lock::Held(hold));
        }
        let test = std::thread::current().id();
        Ok(Lock::Held(Arc::new(Told { hold: Some(hold), let_go: self.let_go.clone(), waits, test })))
    }
    fn in_folder(&self) -> bool {
        self.folder.load(Ordering::SeqCst)
    }
    fn still_held(&self, _: &str, _: &Hold) -> bool {
        self.wait(Call::Hold);
        !self.lost.load(Ordering::SeqCst)
    }
    fn now(&self) -> Option<i64> {
        self.memory.now()
    }
}

/// An app with its copies in `store` and no document.
fn app(store: &Arc<Stuck>) -> Session {
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    s.recovery.work_apart(LONG);
    s
}

/// A new document with `objects` rectangles, which becomes the one in front.
fn document(s: &mut Session, objects: usize) {
    run(s, "file.new", json!({"width": 50, "height": 50}));
    for _ in 0..objects {
        draw(s);
    }
}

/// Whichever call gets no answer, the end of the session goes on once its time is over. The document stays as it is. Once
/// the store answers, the next copies are complete, and a document that the late call wrote is not written again.
#[test]
fn the_end_of_the_session_does_not_wait_for_a_call_without_an_answer() {
    // (the call, the document has a copy before, documents written in the end)
    for (call, copied, writes) in [
        (Call::Claim, false, 1),
        (Call::Names, false, 1),
        (Call::Names, true, 2),
        (Call::Hold, true, 2),
        (Call::Write, false, 1),
        (Call::Write, true, 2),
    ] {
        let case = format!("{call:?}, with a copy before: {copied}");
        let (store, ..) = Stuck::new();
        let mut s = app(&store);
        document(&mut s, 1);
        if copied {
            run(&mut s, "file.recovery.save", json!({}));
            draw(&mut s);
        }
        store.set(Some(call));
        let mut left = SHORT;
        let result = save_within(&mut s, &mut left);
        assert_eq!((result.is_err(), left), (true, Duration::ZERO), "{case}: {result:?}");
        assert!(s.docs.len() == 1 && s.docs[0].has_unsaved_work(), "{case}: the document");

        store.set(None);
        let mut left = LONG;
        save_within(&mut s, &mut left).unwrap_or_else(|e| panic!("{case}: {e}"));
        let copy = s.docs[0].recovery.as_ref().unwrap_or_else(|| panic!("{case}: no copy")).file.clone();
        assert_eq!((store.copies(), store.written().len()), (vec![copy], writes), "{case}");
    }
}

/// The removal of a copy that is not needed any more does not hold the end of the session either, and is done again.
#[test]
fn the_end_of_the_session_does_not_wait_for_a_removal_without_an_answer() {
    let (store, ..) = Stuck::new();
    let mut s = app(&store);
    document(&mut s, 1);
    run(&mut s, "file.recovery.save", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(!s.docs[0].has_unsaved_work());
    store.set(Some(Call::Remove));
    let mut left = SHORT;
    save_within(&mut s, &mut left).unwrap();
    assert_eq!((left, store.copies().len()), (Duration::ZERO, 1));
    store.set(None);
    save_within(&mut s, &mut { LONG }).unwrap();
    assert!(store.copies().is_empty());
}

/// The document in front gets its copy first, then the smaller ones, and the largest last.
#[test]
fn the_front_document_is_copied_first_and_the_largest_last() {
    let (store, ..) = Stuck::new();
    let mut s = app(&store);
    for objects in [9, 1, 4, 6] {
        document(&mut s, objects);
    }
    save_within(&mut s, &mut { LONG }).unwrap();
    let file = |i: usize| s.docs[i].recovery.as_ref().unwrap().file.clone();
    assert_eq!(store.written(), [3, 1, 2, 0].map(file));
}

/// The front document gets its missing copy replaced before a smaller changed document is copied.
#[test]
fn the_front_documents_missing_copy_is_replaced_first() {
    let (store, ..) = Stuck::new();
    let mut s = app(&store);
    document(&mut s, 1);
    document(&mut s, 9);
    run(&mut s, "file.recovery.save", json!({}));
    run(&mut s, "document.activate", json!({"index": 0}));
    draw(&mut s);
    run(&mut s, "document.activate", json!({"index": 1}));
    let copy = &s.docs[1].recovery.as_ref().unwrap().file;
    store.memory.remove(&format!("{copy}{DOC_EXT}")).unwrap();
    let before = store.written().len();

    save_within(&mut s, &mut { LONG }).unwrap();

    let file = |i: usize| s.docs[i].recovery.as_ref().unwrap().file.clone();
    assert_eq!(store.written()[before..], [1, 0].map(file));
}

/// A document that can't get a copy leaves the others theirs, whether it is in front (the last one) or not.
#[test]
fn a_document_without_a_copy_leaves_the_front_one_and_the_others_theirs() {
    for full in [0, 2] {
        let (store, ..) = Stuck::new();
        let mut s = app(&store);
        for _ in 0..3 {
            document(&mut s, 1);
        }
        *store.full.lock().unwrap() = Some(s.docs[full].title());
        let result = save_within(&mut s, &mut { LONG });
        assert!(result.is_err(), "document {full} has a copy");
        let copied: Vec<bool> = s.docs.iter().map(|st| st.recovery.is_some()).collect();
        assert_eq!((copied, store.copies().len()), ((0..3).map(|i| i != full).collect(), 2), "document {full}: {result:?}");
    }
}

/// A periodic round also has the jobs of the documents that can get a copy, and says why another one can't.
#[test]
fn a_round_goes_on_without_a_document_that_can_not_get_a_copy() {
    let (stuck, ..) = Stuck::new();
    let mut s = app(&stuck);
    document(&mut s, 1);
    document(&mut s, 1);
    *stuck.full.lock().unwrap() = Some(s.docs[0].title());
    let shared: Arc<dyn RecoveryStore> = stuck.clone();
    let (jobs, failed) = round_jobs(&mut s, &shared, &[]).unwrap();
    let uids: Vec<u64> = jobs.iter().map(|job| job.uid).collect();
    assert_eq!((uids, failed.is_some()), (vec![s.docs[1].uid], true));
}

/// The store is asked for its names less often when the document in front needs no copy: there is one turn then.
#[test]
fn a_front_document_without_changes_takes_no_time_from_the_others() {
    let [with, without] = [true, false].map(|front| {
        let (store, ..) = Stuck::new();
        let mut s = app(&store);
        document(&mut s, 1);
        run(&mut s, "file.recovery.save", json!({}));
        draw(&mut s);
        if front {
            document(&mut s, 0);
        }
        let before = store.names_asked.load(Ordering::SeqCst);
        save_within(&mut s, &mut { LONG }).unwrap();
        assert_eq!(store.written().len(), 2);
        store.names_asked.load(Ordering::SeqCst) - before
    });
    // Without that document the one with changes is in front, and a second turn looks for others.
    assert!(with < without, "{with} {without}");
}

/// A lock that comes after the app stopped waiting for it is let go, so that the area does not look held.
#[test]
fn a_late_lock_is_let_go() {
    let (stuck, began, let_go) = Stuck::new();
    let s = app(&stuck);
    let limited_store = store(&s).unwrap();
    stuck.set(Some(Call::Claim));
    let mut left = SHORT;
    let answer = limited(&mut left, || limited_store.lock("1-1").err());
    assert_eq!((answer.as_deref(), left), (Some(NO_ANSWER), Duration::ZERO));
    began.recv().unwrap();
    stuck.set(None);
    let_go.recv().unwrap();
    assert!(matches!(stuck.memory.lock("1-1"), Ok(Lock::Held(_))));
}

/// An area that the store is slow to let go does not hold the app, whether time is left or not. It is let go once the store
/// does so.
#[test]
fn a_lock_that_is_slow_to_go_does_not_hold_the_app() {
    for time in [SHORT, Duration::ZERO] {
        let (stuck, _, let_go) = Stuck::new();
        let s = app(&stuck);
        let (goes, waits) = channel();
        *stuck.slow.lock().unwrap() = Some(waits);
        let Ok(Lock::Held(hold)) = store(&s).unwrap().lock("1-1") else { panic!("{time:?}: the area is locked") };
        let mut left = time;
        limited(&mut left, || drop(hold));
        assert_eq!((left, let_go.try_recv().is_ok()), (Duration::ZERO, false), "{time:?}");
        goes.send(()).unwrap();
        let_go.recv().unwrap();
        assert!(matches!(stuck.memory.lock("1-1"), Ok(Lock::Held(_))), "{time:?}");
    }
}

/// A heartbeat on another thread locks the area again after its lock was lost. The end of the session then keeps the area
/// with that lock, also while the heartbeat still waits for the store. When the answer takes too long, the area stays
/// the session's too, and the next copies go there.
#[test]
fn the_end_of_the_session_keeps_the_area_that_a_heartbeat_locks() {
    // (what the heartbeat waits for, the time that the end of the session has, its copies are complete)
    for (call, mut left, complete) in [(None, LONG, true), (Some(Call::Claimed), LONG, true), (Some(Call::Hold), SHORT, false)] {
        let (store, began, _) = Stuck::new();
        store.folder.store(true, Ordering::SeqCst);
        let mut s = app(&store);
        document(&mut s, 1);
        save_within(&mut s, &mut { LONG }).unwrap();
        let area = s.recovery.own.as_ref().unwrap().area.clone();
        store.lost.store(true, Ordering::SeqCst);
        let (_, again) = heartbeat_work(&mut s).unwrap().run().finish(&mut s);
        assert!(again && s.recovery.own.as_ref().unwrap().hold.is_none(), "{call:?}: the lock is lost");
        store.lost.store(false, Ordering::SeqCst);
        draw(&mut s);

        store.set(call);
        let work = heartbeat_work(&mut s).unwrap();
        let (ends, ended) = channel();
        let worker = std::thread::spawn(move || ends.send(work.run()).is_ok());
        let early = if call.is_some() {
            began.recv().unwrap();
            None
        } else {
            Some(ended.recv().unwrap())
        };
        let result = save_within(&mut s, &mut left);
        assert_eq!((result.is_ok(), &s.recovery.own.as_ref().unwrap().area), (complete, &area), "{call:?}: {result:?}");

        store.set(None);
        early.unwrap_or_else(|| ended.recv().unwrap()).finish(&mut s);
        assert!(worker.join().unwrap());
        let own = s.recovery.own.as_ref().unwrap();
        assert_eq!((&own.area, own.hold.is_some()), (&area, true), "{call:?}: after the heartbeat");
        save_within(&mut s, &mut { LONG }).unwrap();
        assert_eq!((store.copies().len(), store.written().len()), (1, 2), "{call:?}");
    }
}

/// With no time left the store is not asked. A limit ends with its work, and one inside another gives the outer one its
/// time back.
#[test]
fn a_limit_applies_to_its_own_work() {
    let (stuck, began, _) = Stuck::new();
    let s = app(&stuck);
    let limited_store = store(&s).unwrap();
    stuck.set(Some(Call::Names));
    assert!(limited(&mut { Duration::ZERO }, || limited_store.list()).is_err());
    assert!(began.try_recv().is_err(), "the store was asked");
    stuck.set(None);
    let (mut outer, mut inner) = (LONG, Duration::ZERO);
    let (inside, after) = limited(&mut outer, || (limited(&mut inner, || limited_store.list()).is_ok(), limited_store.list().is_ok()));
    assert_eq!((inside, after, outer.is_zero()), (false, true, false));
    let names = limited_store.list().unwrap();
    assert!(names.is_empty(), "{names:?}");
}

/// A heartbeat that gets no answer leaves the session its area and its copies, and no second one starts meanwhile. A copy
/// that is gone counts as lost only once the store has answered.
#[test]
fn a_heartbeat_without_an_answer_changes_nothing() {
    for call in [Call::Hold, Call::Names] {
        let (store, began, _) = Stuck::new();
        let mut s = app(&store);
        document(&mut s, 1);
        run(&mut s, "file.recovery.save", json!({}));
        let (uid, area) = (s.docs[0].uid, s.recovery.own.as_ref().unwrap().area.clone());
        let copy = store.copies().remove(0);
        store.memory.remove(&format!("{copy}{DOC_EXT}")).unwrap();
        store.set(Some(call));
        let work = heartbeat_work(&mut s).unwrap();
        assert!(work.runs_apart(), "{call:?}");
        let worker = std::thread::spawn(move || work.run());
        began.recv().unwrap();
        assert!(heartbeat_work(&mut s).is_none(), "{call:?}: a second heartbeat");
        assert!(s.docs[0].recovery.is_some(), "{call:?}: lost before the answer");

        store.set(None);
        let (lost, again) = worker.join().unwrap().finish(&mut s);
        assert_eq!((lost, again), (vec![uid], false), "{call:?}");
        assert_eq!(s.recovery.own.as_ref().unwrap().area, area, "{call:?}");
        assert!(heartbeat_work(&mut s).is_some(), "{call:?}: the next heartbeat");
    }
}

/// A heartbeat on the interface's own thread with a limit keeps the area when no answer comes.
#[test]
fn a_limited_heartbeat_keeps_the_area() {
    for call in [Call::Hold, Call::Names] {
        let (store, ..) = Stuck::new();
        let mut s = app(&store);
        document(&mut s, 1);
        run(&mut s, "file.recovery.save", json!({}));
        let area = s.recovery.own.as_ref().unwrap().area.clone();
        store.set(Some(call));
        let mut left = SHORT;
        let lost = limited(&mut left, || heartbeat(&mut s));
        assert!(lost.is_empty(), "{call:?}: {lost:?}");
        assert_eq!((left, &s.recovery.own.as_ref().unwrap().area), (Duration::ZERO, &area), "{call:?}");
        assert!(s.docs[0].recovery.is_some(), "{call:?}");
        store.set(None);
    }
}
