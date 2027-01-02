//! Flushing the folder of a file that is already written and in place, for a bounded time.
//!
//! Opening a folder can take forever: macOS may leave `open` of a folder unanswered while files in
//! that folder open and rename normally, and a network share whose server is gone does the same to
//! `fsync`. The flush therefore runs on a thread of its own, and [`flush_folder`] waits for it for a
//! bounded time, [`FLUSH_WAIT`] after a write. In a test build the wait for a real flush has no limit.

use std::collections::BTreeMap;
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt as _;
#[cfg(any(test, feature = "test-access"))]
use std::sync::Condvar;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use crate::unflushed::{self, Unflushed};

/// How long a write waits for the flush of its folder.
pub(crate) const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// Flushes one folder. `false` when its path named another folder by the time it was opened, and
/// that one was flushed.
type Flush = Arc<dyn Fn() -> io::Result<bool> + Send + Sync>;

/// Which folder a flush is for: the folder itself, by its device and inode, whatever path leads to
/// it. A folder put where another was is another folder.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FolderId {
    dev: u64,
    ino: u64,
}

impl From<&Metadata> for FolderId {
    fn from(folder: &Metadata) -> Self {
        Self { dev: folder.dev(), ino: folder.ino() }
    }
}

/// The folders with a flush that was given up on, until such a flush answers. Each holds the flush
/// of the last write that went without one. The folder is flushed for that write after that answer.
type Silent = BTreeMap<FolderId, Option<Flush>>;

static SILENT: Mutex<Silent> = Mutex::new(BTreeMap::new());

/// For each folder, the writes into it that no flush has covered yet.
static UNFLUSHED: Mutex<BTreeMap<FolderId, Vec<Unflushed>>> = Mutex::new(BTreeMap::new());

/// Notified when a silent folder answers again.
#[cfg(any(test, feature = "test-access"))]
static SETTLED: Condvar = Condvar::new();

fn silent() -> MutexGuard<'static, Silent> {
    SILENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Flushes `folder`, which `open` opens, and returns the answer when it comes within `wait`: `true`
/// only when `folder` itself has been flushed.
///
/// Past that time this is `Ok(false)`, as the folder is not known to be flushed: the files in it are
/// whole, but a power failure or system crash can still undo a rename or creation the folder has
/// not stored. The flush is left running. Until it answers, further calls for the same folder
/// return `Ok(false)` at once without starting another. After it answers, the folder is flushed
/// again for the last of them, through the handle that is already open: a folder that was renamed or replaced
/// meanwhile is still the one that is flushed. Where the first flush failed, opened another folder
/// or was already closing it when it was given up on, the `open` of the last call is used instead.
/// Late answers are not reported. [`crate::noting_unflushed`] gives what tells whether the folder has
/// been flushed since a call that returned anything but `Ok(true)`: any flush of it that starts after
/// that call and works counts.
///
/// Calls at the same time can each start a flush and give up on it. The first of those flushes to
/// answer is enough: once the folder has been flushed again for the calls in between, the next call
/// starts a flush and waits for it, although another one may still be stuck.
///
/// Where `open` gives another folder, one put in place of `folder` since the write, that one is
/// flushed and this is `Ok(false)`: no path to `folder` is known any more.
///
/// Where the system starts no thread, the folder is flushed on the calling thread, for as long as
/// that takes.
///
/// In a test build, a `wait` other than zero has no limit for a real flush, and a folder that is silent
/// answers first. The flushes that stand in for a real one keep their own waits.
pub(crate) fn flush_folder(folder: FolderId, wait: Duration, open: impl Fn() -> io::Result<File> + Send + Sync + 'static) -> io::Result<bool> {
    #[cfg(feature = "test-access")]
    if FAIL_NEXT_FLUSH.replace(false) {
        return flush_within(folder, Duration::MAX, Arc::new(|| Err::<bool, _>(io::Error::other(INJECTED_FAILURE))));
    }
    #[cfg(feature = "test-access")]
    if let Some((wait, held)) = held_flush(folder) {
        return flush_within(folder, wait, held);
    }
    #[cfg(test)]
    if let Some((wait, injected)) = tests::INJECTED.with_borrow(Clone::clone) {
        return flush_within(folder, wait, injected);
    }
    #[cfg(any(test, feature = "test-access"))]
    let wait = if wait.is_zero() { Wait::AtMost(wait) } else { Wait::UntilItAnswers };
    flush_within(folder, wait, Arc::new(flush_opened(folder, open)))
}

/// How long a call waits for the flush of a folder.
enum Wait {
    /// For this long. A folder that is silent already is not waited for.
    AtMost(Duration),
    /// For as long as the disk takes, and before that for a silent folder to answer.
    #[cfg(any(test, feature = "test-access"))]
    UntilItAnswers,
}

impl From<Duration> for Wait {
    fn from(limit: Duration) -> Self {
        Self::AtMost(limit)
    }
}

impl Wait {
    /// The longest wait for a flush that has been started.
    fn limit(&self) -> Duration {
        match self {
            Self::AtMost(limit) => *limit,
            #[cfg(any(test, feature = "test-access"))]
            Self::UntilItAnswers => Duration::MAX,
        }
    }
}

/// Waits until `folder` is not in `silent`, and returns the lock.
#[cfg(any(test, feature = "test-access"))]
fn settled(folder: FolderId, silent: MutexGuard<'static, Silent>) -> MutexGuard<'static, Silent> {
    let waits = |silent: &mut Silent| {
        let waits = silent.contains_key(&folder);
        #[cfg(test)]
        if waits {
            tests::waiting();
        }
        waits
    };
    SETTLED.wait_while(silent, waits).unwrap_or_else(PoisonError::into_inner)
}

#[cfg(feature = "test-access")]
const INJECTED_FAILURE: &str = "injected folder flush failure";

#[cfg(feature = "test-access")]
thread_local! {
    static FAIL_NEXT_FLUSH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes the next folder flush on this thread fail.
#[cfg(feature = "test-access")]
pub fn fail_next_folder_flush() {
    FAIL_NEXT_FLUSH.set(true);
}

/// The folders whose flushes a [`HeldFolder`] holds.
#[cfg(feature = "test-access")]
static HELD: Mutex<BTreeMap<FolderId, Arc<Gate>>> = Mutex::new(BTreeMap::new());

/// What the flushes that a [`HeldFolder`] holds wait for.
#[cfg(feature = "test-access")]
#[derive(Default)]
struct Gate {
    /// Whether they work, once that is given.
    works: Mutex<Option<bool>>,
    given: Condvar,
}

/// The flush that stands in for one of `folder` while there is a [`HeldFolder`] for it, and how long a write
/// waits for that one.
#[cfg(feature = "test-access")]
fn held_flush(folder: FolderId) -> Option<(Duration, Flush)> {
    let gate = HELD.lock().unwrap_or_else(PoisonError::into_inner).get(&folder)?.clone();
    if gate.works.lock().unwrap_or_else(PoisonError::into_inner).is_some() {
        return Some((Duration::MAX, Arc::new(|| io::Result::Ok(true))));
    }
    let held = move || {
        let works = gate.works.lock().unwrap_or_else(PoisonError::into_inner);
        let works = gate.given.wait_while(works, |works| works.is_none()).unwrap_or_else(PoisonError::into_inner);
        if *works == Some(true) { Ok(true) } else { Err(io::Error::other(INJECTED_FAILURE)) }
    };
    Some((Duration::ZERO, Arc::new(held)))
}

/// A folder whose flushes, on every thread, do not answer until [`Self::answer`] or the end of this value.
/// A write into it returns at once, as one whose folder does not answer in time.
#[cfg(feature = "test-access")]
pub struct HeldFolder {
    folder: FolderId,
    gate: Arc<Gate>,
}

#[cfg(feature = "test-access")]
impl HeldFolder {
    /// Holds the flushes of the folder at `path`.
    pub fn new(path: &std::path::Path) -> io::Result<Self> {
        let (folder, gate) = (FolderId::from(&std::fs::metadata(path)?), Arc::<Gate>::default());
        HELD.lock().unwrap_or_else(PoisonError::into_inner).insert(folder, gate.clone());
        Ok(Self { folder, gate })
    }

    /// Lets the flushes that it holds work, or fail unless they work (`works`), and waits until the folder
    /// answers again. From then on each write waits for its flush, which works.
    pub fn answer(&self, works: bool) {
        self.let_go(works);
        drop(settled(self.folder, silent()));
    }

    fn let_go(&self, works: bool) {
        self.gate.works.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(works);
        self.gate.given.notify_all();
    }
}

#[cfg(feature = "test-access")]
impl Drop for HeldFolder {
    fn drop(&mut self) {
        HELD.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.folder);
        self.let_go(true);
    }
}

/// A flush of `folder`, which `open` opens. Once `open` has given that folder, each further run
/// flushes it through the same handle.
fn flush_opened(folder: FolderId, open: impl Fn() -> io::Result<File>) -> impl Fn() -> io::Result<bool> {
    let opened = OnceLock::new();
    move || {
        // Looked up again for a handle that is already open: after its volume was removed by force,
        // the flush alone may still report success.
        let reaches = |handle: &File| io::Result::Ok(FolderId::from(&handle.metadata()?) == folder);
        if let Some(handle) = opened.get() {
            rustix::fs::fsync(handle)?;
            return reaches(handle);
        }
        let handle = open()?;
        let same = reaches(&handle)?;
        rustix::fs::fsync(&handle)?;
        if same {
            opened.get_or_init(|| handle);
        }
        Ok(same)
    }
}

/// Runs `flush` and returns its answer. When it works and reaches `folder`, the writes into that folder
/// that came before it count as flushed.
fn run_flush(folder: FolderId, flush: &Flush) -> io::Result<bool> {
    let writes = UNFLUSHED.lock().unwrap_or_else(PoisonError::into_inner).get(&folder).cloned().unwrap_or_default();
    let result = flush();
    if matches!(result, Ok(true)) {
        writes.iter().for_each(Unflushed::mark_flushed);
        let mut unflushed = UNFLUSHED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(writes) = unflushed.get_mut(&folder) {
            writes.retain(|write| !write.flushed());
            if writes.is_empty() {
                unflushed.remove(&folder);
            }
        }
    }
    result
}

/// [`flush_folder`] with `flush`, waiting as `wait` says.
fn flush_within(folder: FolderId, wait: impl Into<Wait>, flush: Flush) -> io::Result<bool> {
    let write = Unflushed::default();
    {
        let mut unflushed = UNFLUSHED.lock().unwrap_or_else(PoisonError::into_inner);
        unflushed.retain(|_, writes| {
            writes.retain(Unflushed::is_shared);
            !writes.is_empty()
        });
        unflushed.entry(folder).or_default().push(write.clone());
    }
    let flushed = flush_for(folder, &wait.into(), flush);
    if !matches!(flushed, Ok(true)) {
        unflushed::note(write);
    }
    flushed
}

/// [`flush_within`] for a write that is in [`UNFLUSHED`] already.
fn flush_for(folder: FolderId, wait: &Wait, flush: Flush) -> io::Result<bool> {
    {
        let mut silent = silent();
        #[cfg(any(test, feature = "test-access"))]
        if matches!(wait, Wait::UntilItAnswers) {
            silent = settled(folder, silent);
        }
        if let Some(next) = silent.get_mut(&folder) {
            // The flush this one replaces is dropped after the lock is freed: it can hold a handle
            // to the silent folder, and closing that must not hold writes to other folders.
            let replaced = next.replace(flush);
            drop(silent);
            drop(replaced);
            return Ok(false);
        }
    }
    let (answer, answered) = mpsc::channel();
    // The flush is handed over whole: it holds the folder open once it has run, and closing the
    // folder can take as long as opening it, so no part of it may be left on the calling thread.
    let (hand_over, handed) = mpsc::channel::<Flush>();
    let started = start(move || {
        let Ok(flush) = handed.recv() else { return };
        let result = run_flush(folder, &flush);
        let flushed = matches!(result, Ok(true));
        // Kept only for writes that go without a flush. Otherwise the folder is closed before the
        // answer: a write waits for that too, and leaves nothing open on the volume.
        let given_up = silent().contains_key(&folder);
        let mut kept = (given_up && flushed).then_some(flush);
        // Sent under the lock, so an answer is either received or finds its folder in `SILENT`.
        let given_up = {
            let _silent = silent();
            answer.send(result).is_err()
        };
        if given_up {
            while let Some(next) = settle(folder) {
                // A flush that worked holds the folder open and reaches it wherever it is now.
                // Nobody waits for these answers.
                if !kept.as_ref().is_some_and(|flush| matches!(run_flush(folder, flush), Ok(true))) {
                    kept = matches!(run_flush(folder, &next), Ok(true)).then_some(next);
                }
            }
        }
    });
    if started.is_err() {
        return run_flush(folder, &flush);
    }
    // The thread waits for this. Were it gone, the wait below would report it.
    let _ = hand_over.send(flush);
    #[cfg(test)]
    tests::started();
    match answered.recv_timeout(wait.limit()) {
        Ok(result) => result,
        Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("the folder flush stopped")),
        Err(RecvTimeoutError::Timeout) => {
            let mut silent = silent();
            // The answer may have come between the timeout and the lock.
            if let Ok(result) = answered.try_recv() {
                return result;
            }
            silent.entry(folder).or_default();
            // Dropped under the lock: the flush then finds nobody waiting and settles its entry.
            drop(answered);
            Ok(false)
        }
    }
}

/// Runs `work` on a thread of its own.
fn start(work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    #[cfg(test)]
    if tests::NO_THREADS.get() {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    std::thread::Builder::new().name("vectorcraft-folder-flush".into()).spawn(work)?;
    Ok(())
}

/// Called when a flush of `folder` that was given up on has answered. When writes went without a
/// flush meanwhile, this is the flush of the last of them, and the folder stays in [`SILENT`] until
/// it has been flushed for them. Otherwise the folder is taken off: it answers again, even when
/// another flush of it that was given up on never does.
fn settle(folder: FolderId) -> Option<Flush> {
    let mut silent = silent();
    let next = silent.get_mut(&folder)?.take();
    if next.is_none() {
        silent.remove(&folder);
        #[cfg(any(test, feature = "test-access"))]
        SETTLED.notify_all();
    }
    next
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use vectorcraft_testkit::TempDir;

    use super::*;
    use crate::{noting_unflushed, parent_flushed, put_in_place, start_parent_flush, write_atomic, write_atomic_checked, write_new_with};

    thread_local! {
        /// Every folder flush started from this thread waits this long and runs this instead.
        pub(super) static INJECTED: RefCell<Option<(Duration, Flush)>> = const { RefCell::new(None) };
        /// No thread can be started from this thread for a folder flush.
        pub(super) static NO_THREADS: Cell<bool> = const { Cell::new(false) };
        /// How many folder flushes this thread has started since the last [`with_flush`] began.
        static STARTED: Cell<usize> = const { Cell::new(0) };
        /// Run once, after the next folder flush this thread starts and before it is waited for.
        static WHILE_RUNNING: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
        /// Run once, when this thread is about to wait for a silent folder. The lock of [`SILENT`] is held.
        static WHILE_WAITING: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// This thread waits for a silent folder.
    pub(super) fn waiting() {
        if let Some(work) = WHILE_WAITING.take() {
            work();
        }
    }

    /// A thread was started for a folder flush.
    pub(super) fn started() {
        STARTED.set(STARTED.get() + 1);
        if let Some(work) = WHILE_RUNNING.take() {
            work();
        }
    }

    /// Puts the hooks of this thread back when a test ends.
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            INJECTED.set(None);
            NO_THREADS.set(false);
            WHILE_RUNNING.set(None);
            WHILE_WAITING.set(None);
        }
    }

    /// `flush` as a flush that reaches its folder.
    fn reaching(flush: impl Fn() -> io::Result<()> + Send + Sync + 'static) -> Flush {
        Arc::new(move || flush().map(|()| true))
    }

    /// Runs `work` with `flush` in place of every folder flush, waiting `wait` for each.
    fn with_flush<T>(wait: Duration, flush: impl Fn() -> io::Result<()> + Send + Sync + 'static, work: impl FnOnce() -> T) -> T {
        let _reset = Reset;
        INJECTED.set(Some((wait, reaching(flush))));
        STARTED.set(0);
        work()
    }

    /// A flush that answers only once the returned sender is dropped, and how often it was run.
    fn blocked() -> (mpsc::Sender<()>, Arc<AtomicUsize>, impl Fn() -> io::Result<()> + Send + Sync + 'static) {
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = runs.clone();
        (release, runs, move || {
            counted.fetch_add(1, Ordering::SeqCst);
            let _ = gate.lock().unwrap_or_else(PoisonError::into_inner).recv();
            Ok(())
        })
    }

    /// A flush that works at once, and how often it was run.
    fn counted() -> (Arc<AtomicUsize>, impl Fn() -> io::Result<()> + Send + Sync + 'static) {
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = runs.clone();
        (runs, move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }

    fn denied() -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "flush refused"))
    }

    fn id(folder: &Path) -> FolderId {
        (&std::fs::metadata(folder).unwrap()).into()
    }

    fn is_silent(folder: &Path) -> bool {
        silent().contains_key(&id(folder))
    }

    fn wait_until_settled(folder: &Path) {
        drop(settled(id(folder), silent()));
    }

    #[test]
    fn a_folder_that_never_answers_does_not_hold_a_write() {
        let dir = TempDir::new("flush-silent");
        let other = TempDir::new("flush-silent-other");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        let (release, runs, flush) = blocked();
        with_flush(Duration::ZERO, flush, || {
            write_atomic(&path, b"first").unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"first");
            assert!(is_silent(&dir));
            // Every way of writing shares the one flush that is still pending.
            write_atomic(&path, b"second").unwrap();
            write_new_with(&dir.join("new.vectorcraft"), |f| io::Write::write_all(f, b"new")).unwrap();
            write_atomic_checked(&path, |f| io::Write::write_all(f, b"third"), |_| Ok(())).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"third");
            assert_eq!(std::fs::read(dir.join("new.vectorcraft")).unwrap(), b"new");
            assert_eq!(STARTED.get(), 1, "a silent folder got another flush");
        });
        // Another folder is still flushed, and its error reported.
        let error = with_flush(Duration::MAX, denied, || write_atomic(&other.join("doc.vectorcraft"), b"x")).unwrap_err();
        assert!(put_in_place(&error), "{error}");
        // Once the flush answers, it runs once more for the writes that did not start one, in place
        // of their own, and the next write flushes the folder itself.
        let (last, flush) = counted();
        with_flush(Duration::ZERO, flush, || write_atomic(&path, b"last")).unwrap();
        drop(release);
        wait_until_settled(&dir);
        assert_eq!((runs.load(Ordering::SeqCst), last.load(Ordering::SeqCst)), (2, 0));
        let error = with_flush(Duration::MAX, denied, || write_atomic(&path, b"fourth")).unwrap_err();
        assert!(put_in_place(&error), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"fourth");
    }

    /// A write that goes without its flush succeeds, but the folder counts as flushed only once a
    /// flush has reached it: not while it is silent, nor when its path led to another folder.
    #[test]
    fn a_folder_counts_as_flushed_only_when_a_flush_reached_it() {
        let dir = TempDir::new("flush-known");
        let path = dir.join("doc.txt");
        let flushed = || parent_flushed(&path);
        let (release, _runs, flush) = blocked();
        with_flush(Duration::ZERO, flush, || {
            write_atomic(&path, b"kept").unwrap();
            assert!(!flushed().unwrap(), "the folder is silent");
        });
        drop(release);
        wait_until_settled(&dir);
        assert!(!flush_within(id(&dir), Duration::MAX, Arc::new(|| Ok(false))).unwrap(), "another folder was flushed");
        let (runs, flush) = counted();
        assert!(with_flush(Duration::MAX, flush, flushed).unwrap());
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert!(with_flush(Duration::MAX, denied, flushed).is_err());
    }

    /// Whether the folder of each of `writes` has been flushed since.
    fn flushed(writes: &[Unflushed]) -> Vec<bool> {
        writes.iter().map(Unflushed::flushed).collect()
    }

    /// A write that went without its flush tells when the folder has been flushed since, also when the flush
    /// ran for a later write.
    #[test]
    fn a_write_tells_when_its_folder_was_flushed_late() {
        let dir = TempDir::new("flush-noted");
        let path = dir.join("doc.txt");
        let (release, _runs, flush) = blocked();
        let ((), writes) = noting_unflushed(|| {
            with_flush(Duration::ZERO, flush, || {
                write_atomic(&path, b"first").unwrap();
                write_atomic(&path, b"second").unwrap();
            });
        });
        assert_eq!(flushed(&writes), [false, false]);
        drop(release);
        wait_until_settled(&dir);
        assert_eq!(flushed(&writes), [true, true]);
        let ((), writes) = noting_unflushed(|| with_flush(Duration::MAX, || Ok(()), || write_atomic(&path, b"third").unwrap()));
        assert!(writes.is_empty(), "the folder answered in time");
        let (failed, writes) = noting_unflushed(|| with_flush(Duration::MAX, denied, || write_atomic(&path, b"fourth")));
        assert_eq!((failed.is_err(), flushed(&writes)), (true, vec![false]), "the flush failed in time");
        with_flush(
            Duration::ZERO,
            || Ok(()),
            || {
                NO_THREADS.set(true);
                write_atomic(&path, b"fifth")
            },
        )
        .unwrap();
        assert_eq!(flushed(&writes), [true]);
    }

    /// Without the folder there is no flush to wait for, and the write into it counts as not flushed.
    #[test]
    fn a_folder_that_is_not_found_is_noted() {
        let dir = TempDir::new("flush-not-found");
        let (gone, link) = (dir.join("gone/doc.txt"), dir.join("link.txt"));
        std::os::unix::fs::symlink(&gone, &link).unwrap();
        for path in [gone, link] {
            for flush in [parent_flushed, start_parent_flush] {
                let (answer, writes) = noting_unflushed(|| flush(&path));
                assert_eq!((answer.is_err(), flushed(&writes)), (true, vec![false]), "{path:?}");
            }
        }
    }

    #[test]
    fn a_write_whose_flush_fails_late_is_flushed_with_a_later_one() {
        let dir = TempDir::new("flush-noted-error");
        let path = dir.join("doc.txt");
        for (later, expected) in [(false, vec![false]), (true, vec![true, true])] {
            let (release, _runs, answer) = blocked();
            let ((), writes) = noting_unflushed(|| {
                with_flush(Duration::ZERO, move || answer().and_then(|()| denied()), || write_atomic(&path, b"first")).unwrap();
                if later {
                    with_flush(Duration::ZERO, || Ok(()), || write_atomic(&path, b"last")).unwrap();
                }
            });
            drop(release);
            wait_until_settled(&dir);
            assert_eq!(flushed(&writes), expected);
            if !later {
                with_flush(Duration::MAX, || Ok(()), || write_atomic(&path, b"next")).unwrap();
                assert_eq!(flushed(&writes), [true]);
            }
        }
    }

    #[cfg(feature = "test-access")]
    #[test]
    fn a_held_folder_answers_when_it_is_told_to() {
        let dir = TempDir::new("flush-held-folder");
        let path = dir.join("doc.txt");
        for works in [true, false] {
            let held = HeldFolder::new(&dir).unwrap();
            let (started, writes) = noting_unflushed(|| {
                write_atomic(&path, b"new").unwrap();
                start_parent_flush(&path)
            });
            assert!(!started.unwrap(), "the folder answered");
            held.answer(works);
            assert_eq!(flushed(&writes), [works, works]);
            assert!(parent_flushed(&path).unwrap(), "a later flush is held");
        }
    }

    #[test]
    fn a_late_error_is_followed_by_the_flush_of_the_last_write() {
        let dir = TempDir::new("flush-late-error");
        let path = dir.join("doc.txt");
        let (release, runs, answer) = blocked();
        with_flush(Duration::ZERO, move || answer().and_then(|()| denied()), || write_atomic(&path, b"first")).unwrap();
        let (last, flush) = counted();
        with_flush(Duration::MAX, flush, || write_atomic(&path, b"last")).unwrap();
        drop(release);
        wait_until_settled(&dir);
        assert_eq!((runs.load(Ordering::SeqCst), last.load(Ordering::SeqCst)), (1, 1));
    }

    #[test]
    fn the_last_write_flushes_a_folder_the_answered_flush_did_not_reach() {
        let dir = TempDir::new("flush-missed");
        let folder = id(&dir);
        let (release, runs, answer) = blocked();
        flush_within(folder, Duration::ZERO, Arc::new(move || answer().map(|()| false))).unwrap();
        let (last, flush) = counted();
        flush_within(folder, Duration::MAX, reaching(flush)).unwrap();
        drop(release);
        wait_until_settled(&dir);
        assert_eq!((runs.load(Ordering::SeqCst), last.load(Ordering::SeqCst)), (1, 1));
    }

    /// A test build waits for the disk without a limit, also for a flush that was started without waiting for it.
    /// A call that does not wait still returns at once.
    #[test]
    fn a_real_flush_has_no_limit_in_a_test_build() {
        for works in [true, false] {
            let dir = TempDir::new("flush-real");
            let (path, folder) = (dir.join("doc.txt"), id(&dir));
            std::fs::write(&path, b"new").unwrap();
            let (release, _runs, gate) = blocked();
            let opened = dir.to_path_buf();
            let slow = move || gate().and_then(|()| if works { File::open(&opened) } else { Err(io::ErrorKind::PermissionDenied.into()) });
            let (started, writes) = noting_unflushed(|| [flush_folder(folder, Duration::ZERO, slow), start_parent_flush(&path)]);
            assert_eq!(started.map(Result::unwrap), [false, false], "a call that does not wait waited");
            assert!(is_silent(&dir));
            // The earlier flush is held until the call waits for it.
            let _reset = Reset;
            WHILE_WAITING.set(Some(Box::new(move || drop(release))));
            assert!(parent_flushed(&path).unwrap(), "the earlier flush was not waited for");
            assert_eq!(flushed(&writes), [true, true]);
        }
        assert_eq!(Wait::UntilItAnswers.limit(), Duration::MAX);
    }

    /// A flush that runs again flushes the folder it opened, not the one its path names by then.
    #[test]
    fn a_flush_opens_its_folder_once() {
        let root = TempDir::new("flush-opened");
        let (here, moved) = (root.join("here"), root.join("moved"));
        std::fs::create_dir(&here).unwrap();
        let opens = Cell::new(0);
        let flush = flush_opened(id(&here), || {
            opens.set(opens.get() + 1);
            File::open(&here)
        });
        assert!(flush().unwrap());
        std::fs::rename(&here, &moved).unwrap();
        std::fs::create_dir(&here).unwrap();
        assert!(flush().unwrap(), "the folder now at its path was flushed instead");
        assert_eq!(opens.get(), 1);
    }

    /// A folder opened by its path after another took its place is not kept for the next run.
    #[test]
    fn a_flush_of_another_folder_does_not_stand_in_for_its_own() {
        let root = TempDir::new("flush-other");
        let (here, other) = (root.join("here"), root.join("other"));
        std::fs::create_dir(&here).unwrap();
        std::fs::create_dir(&other).unwrap();
        let path = RefCell::new(other);
        let flush = flush_opened(id(&here), || File::open(&*path.borrow()));
        assert!(!flush().unwrap());
        path.replace(here);
        assert!(flush().unwrap());
    }

    #[test]
    fn a_silent_folder_is_the_same_folder_through_a_link() {
        let root = TempDir::new("flush-silent-link");
        let (real, link) = (root.join("real"), root.join("link"));
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let (release, runs, flush) = blocked();
        with_flush(Duration::ZERO, flush, || {
            write_atomic(&link.join("doc.txt"), b"first").unwrap();
            write_atomic(&real.join("doc.txt"), b"second").unwrap();
            write_atomic_checked(&link.join("doc.txt"), |f| io::Write::write_all(f, b"third"), |_| Ok(())).unwrap();
            assert_eq!(STARTED.get(), 1, "the folder got another flush through its other path");
        });
        assert_eq!(std::fs::read(real.join("doc.txt")).unwrap(), b"third");
        drop(release);
        wait_until_settled(&real);
        assert_eq!(runs.load(Ordering::SeqCst), 2, "the pending flush, and one for the writes after it");
    }

    /// A folder at the path of a silent one is flushed itself, and does not take the place of the
    /// flush that still has to run for the silent one.
    #[test]
    fn a_folder_that_replaces_a_silent_one_is_flushed_itself() {
        let root = TempDir::new("flush-silent-replaced");
        let (here, moved) = (root.join("here"), root.join("moved"));
        std::fs::create_dir(&here).unwrap();
        let path = here.join("doc.txt");
        let (release, runs, flush) = blocked();
        with_flush(Duration::ZERO, flush, || {
            write_atomic(&path, b"first").unwrap();
            write_atomic(&path, b"second").unwrap();
        });
        std::fs::rename(&here, &moved).unwrap();
        std::fs::create_dir(&here).unwrap();
        let error = with_flush(Duration::MAX, denied, || write_atomic(&path, b"new folder")).unwrap_err();
        assert!(put_in_place(&error), "{error}");
        assert!(!is_silent(&here) && is_silent(&moved));
        drop(release);
        wait_until_settled(&moved);
        assert_eq!(runs.load(Ordering::SeqCst), 2, "the second write's flush was dropped");
    }

    /// Two writes at once can both give up on their flush. When one of the two answers, the folder
    /// is flushed for the next write, although the other flush is still stuck. The write of that one
    /// came after the flush that answered had begun, so it counts as flushed with the next one that
    /// works.
    #[test]
    fn a_folder_that_answers_again_is_flushed_although_another_flush_is_stuck() {
        let dir = TempDir::new("flush-one-of-two");
        let path = dir.join("doc.txt");
        let folder = id(&dir);
        let (release_first, _, first) = blocked();
        let (_release_second, _, second) = blocked();
        let (started, running) = mpsc::channel();
        let first = move || {
            started.send(()).unwrap();
            first()
        };
        let ((), writes) = noting_unflushed(|| {
            with_flush(Duration::ZERO, first, || {
                WHILE_RUNNING.set(Some(Box::new(move || {
                    running.recv().unwrap();
                    flush_within(folder, Duration::ZERO, reaching(second)).unwrap();
                })));
                write_atomic(&path, b"first").unwrap();
                assert_eq!(STARTED.get(), 2);
            });
        });
        drop(release_first);
        wait_until_settled(&dir);
        assert_eq!(flushed(&writes), [false, true], "the second flush gave up first");
        let error = with_flush(Duration::MAX, denied, || write_atomic(&path, b"next")).unwrap_err();
        assert!(put_in_place(&error), "{error}");
        with_flush(Duration::MAX, || Ok(()), || write_atomic(&path, b"last")).unwrap();
        assert_eq!(flushed(&writes), [true, true]);
    }

    /// Dropping a flush that never ran can close a handle to the silent folder, so it happens
    /// outside the lock that writes to other folders take. Under the lock this test never ends.
    #[test]
    fn a_replaced_flush_is_dropped_outside_the_lock() {
        struct Held(Arc<AtomicUsize>);
        impl Drop for Held {
            fn drop(&mut self) {
                drop(silent());
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let dir = TempDir::new("flush-replaced");
        let folder = id(&dir);
        let (release, _, flush) = blocked();
        flush_within(folder, Duration::ZERO, reaching(flush)).unwrap();
        let dropped = Arc::new(AtomicUsize::new(0));
        let held = Held(dropped.clone());
        let skipped = move || {
            let _ = &held;
            Ok(())
        };
        flush_within(folder, Duration::ZERO, reaching(skipped)).unwrap();
        flush_within(folder, Duration::ZERO, reaching(|| Ok(()))).unwrap();
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        drop(release);
        wait_until_settled(&dir);
    }

    /// Whoever drops a flush last closes the folder it opened, which can take forever. The write
    /// waiting for it must not be the one.
    #[test]
    fn a_running_flush_is_held_by_its_own_thread_only() {
        let dir = TempDir::new("flush-held");
        let itself = Arc::new(OnceLock::new());
        let holders = Arc::new(AtomicUsize::new(0));
        let flush = reaching({
            let (itself, holders) = (itself.clone(), holders.clone());
            move || {
                holders.store(itself.get().map_or(0, std::sync::Weak::strong_count), Ordering::SeqCst);
                Ok(())
            }
        });
        assert!(itself.set(Arc::downgrade(&flush)).is_ok());
        flush_within(id(&dir), Duration::MAX, flush).unwrap();
        assert_eq!(holders.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_checked_write_does_not_wait_for_a_silent_folder() {
        let dir = TempDir::new("flush-silent-checked");
        let path = dir.join("doc.txt");
        let (release, runs, flush) = blocked();
        with_flush(Duration::ZERO, flush, || write_atomic_checked(&path, |f| io::Write::write_all(f, b"new"), |_| Ok(()))).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(is_silent(&dir));
        drop(release);
        wait_until_settled(&dir);
        assert_eq!(runs.load(Ordering::SeqCst), 1, "no other write needed a flush");
    }

    #[test]
    fn a_flush_that_fails_in_time_is_reported() {
        let dir = TempDir::new("flush-fails");
        let path = dir.join("doc.txt");
        let check = |r: io::Result<()>, content: &[u8]| {
            let error = r.unwrap_err();
            assert!(put_in_place(&error), "{error}");
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            assert!(error.to_string().contains("flush refused"), "{error}");
            assert_eq!(std::fs::read(&path).unwrap(), content);
        };
        with_flush(Duration::MAX, denied, || {
            check(write_atomic(&path, b"plain"), b"plain");
            check(write_atomic_checked(&path, |f| io::Write::write_all(f, b"checked"), |_| Ok(())), b"checked");
        });
        assert!(!is_silent(&dir));
    }

    /// A flush another write still waits for may have started before this write's rename, so this
    /// write needs one of its own.
    #[test]
    fn a_flush_still_waited_for_does_not_stand_in_for_another() {
        let dir = TempDir::new("flush-two-at-once");
        let folder = id(&dir);
        let (release, _runs, flush) = blocked();
        let (started, running) = mpsc::channel();
        let first = std::thread::spawn(move || {
            let flush = move || {
                started.send(()).unwrap();
                flush()
            };
            flush_within(folder, Duration::MAX, reaching(flush))
        });
        running.recv().unwrap();
        let second = flush_within(folder, Duration::MAX, reaching(denied));
        drop(release);
        first.join().unwrap().unwrap();
        assert_eq!(second.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_folder_is_flushed_on_the_calling_thread_when_no_thread_starts() {
        let dir = TempDir::new("flush-no-thread");
        let path = dir.join("doc.txt");
        let (runs, flush) = counted();
        with_flush(Duration::ZERO, flush, || {
            NO_THREADS.set(true);
            write_atomic(&path, b"new")
        })
        .unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        let error = with_flush(Duration::ZERO, denied, || {
            NO_THREADS.set(true);
            write_atomic(&path, b"newer")
        })
        .unwrap_err();
        assert!(put_in_place(&error), "{error}");
    }
}
