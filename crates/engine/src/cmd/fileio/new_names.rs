//! Names that were free when the person was, or would have been, asked about replacing a file.
//!
//! A save panel answers with a name, and the write can come much later: after an options dialog, a
//! queue or a long encode. A file another program puts at a free name meanwhile was never asked
//! about, so the writers create such a name and don't replace what is there by then. A name stays
//! here until it is written, asked about, or refused once, or the save it was picked for has ended. A
//! save that asks about a taken name runs its write in [`asking_if_taken`].

use std::cell::Cell;
use std::sync::{Mutex, MutexGuard, PoisonError};

static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());

thread_local! {
    /// While [`asking_if_taken`] runs a write on this thread: whether the writer found its noted name taken.
    static TAKEN: Cell<Option<bool>> = const { Cell::new(None) };
}

fn names() -> MutexGuard<'static, Vec<String>> {
    NAMES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Note that no file is at `path`: the next write there creates the file and never replaces one. A
/// link whose target is missing is not noted: the writers follow links, and fail there.
pub fn expect_new(path: &str) {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) && !std::path::Path::new(path).exists() {
        return settle_new(path);
    }
    let mut names = names();
    if !names.iter().any(|n| n == path) {
        names.push(path.to_string());
    }
}

/// Whether the next write to `path` only creates it ([`expect_new`]).
pub fn expects_new(path: &str) -> bool {
    names().iter().any(|n| n == path)
}

/// Writes to `path` may replace the file there again: it was written, or replacing it was asked about.
pub fn settle_new(path: &str) {
    names().retain(|n| n != path);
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
