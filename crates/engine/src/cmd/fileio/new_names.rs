//! Names that were free when the person was, or would have been, asked about replacing a file.
//!
//! A save panel answers with a name, and the write can come much later: after an options dialog, a
//! queue or a long encode. A file another program puts at a free name meanwhile was never asked
//! about, so the writers create such a name and don't replace what is there by then. A name stays
//! here until it is written, asked about, or refused once, or the save it was picked for has ended.

use std::sync::{Mutex, MutexGuard, PoisonError};

static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());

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
