//! Flushing the folder of a file that is already written and in place, for a bounded time.
//!
//! Opening a folder can take forever: macOS may leave `open` of a folder unanswered while files in
//! that folder open and rename normally, and a network share whose server is gone does the same to
//! `fsync`. The flush therefore runs on a thread of its own, and [`flush_folder`] waits
//! [`FLUSH_WAIT`] for it at most.

use std::collections::BTreeMap;
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How long a write waits for the flush of its folder.
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// Flushes one folder.
type Flush = Arc<dyn Fn() -> io::Result<()> + Send + Sync>;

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
/// of the last write that went without one, which runs after that answer.
type Silent = BTreeMap<FolderId, Option<Flush>>;

static SILENT: Mutex<Silent> = Mutex::new(BTreeMap::new());

fn silent() -> MutexGuard<'static, Silent> {
    SILENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `flush`, which flushes `folder`, and returns its answer when it comes within
/// [`FLUSH_WAIT`].
///
/// Past that time this is `Ok` although the folder is not known to be flushed: the files in it are
/// whole, but a power failure or system crash can still undo a rename or creation the folder has
/// not stored. The flush is left running. Until it answers, further calls for the same folder
/// return `Ok` at once without starting another, and the `flush` of the last of them runs after it
/// answers. Late answers are not reported.
///
/// Where the system starts no thread, `flush` runs on the calling thread, for as long as it takes.
pub(crate) fn flush_folder(folder: FolderId, flush: impl Fn() -> io::Result<()> + Send + Sync + 'static) -> io::Result<()> {
    #[cfg(test)]
    if let Some((wait, injected)) = tests::INJECTED.with_borrow(Clone::clone) {
        return flush_within(folder, wait, injected);
    }
    flush_within(folder, FLUSH_WAIT, Arc::new(flush))
}

/// [`flush_folder`], waiting `wait` at most.
fn flush_within(folder: FolderId, wait: Duration, flush: Flush) -> io::Result<()> {
    // The flush this one replaces is dropped after the lock is freed: it can hold a handle to the
    // silent folder, and closing that must not hold writes to other folders.
    let replaced = silent().get_mut(&folder).map(|next| next.replace(flush.clone()));
    if replaced.is_some() {
        return Ok(());
    }
    let (answer, answered) = mpsc::channel();
    let started = start({
        let flush = flush.clone();
        move || {
            let result = flush();
            // Sent under the lock, so an answer is either received or finds its folder in `SILENT`.
            let given_up = {
                let _silent = silent();
                answer.send(result).is_err()
            };
            if given_up {
                while let Some(flush) = settle(folder) {
                    // Nobody waits for this answer.
                    let _ = flush();
                }
            }
        }
    });
    if started.is_err() {
        return flush();
    }
    match answered.recv_timeout(wait) {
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
            Ok(())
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
    #[cfg(test)]
    tests::started();
    Ok(())
}

/// Called when a flush of `folder` that was given up on has answered. When writes went without a
/// flush meanwhile, this is the flush to run for them, and the folder stays in [`SILENT`] until
/// that has answered. Otherwise the folder is taken off: it answers again, even when another flush
/// of it that was given up on never does.
fn settle(folder: FolderId) -> Option<Flush> {
    let mut silent = silent();
    let next = silent.get_mut(&folder)?.take();
    if next.is_none() {
        silent.remove(&folder);
        #[cfg(test)]
        tests::SETTLED.notify_all();
    }
    next
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::sync::Condvar;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use vectorcraft_testkit::TempDir;

    use super::*;
    use crate::{put_in_place, write_atomic, write_atomic_checked, write_new_with};

    thread_local! {
        /// Every folder flush started from this thread waits this long and runs this instead.
        pub(super) static INJECTED: RefCell<Option<(Duration, Flush)>> = const { RefCell::new(None) };
        /// No thread can be started from this thread for a folder flush.
        pub(super) static NO_THREADS: Cell<bool> = const { Cell::new(false) };
        /// How many folder flushes this thread has started since the last [`with_flush`] began.
        static STARTED: Cell<usize> = const { Cell::new(0) };
        /// Run once, after the next folder flush this thread starts and before it is waited for.
        static WHILE_RUNNING: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// Notified when a silent folder answers again.
    pub(super) static SETTLED: Condvar = Condvar::new();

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
        }
    }

    /// Runs `work` with `flush` in place of every folder flush, waiting `wait` for each.
    fn with_flush<T>(wait: Duration, flush: impl Fn() -> io::Result<()> + Send + Sync + 'static, work: impl FnOnce() -> T) -> T {
        let _reset = Reset;
        INJECTED.set(Some((wait, Arc::new(flush))));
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
        let folder = id(folder);
        drop(SETTLED.wait_while(silent(), |silent| silent.contains_key(&folder)).unwrap_or_else(PoisonError::into_inner));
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
        // Once the flush answers, the flush of the last write that did not start one runs too, and
        // the next write flushes the folder itself.
        let last = Arc::new(AtomicUsize::new(0));
        let counted = last.clone();
        let flush = move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        with_flush(Duration::ZERO, flush, || write_atomic(&path, b"last")).unwrap();
        drop(release);
        wait_until_settled(&dir);
        assert_eq!((runs.load(Ordering::SeqCst), last.load(Ordering::SeqCst)), (1, 1));
        let error = with_flush(Duration::MAX, denied, || write_atomic(&path, b"fourth")).unwrap_err();
        assert!(put_in_place(&error), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"fourth");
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
    /// is flushed for the next write, although the other flush is still stuck.
    #[test]
    fn a_folder_that_answers_again_is_flushed_although_another_flush_is_stuck() {
        let dir = TempDir::new("flush-one-of-two");
        let path = dir.join("doc.txt");
        let folder = id(&dir);
        let (release_first, _, first) = blocked();
        let (_release_second, _, second) = blocked();
        with_flush(Duration::ZERO, first, || {
            WHILE_RUNNING.set(Some(Box::new(move || flush_within(folder, Duration::ZERO, Arc::new(second)).unwrap())));
            write_atomic(&path, b"first").unwrap();
            assert_eq!(STARTED.get(), 2);
        });
        drop(release_first);
        wait_until_settled(&dir);
        let error = with_flush(Duration::MAX, denied, || write_atomic(&path, b"next")).unwrap_err();
        assert!(put_in_place(&error), "{error}");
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
        flush_within(folder, Duration::ZERO, Arc::new(flush)).unwrap();
        let dropped = Arc::new(AtomicUsize::new(0));
        let held = Held(dropped.clone());
        let skipped = move || {
            let _ = &held;
            Ok(())
        };
        flush_within(folder, Duration::ZERO, Arc::new(skipped)).unwrap();
        flush_within(folder, Duration::ZERO, Arc::new(|| Ok(()))).unwrap();
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        drop(release);
        wait_until_settled(&dir);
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
            flush_within(folder, Duration::MAX, Arc::new(flush))
        });
        running.recv().unwrap();
        let second = flush_within(folder, Duration::MAX, Arc::new(denied));
        drop(release);
        first.join().unwrap().unwrap();
        assert_eq!(second.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_folder_is_flushed_on_the_calling_thread_when_no_thread_starts() {
        let dir = TempDir::new("flush-no-thread");
        let path = dir.join("doc.txt");
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = runs.clone();
        let flush = move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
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
