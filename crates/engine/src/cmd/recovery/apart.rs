//! Work on copies that no document needs any more, done apart from the thread that edits the documents. The
//! recovery folder can be on a drive that does not answer, and that thread must not wait for it.
//!
//! A session of an app that asks for this ([`Recovery::work_apart`]) only notes which copies are to go. The app
//! takes the work with [`copy_work`], runs it on another thread ([`CopyWork::run`]) and hands the result back
//! ([`CopyWorkDone::finish`]). The same work names the saved files in the details of the copies that are kept for
//! a save ([`kept`]). In any other session (the command line, a script, a test, the browser) a copy goes at once.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use super::kept::{self, FileVersion, Kept};
use super::{
    Lock, Own, Recovery, RecoveryStore, WeakHold, give_up, holding_left, remove_copy_files, require_mutable, slot_of, tidy_in, turn, turn_within,
    unless_gone,
};
use crate::Session;

/// The work that waits ([`Recovery::work_apart`]).
#[derive(Default)]
pub(super) struct Apart {
    /// How long the app waits for the work when it closes. `None`: the session does the work at once.
    closing: Option<Duration>,
    /// The copies to remove. Each stays here until it is gone. Until then no other copy gets its name, and it is
    /// neither listed nor offered.
    going: Vec<Kept>,
    /// The locations of the stores that work handed out is not done with. A store gets one thread at a time, so one
    /// that does not answer holds no more than that.
    busy: Vec<(String, Weak<()>)>,
    /// Alive while the thread of the last [`close_within`] runs.
    closes: Weak<()>,
}

impl Apart {
    /// Whether the session leaves the work to [`copy_work`].
    pub(super) fn on(&self) -> bool {
        self.closing.is_some()
    }

    /// Notes that `copy` is to go.
    pub(super) fn remove(&mut self, copy: Kept) {
        if !self.goes(copy.store.as_ref(), &copy.file) {
            self.going.push(copy);
        }
    }

    /// Whether the copy `file` in `store` is to go.
    pub(super) fn goes(&self, store: &dyn RecoveryStore, file: &str) -> bool {
        self.going.iter().any(|copy| copy.is(store, file))
    }

    /// The names of the copies to go from `store`.
    pub(super) fn going_from(&self, store: &dyn RecoveryStore) -> impl Iterator<Item = &str> {
        let location = store.location();
        self.going.iter().filter(move |copy| copy.store.location() == location).map(|copy| copy.file.as_str())
    }
}

/// Work that failed is done again.
pub(super) fn retry(s: &mut Session) {
    for copy in s.recovery.apart.going.iter_mut().chain(kept::copies_mut(&mut s.recovery.unflushed)) {
        copy.due = true;
    }
}

impl Recovery {
    /// Leaves the removal of copies that no document needs any more to [`copy_work`], which the app then has to run on
    /// another thread. When the app closes, it waits for that work for `closing` at most. What is not removed by then is
    /// offered by the next launch.
    pub fn work_apart(&mut self, closing: Duration) {
        self.apart.closing = Some(closing);
    }
}

/// What is done to a copy.
enum Work {
    Remove,
    /// Its details name the saved files, unless a later save changed them since the work was taken: `generation`
    /// ([`Kept::generation`]) is then no longer `taken`.
    Name {
        files: Vec<FileVersion>,
        generation: Arc<AtomicU64>,
        taken: u64,
    },
}

/// Whose area a copy is in.
enum Area {
    /// The session's, with what holds it, if the store has that.
    Own(Option<WeakHold>),
    /// One that the session left, or that an app left which is gone.
    Left,
}

struct Task {
    /// The copy's name in the store.
    file: String,
    area: Area,
    work: Work,
}

impl Task {
    fn run(&self, store: &dyn RecoveryStore) -> Result<(), String> {
        match &self.work {
            Work::Remove => {
                unless_gone(store, &self.file, self.holding(store, || remove_copy_files(store, &self.file)))?;
                if matches!(self.area, Area::Left) {
                    self.tidy(store);
                }
                Ok(())
            }
            Work::Name { files, generation, taken } => self.holding(store, || {
                kept::name_files(store, &self.file, files, || {
                    let turn = turn(store);
                    if generation.load(Ordering::SeqCst) != *taken {
                        return Err("a later save changed the files".into());
                    }
                    Ok(turn)
                })
            }),
        }
    }

    /// Runs `work` while the copy's area is held, as [`super::holding`] does.
    fn holding(&self, store: &dyn RecoveryStore, work: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let Area::Own(hold) = &self.area else { return holding_left(store, &self.file, work) };
        let hold = hold.as_ref().and_then(Weak::upgrade);
        let (area, _) = self.file.split_once('/').ok_or("not a recovery copy name")?;
        require_mutable(store, area, hold.as_ref())?;
        work()
    }

    /// The area that the copy was in goes too once no copy is left there. Only a lock shows that no running app has the
    /// area. The next list tidies an area that stays.
    fn tidy(&self, store: &dyn RecoveryStore) {
        let Some((area, _)) = self.file.split_once('/').filter(|(area, _)| store.in_folder() && store.made(area)) else { return };
        if let Ok(Lock::Held(hold)) = store.lock(area)
            && let Err(e) = tidy_in(|| turn_within(store, Duration::ZERO), store, area, vec![hold])
        {
            log::warn!("Could not clean up recovery data: {e}");
        }
    }
}

/// Work on copies of one store, for another thread ([`copy_work`]).
pub struct CopyWork {
    store: Arc<dyn RecoveryStore>,
    tasks: Vec<Task>,
    /// The store is busy until this is dropped.
    busy: Arc<()>,
}

impl CopyWork {
    /// Does the work. This waits for the store.
    pub fn run(self) -> CopyWorkDone {
        let Self { store, tasks, busy } = self;
        let results = tasks.into_iter().map(|task| (task.run(store.as_ref()), task)).collect();
        CopyWorkDone { store, results, busy }
    }

    fn is_for(&self, store: &dyn RecoveryStore) -> bool {
        self.store.location() == store.location()
    }
}

/// What came of [`CopyWork`].
pub struct CopyWorkDone {
    store: Arc<dyn RecoveryStore>,
    results: Vec<(Result<(), String>, Task)>,
    busy: Arc<()>,
}

impl CopyWorkDone {
    /// The session forgets the copies that are gone. It keeps the ones that could not be removed, and the next
    /// [`super::heartbeat`] has them tried again.
    pub fn finish(self, s: &mut Session) {
        let Self { store, results, busy } = self;
        let location = store.location();
        // Another thread that has not finished can still remove a copy with the same name. No new copy gets that name
        // before it has, so the removal is done once more.
        let shared = s.recovery.apart.busy.iter().filter(|(at, work)| *at == location && work.strong_count() > 0).count() > 1;
        for (result, Task { file, work, .. }) in results {
            match (result, work) {
                (Ok(()), Work::Remove) if shared => {
                    s.recovery.apart.going.iter_mut().filter(|copy| copy.is(store.as_ref(), &file)).for_each(|copy| copy.due = true);
                }
                (Ok(()), Work::Remove) => s.recovery.apart.going.retain(|copy| !copy.is(store.as_ref(), &file)),
                (Ok(()), Work::Name { files, .. }) => kept::named(s, store.as_ref(), &file, &files),
                // A later save changed the files, and the work for that save names them.
                (Err(_), Work::Name { generation, taken, .. }) if generation.load(Ordering::SeqCst) != taken => {}
                (Err(e), _) => log::warn!("Could not clean up recovery copy {file}: {e}"),
            }
        }
        // The store is free for the next work.
        drop(busy);
    }
}

/// The work that can be done now, for each store on its own. Empty in a session that does it at once. A copy that a
/// job still writes waits until that job is done ([`super::RecoveryJob`]), and the work for a store waits until the
/// work handed out for it before is done.
pub fn copy_work(s: &mut Session) -> Vec<CopyWork> {
    take(s, false)
}

/// Whether any of this work is left, also what another thread does now and what waits to be tried again
/// ([`super::heartbeat`]).
pub fn copy_work_is_left(s: &Session) -> bool {
    s.recovery.apart.on() && (!s.recovery.apart.going.is_empty() || kept::unnamed(s).next().is_some())
}

/// [`copy_work`], with `all` also what was tried before and what another thread has not finished. Both threads can
/// then remove the same copy.
fn take(s: &mut Session, all: bool) -> Vec<CopyWork> {
    if !s.recovery.apart.on() {
        return vec![];
    }
    s.recovery.apart.busy.retain(|(_, busy)| busy.strong_count() > 0);
    let found: Vec<(Kept, Work)> = {
        let apart = &s.recovery.apart;
        let free = |copy: &Kept| all || copy.due && !apart.busy.iter().any(|(location, _)| *location == copy.store.location());
        let names = kept::unnamed(s).filter(|(copy, _)| free(copy)).map(|(copy, files)| {
            let generation = copy.generation.clone();
            let taken = generation.load(Ordering::SeqCst);
            (copy.clone(), Work::Name { files: files.to_vec(), generation, taken })
        });
        let going = apart.going.iter().filter(|copy| free(copy) && slot_of(s, copy.store.as_ref(), &copy.file).is_none());
        names.chain(going.map(|copy| (copy.clone(), Work::Remove))).collect()
    };
    let mut out: Vec<CopyWork> = vec![];
    for (copy, work) in found {
        let own = s.recovery.own.as_ref().filter(|own| own.store.location() == copy.store.location());
        let own = own.filter(|own| copy.file.split_once('/').is_some_and(|(area, _)| own.area == area));
        let area = own.map_or(Area::Left, |own| Area::Own(own.hold.as_ref().map(Arc::downgrade)));
        for waiting in s.recovery.apart.going.iter_mut().chain(kept::copies_mut(&mut s.recovery.unflushed)) {
            waiting.due &= !waiting.is(copy.store.as_ref(), &copy.file);
        }
        let task = Task { file: copy.file, area, work };
        match out.iter_mut().find(|work| work.is_for(copy.store.as_ref())) {
            Some(work) => work.tasks.push(task),
            None => {
                let busy = Arc::new(());
                s.recovery.apart.busy.push((copy.store.location(), Arc::downgrade(&busy)));
                out.push(CopyWork { store: copy.store, tasks: vec![task], busy });
            }
        }
    }
    out
}

/// Does all the work that waits, for an app that is about to close. This waits for `left` at most, and the time that it
/// took comes off it. The store that the session has its area in goes first: one that does not answer holds back the
/// stores after it.
pub(super) fn run_within(s: &mut Session, left: &mut Duration) {
    close_within(s, false, left);
}

/// Gives up the session's area ([`super::release`]) after the work that waits for the same store, and waits for all of
/// it as long as the app asked for ([`Recovery::work_apart`]).
pub(super) fn release(s: &mut Session) {
    let mut left = s.recovery.apart.closing.unwrap_or_default();
    close_within(s, true, &mut left);
}

/// [`run_within`], or [`release`] with `gives_up`. An app that closes can ask for this more than once. It waits only once
/// for a store that does not answer, unless it has an area again.
fn close_within(s: &mut Session, gives_up: bool, left: &mut Duration) {
    if s.recovery.own.is_none() && s.recovery.apart.closes.strong_count() > 0 {
        return;
    }
    let work = take(s, true);
    let store = s.recovery.own.as_ref().map(|own| own.store.clone());
    let (here, elsewhere): (Vec<_>, Vec<_>) = work.into_iter().partition(|work| store.as_ref().is_some_and(|store| work.is_for(store.as_ref())));
    let given_up = if gives_up { s.recovery.own.take() } else { None };
    let own: Option<(Own, Vec<String>)> = given_up.map(|own| {
        let kept = kept::kept_in(s, own.store.as_ref(), &own.area);
        (own, kept)
    });
    if own.is_none() && here.is_empty() && elsewhere.is_empty() {
        return;
    }
    let closes = Arc::new(());
    s.recovery.apart.closes = Arc::downgrade(&closes);
    let close = move || {
        let mut done: Vec<CopyWorkDone> = here.into_iter().map(CopyWork::run).collect();
        if let Some((own, kept)) = own {
            give_up(own, &kept);
        }
        done.extend(elsewhere.into_iter().map(CopyWork::run));
        drop(closes);
        Some(done)
    };
    match kept::within(left, close) {
        Some(done) => done.into_iter().for_each(|done| done.finish(s)),
        None => log::warn!("The recovery folder did not answer in time. The next launch can offer copies that are not needed any more."),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};

    use serde_json::{Value, json};
    use vectorcraft_testkit::TempDir;

    use super::*;
    use crate::cmd::recovery::{DOC_EXT, FolderStore, Hold, MemoryStore, forget_all, heartbeat, heartbeat_work, jobs, list_within, save_within};

    /// Longer than any test takes.
    const LONG: Duration = Duration::from_secs(600);

    /// A store in memory whose first removal of a copy says that it began and then waits until the test lets it go on.
    struct Held {
        memory: MemoryStore,
        first: Mutex<Option<(Sender<()>, Receiver<()>)>>,
        /// It removes no copy.
        refuses: AtomicBool,
    }

    impl RecoveryStore for Held {
        fn list(&self) -> Result<Vec<String>, String> {
            self.memory.list()
        }
        fn read(&self, name: &str) -> Result<Vec<u8>, String> {
            self.memory.read(name)
        }
        fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
            self.memory.write(name, bytes)
        }
        fn remove(&self, name: &str) -> Result<(), String> {
            if name.ends_with(DOC_EXT) {
                if self.refuses.load(Ordering::SeqCst) {
                    return Err("read-only".into());
                }
                let first = self.first.lock().unwrap().take();
                if let Some((began, go)) = first {
                    began.send(()).unwrap();
                    // A test that ended lets it go on too.
                    let _ = go.recv();
                }
            }
            self.memory.remove(name)
        }
        fn location(&self) -> String {
            format!("memory:{self:p}")
        }
        fn lock(&self, area: &str) -> Result<Lock, String> {
            self.memory.lock(area)
        }
        fn announce(&self, area: &str) -> Option<Hold> {
            self.memory.announce(area)
        }
        fn announced(&self, area: &str) -> Option<bool> {
            self.memory.announced(area)
        }
        fn now(&self) -> Option<i64> {
            self.memory.now()
        }
    }

    /// A store that answers.
    fn answering(memory: MemoryStore) -> Arc<Held> {
        Arc::new(Held { memory, first: Mutex::new(None), refuses: AtomicBool::new(false) })
    }

    /// A store whose first removal waits, what tells that it began, and what lets it go on.
    fn held() -> (Arc<Held>, Receiver<()>, Sender<()>) {
        let ((began, begins), (go, goes)) = (channel(), channel());
        let store = Held { memory: MemoryStore::default(), first: Mutex::new(Some((began, goes))), refuses: AtomicBool::new(false) };
        (Arc::new(store), begins, go)
    }

    pub(in crate::cmd::recovery) fn run(s: &mut Session, command: &str, params: Value) -> Value {
        s.execute(command, &params).unwrap_or_else(|e| panic!("{command} {params}: {e}"))
    }

    pub(in crate::cmd::recovery) fn draw(s: &mut Session) {
        run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}));
    }

    /// Names the saved files in the only copy that waits for it, also while another thread has older work on it.
    #[cfg(unix)]
    pub(in crate::cmd::recovery) fn finish_all_naming_work(s: &mut Session) {
        let mut work = take(s, true);
        assert_eq!(work.len(), 1);
        let done = work.remove(0).run();
        assert!(matches!(done.results.as_slice(), [(Ok(()), Task { work: Work::Name { .. }, .. })]));
        done.finish(s);
    }

    /// An app with its copies in `store` and one document, which has a file in `folder` and a change since that its
    /// recovery copy holds.
    fn app(store: &Arc<Held>, folder: &Path) -> Session {
        let mut s = Session::new();
        s.recovery.set_store(store.clone());
        s.recovery.work_apart(LONG);
        run(&mut s, "file.new", json!({"width": 50, "height": 50}));
        draw(&mut s);
        run(&mut s, "document.save", json!({"path": folder.join("doc.vectorcraft")}));
        draw(&mut s);
        run(&mut s, "file.recovery.save", json!({}));
        assert_eq!(copies(store).len(), 1);
        s
    }

    fn copies(store: &Arc<Held>) -> Vec<String> {
        store.list().unwrap().iter().filter_map(|name| name.strip_suffix(DOC_EXT)).map(str::to_string).collect()
    }

    /// Does the work that waits → for how many stores there was some.
    fn work(s: &mut Session) -> usize {
        let all = copy_work(s);
        let stores = all.len();
        for work in all {
            work.run().finish(s);
        }
        stores
    }

    /// The list does not wait for a writer that does not end. The empty area of a gone app stays until the next list.
    #[test]
    fn a_list_leaves_an_empty_area_while_another_writer_has_the_turn() {
        let store = answering(MemoryStore::default());
        let mut s = Session::new();
        s.recovery.set_store(store.clone());
        let empty = "gone/heartbeat";
        store.write(empty, b"0").unwrap();
        let writes = turn(store.as_ref());
        let listed = list_within(&mut s, Duration::ZERO).unwrap();
        assert_eq!((&listed["copies"], store.read(empty).is_ok()), (&json!([]), true));
        drop(writes);
        run(&mut s, "file.recovery.list", json!({}));
        assert!(store.read(empty).is_err());
    }

    /// While the removal of a copy waits for the store, the copy can't be restored or discarded by its name.
    #[test]
    fn a_copy_waiting_for_removal_is_absent_by_name() {
        let files = TempDir::new("apart-named");
        let (store, began, go) = held();
        let mut s = app(&store, &files);
        let file = copies(&store).remove(0);
        run(&mut s, "document.save", json!({}));
        let removal = copy_work(&mut s).remove(0);
        let worker = std::thread::spawn(move || removal.run());
        began.recv().unwrap();

        let params = json!({"file": file});
        for command in ["file.recovery.restore", "file.recovery.discard"] {
            let error = s.execute(command, &params).unwrap_err();
            assert!(error.to_string().contains(&format!("no recovery copy `{file}`")), "{error}");
        }

        go.send(()).unwrap();
        worker.join().unwrap().finish(&mut s);
        assert!(copies(&store).is_empty());
    }

    /// A save is done while the removal of the copy waits for the store. The copy is not listed meanwhile. Changes made
    /// then go into a copy with another name, which the removal leaves, and the store gets no second thread.
    #[test]
    fn a_save_does_not_wait_for_the_removal_of_the_copy() {
        let files = TempDir::new("apart-save");
        let (store, began, go) = held();
        let mut s = app(&store, &files);
        let old = copies(&store);
        run(&mut s, "document.save", json!({}));
        assert!(!s.doc().unwrap().has_unsaved_work());
        let all = copy_work(&mut s);
        assert_eq!((all.len(), copies(&store)), (1, old.clone()));
        let worker = std::thread::spawn(move || all.into_iter().map(CopyWork::run).collect::<Vec<_>>());
        began.recv().unwrap();

        assert_eq!(run(&mut s, "file.recovery.list", json!({}))["copies"], json!([]));
        draw(&mut s);
        run(&mut s, "file.recovery.save", json!({}));
        let new = s.doc().unwrap().recovery.as_ref().unwrap().file.clone();
        assert_ne!(old[0], new);
        // The heartbeat makes the removal due again.
        heartbeat(&mut s);
        assert!(s.recovery.apart.going[0].due);
        assert!(copy_work(&mut s).is_empty(), "the store has not answered");

        go.send(()).unwrap();
        for done in worker.join().unwrap() {
            done.finish(&mut s);
        }
        assert_eq!((copies(&store), work(&mut s)), (vec![new], 0));
    }

    /// A copy that a job still has to write is removed only once that job is done.
    #[test]
    fn a_copy_that_a_job_writes_is_not_removed() {
        for written in [false, true] {
            let files = TempDir::new("apart-job");
            let store = answering(MemoryStore::default());
            let mut s = app(&store, &files);
            draw(&mut s);
            let shared: Arc<dyn RecoveryStore> = store.clone();
            let job = jobs(&mut s, &shared).unwrap().0.remove(0);
            if written {
                job.write().unwrap();
            }
            run(&mut s, "document.save", json!({}));
            assert_eq!((work(&mut s), copies(&store).len()), (0, 1), "written: {written}");
            job.write().unwrap();
            job.finish(&mut s);
            assert_eq!((work(&mut s), copies(&store).len()), (1, 0), "written: {written}");
        }
    }

    /// A copy that could not be removed is still not listed, and the next heartbeat has it removed.
    #[test]
    fn a_removal_that_failed_is_done_again() {
        let files = TempDir::new("apart-fails");
        let store = answering(MemoryStore::default());
        let mut s = app(&store, &files);
        store.refuses.store(true, Ordering::SeqCst);
        run(&mut s, "document.save", json!({}));
        assert_eq!((work(&mut s), work(&mut s), copies(&store).len()), (1, 0, 1), "once until the heartbeat");
        assert_eq!(run(&mut s, "file.recovery.list", json!({}))["copies"], json!([]));
        store.refuses.store(false, Ordering::SeqCst);
        heartbeat(&mut s);
        assert_eq!((work(&mut s), copies(&store).len()), (1, 0));
    }

    /// A removal that failed is done again at the next heartbeat also while the one before still waits for another folder.
    #[test]
    fn a_removal_that_failed_is_done_again_while_another_folder_does_not_answer() {
        let files = TempDir::new("apart-other-folder");
        let (before, store) = (answering(MemoryStore::default()), answering(MemoryStore::default()));
        let mut s = app(&before, &files);
        // Nothing runs it, as on a thread that waits for an answer of the folder `before`.
        let waits = heartbeat_work(&mut s).unwrap();
        s.recovery.set_store(store.clone());
        draw(&mut s);
        run(&mut s, "file.recovery.save", json!({}));
        assert_eq!(copies(&store).len(), 1);
        store.refuses.store(true, Ordering::SeqCst);
        run(&mut s, "document.save", json!({}));
        work(&mut s);
        store.refuses.store(false, Ordering::SeqCst);
        assert_eq!((work(&mut s), copies(&store).len()), (0, 1), "once until the heartbeat");
        assert!(heartbeat_work(&mut s).is_none(), "a second heartbeat");
        assert_eq!((work(&mut s), copies(&store).len()), (1, 0));
        drop(waits);
    }

    /// A session that has no other thread for the work removes the copy as it saves.
    #[test]
    fn a_session_without_another_thread_removes_the_copy_at_once() {
        let files = TempDir::new("apart-off");
        let store = answering(MemoryStore::default());
        let mut s = app(&store, &files);
        s.recovery.apart.closing = None;
        run(&mut s, "document.save", json!({}));
        assert_eq!((copies(&store).len(), work(&mut s)), (0, 0));
    }

    /// Nothing is left of an app that closes with nothing unsaved, also when a removal was still waiting or had been
    /// handed out to a thread that never ran it.
    #[test]
    fn an_app_that_closes_leaves_no_copies() {
        for (case, memory) in
            [("locks", MemoryStore::default()), ("heartbeats", MemoryStore::without_locks()), ("announcements", MemoryStore::announcing())]
        {
            let files = TempDir::new("apart-close");
            let store = answering(memory);
            let mut s = app(&store, &files);
            run(&mut s, "document.save", json!({}));
            let handed_out = copy_work(&mut s);
            assert_eq!(handed_out.len(), 1, "{case}");
            forget_all(&mut s);
            let names = store.list().unwrap();
            assert!(names.is_empty(), "{case}: {names:?}");
        }
    }

    /// An app that closes goes on when the store does not answer in the time that it gave. Once it has given up its area,
    /// it does not ask such a store again.
    #[test]
    fn an_app_that_closes_does_not_wait_for_a_store_that_does_not_answer() {
        for ends_session in [false, true] {
            let files = TempDir::new("apart-stuck");
            let (store, began, go) = held();
            let mut s = app(&store, &files);
            run(&mut s, "document.save", json!({}));
            let mut left = Duration::from_millis(20);
            s.recovery.work_apart(left);
            if ends_session {
                run_within(&mut s, &mut left);
                assert_eq!(left, Duration::ZERO);
            } else {
                forget_all(&mut s);
            }
            began.recv().unwrap();
            if !ends_session {
                // Only the first removal of this store waits, so a second one would remove the copy.
                s.recovery.work_apart(LONG);
                forget_all(&mut s);
            }
            assert_eq!(copies(&store).len(), 1, "the end of the session: {ends_session}");
            drop(go);
        }
    }

    /// A recovery folder that does not answer a writer holds up the writers of that folder and no others.
    #[test]
    fn the_writers_of_each_store_take_their_own_turns() {
        let (stuck, other) = (FolderStore::new("apart-stuck-folder"), FolderStore::new("apart-other-folder"));
        let turn = turn(&stuck);
        let free = |store: &FolderStore| turn_within(store, Duration::ZERO).is_ok();
        assert_eq!((free(&stuck), free(&other)), (false, true));
        drop(turn);
        assert!(free(&stuck));
    }

    /// The end of the session removes a copy that another thread is still at. No new copy gets its name before that
    /// thread is done, so that thread removes none that is needed.
    #[test]
    fn a_late_removal_leaves_the_newer_copy() {
        let files = TempDir::new("apart-late");
        let (store, began, go) = held();
        let mut s = app(&store, &files);
        run(&mut s, "document.save", json!({}));
        let late = copy_work(&mut s).remove(0);
        let worker = std::thread::spawn(move || late.run());
        began.recv().unwrap();
        let mut left = LONG;
        save_within(&mut s, &mut left).unwrap();
        assert!(copies(&store).is_empty());

        draw(&mut s);
        run(&mut s, "file.recovery.save", json!({}));
        let new = copies(&store);
        go.send(()).unwrap();
        worker.join().unwrap().finish(&mut s);
        work(&mut s);
        assert_eq!((copies(&store), new.len()), (new, 1));
        assert!(s.recovery.apart.going.is_empty());
    }
}
