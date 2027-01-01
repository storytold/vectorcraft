//! Opening the folder that a checked write goes into, for a bounded time.
//!
//! Opening a folder can take forever: macOS may leave `open` of a folder unanswered while files in
//! that folder open and rename normally, and a network share whose server is gone can do the same.
//! The folder is therefore opened on a thread of its own, and [`open_in_time`] waits for it for a
//! bounded time, [`OPEN_WAIT`]. Nothing has been written at that point, so a folder that does not
//! answer fails the write.

use std::collections::BTreeMap;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Condvar;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::folder_flush::FLUSH_WAIT;

/// How long a write waits for its folder to open.
const OPEN_WAIT: Duration = FLUSH_WAIT;

/// How many opens of one folder can wait for an answer after they were given up on. A write into a
/// folder with that many fails at once. Writes that wait for the folder at the same time can each add
/// one more.
const MOST_UNANSWERED: usize = 4;

/// For each folder, by the path it is opened with, how many opens were given up on whose
/// threads still open the folder or close it again. A folder without such opens has no entry.
static UNANSWERED: Mutex<BTreeMap<PathBuf, usize>> = Mutex::new(BTreeMap::new());

/// Notified when an open that was given up on has answered.
#[cfg(test)]
static ANSWERED: Condvar = Condvar::new();

fn unanswered() -> MutexGuard<'static, BTreeMap<PathBuf, usize>> {
    UNANSWERED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens the folder `parent` with `open`. An error with the kind [`io::ErrorKind::TimedOut`] when the
/// folder does not answer within [`OPEN_WAIT`].
///
/// An open that is given up on is left running, and a folder that it still opens is closed again.
/// A folder with [`MOST_UNANSWERED`] of them is not opened again until one of them answers.
///
/// Where the system starts no thread, the folder is opened on the calling thread, for as long as
/// that takes.
pub(crate) fn open_in_time(parent: &Path, open: impl Fn(&Path) -> io::Result<OwnedFd> + Clone + Send + 'static) -> io::Result<OwnedFd> {
    #[cfg(test)]
    if let Some((wait, injected)) = tests::INJECTED.with_borrow(Clone::clone) {
        return open_within(parent, wait, move |parent| injected(parent));
    }
    open_within(parent, OPEN_WAIT, open)
}

/// [`open_in_time`], waiting `wait` at most.
fn open_within(parent: &Path, wait: Duration, open: impl Fn(&Path) -> io::Result<OwnedFd> + Clone + Send + 'static) -> io::Result<OwnedFd> {
    if unanswered().get(parent).is_some_and(|given_up| *given_up >= MOST_UNANSWERED) {
        return Err(no_answer(parent));
    }
    let (answer, answered) = mpsc::channel();
    let (folder, opener) = (parent.to_path_buf(), open.clone());
    let started = start(move || {
        let opened = opener(&folder);
        // Sent under the lock, so an answer is either received or finds its folder in `UNANSWERED`.
        let sent = {
            let _unanswered = unanswered();
            answer.send(opened)
        };
        if let Err(late) = sent {
            // Closing a folder can take as long as opening it, so this thread counts until that is done.
            drop(late);
            let mut unanswered = unanswered();
            if let Some(given_up) = unanswered.get_mut(&folder) {
                *given_up = given_up.saturating_sub(1);
                if *given_up == 0 {
                    unanswered.remove(&folder);
                }
            }
            #[cfg(test)]
            ANSWERED.notify_all();
        }
    });
    if started.is_err() {
        return open(parent);
    }
    match answered.recv_timeout(wait) {
        Ok(opened) => opened,
        Err(RecvTimeoutError::Disconnected) => Err(io::Error::other(format!("{}: opening the folder stopped", parent.display()))),
        Err(RecvTimeoutError::Timeout) => after_timeout(parent, answered),
    }
}

/// Gives up on an open of `parent` whose time is over, unless its answer has come by now.
fn after_timeout(parent: &Path, answered: mpsc::Receiver<io::Result<OwnedFd>>) -> io::Result<OwnedFd> {
    let mut unanswered = unanswered();
    if let Ok(opened) = answered.try_recv() {
        return opened;
    }
    *unanswered.entry(parent.to_path_buf()).or_default() += 1;
    // Dropped under the lock: the open then finds nobody waiting and takes itself off `UNANSWERED`.
    drop(answered);
    Err(no_answer(parent))
}

/// The error of a write into `parent`, which did not open in time.
fn no_answer(parent: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, format!("{}: the folder does not answer, so the file was not written", parent.display()))
}

/// Runs `work` on a thread of its own.
fn start(work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    #[cfg(test)]
    {
        if tests::NO_THREADS.get() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        tests::STARTED.set(tests::STARTED.get() + 1);
    }
    std::thread::Builder::new().name("vectorcraft-folder-open".into()).spawn(work)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::fs::File;
    use std::io::Write as _;
    use std::sync::Arc;

    use vectorcraft_testkit::TempDir;

    use super::*;
    use crate::{read_only_location, write_atomic_checked, write_new_checked};

    type Open = Arc<dyn Fn(&Path) -> io::Result<OwnedFd> + Send + Sync>;

    thread_local! {
        /// Every checked write on this thread waits this long for its folder and opens it with this instead.
        pub(super) static INJECTED: RefCell<Option<(Duration, Open)>> = const { RefCell::new(None) };
        /// No thread can be started from this thread to open a folder.
        pub(super) static NO_THREADS: Cell<bool> = const { Cell::new(false) };
        /// How many threads this thread has started to open folders.
        pub(super) static STARTED: Cell<usize> = const { Cell::new(0) };
    }

    /// Puts the hooks of this thread back when a test ends.
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            INJECTED.set(None);
            NO_THREADS.set(false);
        }
    }

    /// Runs `work` with `open` in place of opening each folder, waiting `wait` for it.
    fn with_open<T>(wait: Duration, open: impl Fn(&Path) -> io::Result<OwnedFd> + Send + Sync + 'static, work: impl FnOnce() -> T) -> T {
        let _reset = Reset;
        INJECTED.set(Some((wait, Arc::new(open))));
        work()
    }

    fn opened(folder: &Path) -> io::Result<OwnedFd> {
        Ok(File::open(folder)?.into())
    }

    /// An open that answers only once the returned sender is dropped.
    fn held() -> (mpsc::Sender<()>, impl Fn(&Path) -> io::Result<OwnedFd> + Send + Sync + 'static) {
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        (release, move |folder: &Path| {
            let _ = gate.lock().unwrap_or_else(PoisonError::into_inner).recv();
            opened(folder)
        })
    }

    /// Waits until at most `left` opens of `folder` that were given up on have not answered.
    fn wait_until_answered(folder: &Path, left: usize) {
        let more = |unanswered: &mut BTreeMap<PathBuf, usize>| unanswered.get(folder).is_some_and(|given_up| *given_up > left);
        drop(ANSWERED.wait_while(unanswered(), more).unwrap_or_else(PoisonError::into_inner));
    }

    fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
        write_atomic_checked(path, |f| f.write_all(content), |_| Ok(()))
    }

    fn create(path: &Path, content: &[u8]) -> io::Result<()> {
        write_new_checked(path, |f| f.write_all(content), |_| Ok(()))
    }

    fn names(folder: &Path) -> Vec<String> {
        std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
    }

    /// A folder that opens right after its time is over is used, and does not count as one that does not answer.
    #[test]
    fn an_answer_right_after_the_wait_is_taken() {
        let dir = TempDir::new("open-right-after");
        let (answer, answered) = mpsc::channel();
        answer.send(opened(&dir)).unwrap();
        let folder = File::from(after_timeout(&dir, answered).unwrap());
        assert!(folder.metadata().unwrap().is_dir());
        assert!(!unanswered().contains_key(&*dir));
    }

    /// Nothing is written into a folder that does not open in time, and the error says so. Once the
    /// folder answers, the next write goes through.
    #[test]
    fn a_folder_that_does_not_open_fails_a_checked_write() {
        let dir = TempDir::new("open-unanswered");
        let (path, new) = (dir.join("doc.txt"), dir.join("new.txt"));
        std::fs::write(&path, b"old").unwrap();
        let (release, open) = held();
        with_open(Duration::ZERO, open, || {
            for write in [replace(&path, b"first"), create(&new, b"first")] {
                let error = write.unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                assert_eq!(error.to_string(), no_answer(&dir).to_string());
                assert!(!read_only_location(&error), "{error:?}");
            }
        });
        assert_eq!(names(&dir), ["doc.txt"]);
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        drop(release);
        wait_until_answered(&dir, 0);
        assert!(!unanswered().contains_key(&*dir));
        replace(&path, b"second").unwrap();
        create(&new, b"third").unwrap();
        assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(&new).unwrap()), (b"second".to_vec(), b"third".to_vec()));
    }

    /// Writes into a folder that never answers do not pile up threads, and other folders still open. One late
    /// answer is enough for the folder to be opened again, and the opens that still wait keep counting.
    #[test]
    fn a_folder_that_never_answers_is_not_opened_without_end() {
        let (dir, other) = (TempDir::new("open-limit"), TempDir::new("open-limit-other"));
        let path = dir.join("doc.txt");
        let (release, first) = held();
        with_open(Duration::ZERO, first, || replace(&path, b"first")).unwrap_err();
        let (_never, open) = held();
        with_open(Duration::ZERO, open, || {
            for _ in 1..MOST_UNANSWERED {
                replace(&path, b"more").unwrap_err();
            }
        });
        let started = STARTED.get();
        let error = with_open(Duration::MAX, opened, || replace(&path, b"refused")).unwrap_err();
        assert_eq!((error.kind(), STARTED.get()), (io::ErrorKind::TimedOut, started), "the folder was opened once more");
        with_open(Duration::MAX, opened, || replace(&other.join("doc.txt"), b"elsewhere")).unwrap();
        drop(release);
        wait_until_answered(&dir, MOST_UNANSWERED - 1);
        with_open(Duration::MAX, opened, || replace(&path, b"last")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"last");

        let (_never, open) = held();
        with_open(Duration::ZERO, open, || replace(&path, b"more")).unwrap_err();
        let started = STARTED.get();
        with_open(Duration::MAX, opened, || replace(&path, b"refused")).unwrap_err();
        assert_eq!(STARTED.get(), started, "the other opens still wait for an answer");
    }

    /// An open that stops without an answer fails the write, and the folder does not count as one that does not answer.
    #[test]
    fn an_open_that_stops_fails_a_checked_write() {
        let dir = TempDir::new("open-stops");
        let path = dir.join("doc.txt");
        let stops = |_: &Path| -> io::Result<OwnedFd> { panic!("this open stops") };
        let error = with_open(Duration::MAX, stops, || replace(&path, b"lost")).unwrap_err();
        assert_eq!((error.kind(), error.to_string()), (io::ErrorKind::Other, format!("{}: opening the folder stopped", dir.display())));
        assert_eq!(names(&dir), [""; 0]);
        assert!(!unanswered().contains_key(&*dir));
        replace(&path, b"kept").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"kept");
    }

    /// An error that the folder answers with in time is the error of the write, and a folder opens on the calling thread
    /// where no thread starts.
    #[test]
    fn a_folder_that_answers_gives_its_own_result() {
        let dir = TempDir::new("open-answers");
        let path = dir.join("doc.txt");
        for (no_threads, threads) in [(false, 1), (true, 0)] {
            let write = |open: fn(&Path) -> io::Result<OwnedFd>, path: &Path| {
                with_open(Duration::MAX, open, || {
                    NO_THREADS.set(no_threads);
                    replace(path, b"kept")
                })
            };
            let refused = write(|_| Err(io::ErrorKind::PermissionDenied.into()), &path).unwrap_err();
            assert!(read_only_location(&refused), "{refused:?}");
            let missing = write(opened, &dir.join("gone/doc.txt")).unwrap_err();
            assert_eq!(missing.kind(), io::ErrorKind::NotFound);
            assert!(names(&dir).is_empty(), "nothing was written yet");
            let started = STARTED.get();
            write(opened, &path).unwrap();
            assert_eq!((STARTED.get() - started, std::fs::read(&path).unwrap()), (threads, b"kept".to_vec()));
            std::fs::remove_file(&path).unwrap();
        }
    }
}
