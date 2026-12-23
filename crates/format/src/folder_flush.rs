//! Flushing the folder of a file that is already written and in place, for a bounded time.
//!
//! Opening a folder can take forever: macOS may leave `open` of a folder unanswered while files in
//! that folder open and rename normally, and a network share whose server is gone does the same to
//! `fsync`. The flush therefore runs on a thread of its own, and [`flush_folder`] waits
//! [`FLUSH_WAIT`] for it at most.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How long a write waits for the flush of its folder.
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// Flushes one folder.
type Flush = Arc<dyn Fn() -> io::Result<()> + Send + Sync>;

/// A folder with flushes that were given up on and have not answered yet.
#[derive(Default)]
struct Silent {
    /// How many such flushes are running.
    flushes: usize,
    /// The flush of the last write that went without one. It runs after the first flush to answer.
    next: Option<Flush>,
}

static SILENT: Mutex<BTreeMap<PathBuf, Silent>> = Mutex::new(BTreeMap::new());

fn silent() -> MutexGuard<'static, BTreeMap<PathBuf, Silent>> {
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
pub(crate) fn flush_folder(folder: &Path, flush: impl Fn() -> io::Result<()> + Send + Sync + 'static) -> io::Result<()> {
    #[cfg(test)]
    if let Some((wait, injected)) = tests::INJECTED.with_borrow(Clone::clone) {
        return flush_within(folder, wait, injected);
    }
    flush_within(folder, FLUSH_WAIT, Arc::new(flush))
}

/// [`flush_folder`], waiting `wait` at most.
fn flush_within(folder: &Path, wait: Duration, flush: Flush) -> io::Result<()> {
    // A relative path is remembered as the folder it names now.
    let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    if let Some(pending) = silent().get_mut(&folder) {
        pending.next = Some(flush);
        return Ok(());
    }
    let (answer, answered) = mpsc::channel();
    let started = start({
        let (folder, flush) = (folder.clone(), flush.clone());
        move || {
            let result = flush();
            // Sent under the lock, so an answer is either received or finds its folder in `SILENT`.
            let given_up = {
                let _silent = silent();
                answer.send(result).is_err()
            };
            if given_up {
                while let Some(flush) = settle(&folder) {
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
            silent.entry(folder).or_default().flushes += 1;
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
    std::thread::Builder::new().name("vectorcraft-folder-flush".into()).spawn(work).map(drop)
}

/// Takes a flush of `folder` that was given up on and has now answered off [`SILENT`]. When writes
/// went without a flush meanwhile, it stays there and this is the flush to run for them first.
fn settle(folder: &Path) -> Option<Flush> {
    let mut silent = silent();
    let pending = silent.get_mut(folder)?;
    if let Some(next) = pending.next.take() {
        return Some(next);
    }
    pending.flushes -= 1;
    if pending.flushes == 0 {
        silent.remove(folder);
    }
    #[cfg(test)]
    tests::SETTLED.notify_all();
    None
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::sync::Condvar;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::{put_in_place, write_atomic, write_atomic_checked, write_new_with};

    thread_local! {
        /// Every folder flush started from this thread waits this long and runs this instead.
        pub(super) static INJECTED: RefCell<Option<(Duration, Flush)>> = const { RefCell::new(None) };
        /// No thread can be started from this thread for a folder flush.
        pub(super) static NO_THREADS: Cell<bool> = const { Cell::new(false) };
    }

    /// Notified when a flush that was given up on is done.
    pub(super) static SETTLED: Condvar = Condvar::new();

    /// Puts the hooks of this thread back when a test ends.
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            INJECTED.set(None);
            NO_THREADS.set(false);
        }
    }

    /// Runs `work` with `flush` in place of every folder flush, waiting `wait` for each.
    fn with_flush<T>(wait: Duration, flush: impl Fn() -> io::Result<()> + Send + Sync + 'static, work: impl FnOnce() -> T) -> T {
        let _reset = Reset;
        INJECTED.set(Some((wait, Arc::new(flush))));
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

    fn unanswered(folder: &Path) -> usize {
        silent().get(folder).map_or(0, |pending| pending.flushes)
    }

    fn wait_until_settled(folder: &Path) {
        drop(SETTLED.wait_while(silent(), |silent| silent.contains_key(folder)).unwrap_or_else(PoisonError::into_inner));
    }

    /// A temporary folder by its real path, which [`write_atomic_checked`] remembers it by.
    fn folder(name: &str) -> (vectorcraft_testkit::TempDir, PathBuf) {
        let dir = vectorcraft_testkit::TempDir::new(name);
        let real = std::fs::canonicalize(&*dir).unwrap();
        (dir, real)
    }

    #[test]
    fn a_folder_that_never_answers_does_not_hold_a_write() {
        let (_dir, dir) = folder("flush-silent");
        let (_other, other) = folder("flush-silent-other");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        let (release, runs, flush) = blocked();
        with_flush(Duration::ZERO, flush, || {
            write_atomic(&path, b"first").unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"first");
            assert_eq!(unanswered(&dir), 1);
            // Every way of writing shares the one flush that is still pending.
            write_atomic(&path, b"second").unwrap();
            write_new_with(&dir.join("new.vectorcraft"), |f| io::Write::write_all(f, b"new")).unwrap();
            write_atomic_checked(&path, |f| io::Write::write_all(f, b"third"), |_| Ok(())).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"third");
            assert_eq!(std::fs::read(dir.join("new.vectorcraft")).unwrap(), b"new");
            assert_eq!(unanswered(&dir), 1, "a silent folder got another flush");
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
    fn a_checked_write_does_not_wait_for_a_silent_folder() {
        let (_dir, dir) = folder("flush-silent-checked");
        let path = dir.join("doc.txt");
        let (release, runs, flush) = blocked();
        with_flush(Duration::ZERO, flush, || write_atomic_checked(&path, |f| io::Write::write_all(f, b"new"), |_| Ok(()))).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(unanswered(&dir), 1);
        drop(release);
        wait_until_settled(&dir);
        assert_eq!(runs.load(Ordering::SeqCst), 1, "no other write needed a flush");
    }

    #[test]
    fn a_flush_that_fails_in_time_is_reported() {
        let (_dir, dir) = folder("flush-fails");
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
        assert_eq!(unanswered(&dir), 0);
    }

    /// A flush another write still waits for may have started before this write's rename, so this
    /// write needs one of its own.
    #[test]
    fn a_flush_still_waited_for_does_not_stand_in_for_another() {
        let (_dir, dir) = folder("flush-two-at-once");
        let (release, _runs, flush) = blocked();
        let (started, running) = mpsc::channel();
        let first = std::thread::spawn({
            let dir = dir.clone();
            move || {
                let flush = move || {
                    started.send(()).unwrap();
                    flush()
                };
                flush_within(&dir, Duration::MAX, Arc::new(flush))
            }
        });
        running.recv().unwrap();
        let second = flush_within(&dir, Duration::MAX, Arc::new(denied));
        drop(release);
        first.join().unwrap().unwrap();
        assert_eq!(second.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_folder_is_flushed_on_the_calling_thread_when_no_thread_starts() {
        let (_dir, dir) = folder("flush-no-thread");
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
