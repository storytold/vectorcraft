//! Names that were free when the person was, or would have been, asked about replacing a file.
//!
//! A save panel answers with a name, and the write can come much later: after an options dialog, a
//! queue or a long encode. A file another program puts at a free name meanwhile was never asked
//! about, so the writers create such a name and don't replace what is there by then. A name stays
//! here until it is written, asked about, or refused once, or the save it was picked for has ended. A
//! save that asks about a taken name runs its write in [`asking_if_taken`].
//!
//! A save or an export that can wait or run beside another one holds its names in [`NewNames`], apart
//! from the list of the process: two of them can hold the same name, and the one that ends first
//! leaves the name of the other noted. A control request, a script and a step of a playback write to
//! paths given to them while a dialog can hold a picked name, and run in [`NewNames::apart`].

use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, PoisonError};

/// The names noted outside [`NewNames::run`].
static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());

thread_local! {
    /// While [`asking_if_taken`] runs a write on this thread: whether the writer found its noted name taken.
    static TAKEN: Cell<Option<bool>> = const { Cell::new(None) };
    /// While [`NewNames::run`] runs on this thread: the names noted there.
    static HELD: RefCell<Option<NewNames>> = const { RefCell::new(None) };
}

/// Runs `f` on the names in force on this thread: those of [`NewNames::run`], else those of the process.
fn with_names<T>(f: impl FnOnce(&mut Vec<String>) -> T) -> T {
    let held = HELD.with_borrow(Clone::clone);
    let names = held.as_ref().map_or(&NAMES, |held| &*held.0);
    f(&mut names.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The names that one save or export writes only while no file is there. A clone holds the same names.
#[derive(Clone, Default)]
pub struct NewNames(Arc<Mutex<Vec<String>>>);

impl NewNames {
    /// Takes `path` over from the names in force on this thread, when it is noted there ([`expect_new`]).
    /// They keep it when `keep` is true or these names hold it already.
    pub fn claim(&self, path: &str, keep: bool) {
        if self.run(|| expects_new(path)) || !expects_new(path) {
            return;
        }
        if !keep {
            settle_new(path);
        }
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(path.to_string());
    }

    /// Runs `f` with these names in force on this thread: what it notes, looks up and writes leaves
    /// the names of the process and of other saves as they are.
    pub fn run<T>(&self, f: impl FnOnce() -> T) -> T {
        struct Outer(Option<NewNames>);
        impl Drop for Outer {
            fn drop(&mut self) {
                HELD.set(self.0.take());
            }
        }
        let _outer = Outer(HELD.replace(Some(self.clone())));
        f()
    }

    /// Runs `f`, which writes to paths that nobody picked in a save panel, apart from the names in force on this thread:
    /// it replaces a file at a name noted there as at any other path, and that name stays noted. The names `f` leaves
    /// noted itself, those of a question it opened say, are noted there afterwards, also when it panics.
    pub fn apart<T>(f: impl FnOnce() -> T) -> T {
        struct HandBack(NewNames);
        impl Drop for HandBack {
            fn drop(&mut self) {
                self.0.hand_back();
            }
        }
        let own = HandBack(Self::default());
        own.0.run(f)
    }

    /// Lets go of the names → them.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Moves the noted names into the names in force on this thread and returns them.
    pub fn hand_back(&self) -> Vec<String> {
        let returned = self.take();
        with_names(|names| {
            for path in &returned {
                if !names.contains(path) {
                    names.push(path.clone());
                }
            }
        });
        returned
    }
}

/// Note that no file is at `path`: the next write there creates the file and never replaces one. A
/// link whose target is missing is not noted: the writers follow links, and fail there.
pub fn expect_new(path: &str) {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) && !std::path::Path::new(path).exists() {
        return settle_new(path);
    }
    only_create(path);
}

/// [`expect_new`] without a look at what is at `path`: a write there refuses a link that leads
/// nowhere too, as a name that is taken. For a caller that tries another name then.
pub(super) fn only_create(path: &str) {
    with_names(|names| {
        if !names.iter().any(|n| n == path) {
            names.push(path.to_string());
        }
    });
}

/// Whether the next write to `path` only creates it ([`expect_new`]).
pub fn expects_new(path: &str) -> bool {
    with_names(|names| names.iter().any(|n| n == path))
}

/// Writes to `path` may replace the file there again: it was written, or replacing it was asked about.
pub fn settle_new(path: &str) {
    with_names(|names| names.retain(|n| n != path));
}

/// What `write` returns, and whether a file writer it ran on this thread refused a name noted as free
/// ([`expect_new`]) because a file is there by now. The caller asks whether to replace that file, so
/// the name stays noted: nothing replaces the file before the answer.
pub fn asking_if_taken<T>(write: impl FnOnce() -> T) -> (T, bool) {
    struct Outer(Option<bool>);
    impl Drop for Outer {
        fn drop(&mut self) {
            TAKEN.set(self.0);
        }
    }
    let _outer = Outer(TAKEN.replace(Some(false)));
    let written = write();
    (written, asks_about_taken())
}

/// Whether the write that [`asking_if_taken`] runs on this thread has found its noted name taken: its
/// caller asks about the file there, so that refusal is not told as a failed write.
pub fn asks_about_taken() -> bool {
    TAKEN.get() == Some(true)
}

/// Note that a writer kept the file at `path`, a name noted as free. Under [`asking_if_taken`] the
/// caller learns it; otherwise the next write there may replace the file, as [`NAME_TAKEN`] says.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn refuse_taken(path: &str) {
    if TAKEN.get().is_some() {
        TAKEN.set(Some(true));
    } else {
        settle_new(path);
    }
}

/// What a write to a name that is no longer free fails with ([`expect_new`]).
#[cfg(not(target_arch = "wasm32"))]
pub(super) const NAME_TAKEN: &str = "another program created this file after its name was chosen, so it was not replaced. Save again to replace it";

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::cmd::fileio::{write_file, write_file_with, write_new_file, write_save_file};
    use crate::file_access::{AutomationRoots, confine};

    /// A file that appears at a name noted as free is kept, whichever writer comes, with and without
    /// checked writes. The refusal says so once, and the write after it replaces the file.
    #[test]
    fn a_file_created_at_a_free_name_is_not_replaced() {
        type Write = fn(&str) -> crate::cmd::Result<()>;
        let writers: [Write; 3] =
            [|p| write_file(p, b"ours"), |p| write_save_file(p, b"ours"), |p| write_file_with(p, &mut |w| w.write_all(b"ours"))];
        let dir = vectorcraft_testkit::TempDir::new("expect-new-taken");
        let roots = AutomationRoots::new(&[], &[dir.as_path()]).unwrap();
        let check = |name: &str, write: Write| {
            let file = dir.join(name);
            let path = file.to_str().unwrap();
            expect_new(path);
            std::fs::write(&file, b"theirs").unwrap();
            let refused = write(path).unwrap_err().to_string();
            assert!(refused.contains(NAME_TAKEN), "{refused}");
            assert_eq!(std::fs::read(&file).unwrap(), b"theirs", "{name}: the other program's file is kept");
            assert!(!expects_new(path), "{name}: the refusal says that saving again replaces it");
            write(path).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"ours", "{name}");
        };
        for (i, write) in writers.into_iter().enumerate() {
            check(&format!("plain-{i}.svg"), write);
            confine(roots.as_ref(), || check(&format!("checked-{i}.svg"), write));
        }
    }

    /// A caller that asks learns that the writer found the name taken, and the name stays noted, so
    /// writing again before the answer keeps the file too. Other failures and a finished write don't
    /// count as taken.
    #[test]
    fn a_caller_that_asks_learns_that_the_name_is_taken() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-asking");
        let file = dir.join("taken.svg");
        let path = file.to_str().unwrap();
        expect_new(path);
        let (failed, taken) = asking_if_taken(|| write_file_with(path, &mut |_| Err(std::io::Error::other("the disk went away"))));
        assert!(failed.is_err() && !taken);
        std::fs::write(&file, b"theirs").unwrap();
        for attempt in 0..2 {
            let (refused, taken) = asking_if_taken(|| write_file(path, b"ours"));
            assert!(refused.is_err() && taken, "attempt {attempt}");
            assert!(expects_new(path), "attempt {attempt}: the name stays noted");
            assert_eq!(std::fs::read(&file).unwrap(), b"theirs", "attempt {attempt}");
        }
        settle_new(path);
        let (written, taken) = asking_if_taken(|| write_file(path, b"ours"));
        assert!(written.is_ok() && !taken);
        assert_eq!(std::fs::read(&file).unwrap(), b"ours");
    }

    /// A fill error is returned as-is even when the fill creates a file at the destination.
    #[test]
    fn an_already_exists_error_from_fill_keeps_the_free_name_noted() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-fill-error");
        let file = dir.join("free.svg");
        let path = file.to_str().unwrap();
        expect_new(path);
        let (failed, taken) = asking_if_taken(|| {
            write_file_with(path, &mut |_| {
                std::fs::write(&file, b"theirs").unwrap();
                Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "fill failed"))
            })
        });
        assert!(failed.unwrap_err().to_string().contains("fill failed"));
        assert!(!taken);
        assert_eq!(std::fs::read(&file).unwrap(), b"theirs");
        assert!(expects_new(path));
        settle_new(path);
    }

    /// Two saves hold one free name and a third pick notes it: the write of the first takes the name
    /// from neither of the others, and the second finds the file and keeps it.
    #[test]
    fn a_write_leaves_the_name_noted_for_another_save() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-held");
        let file = dir.join("held.svg");
        let path = file.to_str().unwrap();
        let (first, second) = (NewNames::default(), NewNames::default());
        for names in [&first, &second] {
            expect_new(path);
            names.claim(path, false);
            assert!(!expects_new(path), "a claimed name leaves the list");
        }
        expect_new(path);
        second.claim(path, false);
        assert!(expects_new(path), "a save that holds the name leaves the pick of another");
        first.run(|| write_file(path, b"first")).unwrap();
        assert!(first.take().is_empty(), "the name is written");
        assert!(expects_new(path));
        let (refused, taken) = second.run(|| asking_if_taken(|| write_file(path, b"second")));
        assert!(refused.is_err() && taken);
        assert_eq!(std::fs::read(&file).unwrap(), b"first");
        assert_eq!(second.take(), [path]);
        settle_new(path);
    }

    /// A write apart from the noted names replaces the file at one of them, and that name stays noted, also
    /// when the write created the file. A name noted meanwhile is noted afterwards.
    #[test]
    fn a_write_apart_leaves_a_picked_name_noted() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-apart");
        let (file, other) = (dir.join("picked.svg"), dir.join("other.svg"));
        let (path, other) = (file.to_str().unwrap(), other.to_str().unwrap());
        expect_new(path);
        for bytes in [b"first", b"again"] {
            NewNames::apart(|| write_file(path, bytes)).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), bytes);
            assert!(expects_new(path));
        }
        let (refused, taken) = asking_if_taken(|| write_file(path, b"picked"));
        assert!(refused.is_err() && taken, "the write the name was picked for finds the file");
        assert_eq!(std::fs::read(&file).unwrap(), b"again");
        NewNames::apart(|| expect_new(other));
        assert!(expects_new(other));
        settle_new(path);
        settle_new(other);
    }

    /// A run apart from the noted names that panics still leaves the names it noted in force.
    #[test]
    fn a_name_noted_before_a_panic_stays_noted() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-panic");
        let file = dir.join("asked.svg");
        let path = file.to_str().unwrap();
        let names = NewNames::default();
        names.run(|| {
            let run = || {
                NewNames::apart::<()>(|| {
                    expect_new(path);
                    std::panic::resume_unwind(Box::new("stopped"))
                })
            };
            assert!(std::panic::catch_unwind(run).is_err());
            assert!(expects_new(path), "the names in force take it over");
        });
        assert_eq!(names.take(), [path]);
    }

    /// A name that is still free is written, and later writes replace the file as usual.
    #[test]
    fn writing_a_free_name_settles_it() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-free");
        let writers: [fn(&str) -> crate::cmd::Result<()>; 2] = [|p| write_file(p, b"first"), |p| write_new_file(p, b"first")];
        for (i, write) in writers.into_iter().enumerate() {
            let file = dir.join(format!("free-{i}.svg"));
            let path = file.to_str().unwrap();
            expect_new(path);
            assert!(expects_new(path));
            write(path).unwrap();
            assert!(!expects_new(path), "{i}: the name is written");
            write_file(path, b"second").unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"second", "{i}");
        }
    }

    /// A write that fails for another reason leaves the name noted: trying again still replaces nothing.
    #[test]
    fn a_failed_write_keeps_the_name_noted() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-failed");
        let file = dir.join("failed.svg");
        let path = file.to_str().unwrap();
        expect_new(path);
        assert!(write_file_with(path, &mut |_| Err(std::io::Error::other("the disk went away"))).is_err());
        assert!(!file.exists());
        assert!(expects_new(path));
        settle_new(path);
        assert!(!expects_new(path));
    }

    /// A write to a link whose file is missing fails and keeps the link, and does not say that another
    /// program created a file.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_missing_file_is_not_noted() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-link");
        let (target, link) = (dir.join("target.svg"), dir.join("link.svg"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let path = link.to_str().unwrap();
        expect_new(path);
        assert!(!expects_new(path));
        let refused = write_file(path, b"ours").unwrap_err().to_string();
        assert!(!refused.contains(NAME_TAKEN), "{refused}");
        assert_eq!(std::fs::read_link(&link).unwrap(), target);
        assert!(!target.exists());
    }

    /// A link to a missing file that appears at a noted name leaves the name noted through transfers.
    #[cfg(unix)]
    #[test]
    fn a_noted_name_survives_transfers_after_a_link_appears() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-link-transfer");
        let (target, link) = (dir.join("target.svg"), dir.join("link.svg"));
        let path = link.to_str().unwrap();
        let names = NewNames::default();
        expect_new(path);
        std::os::unix::fs::symlink(&target, &link).unwrap();

        names.claim(path, true);
        assert!(expects_new(path));
        assert_eq!(names.run(|| names.hand_back()), [path]);
        assert!(names.run(|| expects_new(path)));

        settle_new(path);
        assert_eq!(names.hand_back(), [path]);
        assert!(expects_new(path));
        settle_new(path);
        assert!(names.take().is_empty());
    }

    /// A link another program puts at a free name, to a file that is there, is kept like a file.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_that_is_there_is_noted() {
        let dir = vectorcraft_testkit::TempDir::new("expect-new-link-there");
        let (target, link) = (dir.join("target.svg"), dir.join("link.svg"));
        std::fs::write(&target, b"theirs").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let path = link.to_str().unwrap();
        expect_new(path);
        assert!(expects_new(path));
        assert!(write_file(path, b"ours").unwrap_err().to_string().contains(NAME_TAKEN));
        assert_eq!(std::fs::read(&target).unwrap(), b"theirs");
    }
}
