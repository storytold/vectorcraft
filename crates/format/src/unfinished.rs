//! A save uses the stem `.{name}.{process}-{n}w` for its temporary and recovery files. The extension
//! is `tmp` for new content, `old` for a copy of the original content, or `new` for whole new content
//! kept for recovery. The `w` marks a work in progress. Legacy stems omit it, and a legacy `.tmp`
//! file can hold the only whole copy of the new content named in an error message.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use crate::atomic::{file_there, temp_stem};

/// How much older than the saved file a temporary file is before it is removed.
const MIN_AGE: Duration = Duration::from_secs(60 * 60);

/// The most entries of a folder that are looked at.
const MAX_ENTRIES: usize = 20_000;

/// A file of an unfinished save.
struct Left {
    path: PathBuf,
    /// The file's name without its extension, which the files of one save share.
    save: String,
    process: u32,
    ext: Ext,
    /// Whether the counter ends in `w`. Only marked `.tmp` files qualify for cleanup.
    disposable: bool,
    modified: Option<SystemTime>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ext {
    Tmp,
    New,
    Old,
}

/// Returns the process ID, extension, and whether the counter ends in `w` for a save file of `stem`.
fn parts(name: &str, stem: &str) -> Option<(u32, Ext, bool)> {
    let (id, ext) = name.strip_prefix('.')?.strip_prefix(stem)?.strip_prefix('.')?.split_once('.')?;
    let (process, n) = id.split_once('-')?;
    let counter = n.strip_suffix('w');
    counter.unwrap_or(n).parse::<u64>().ok()?;
    let ext = match ext {
        "tmp" => Ext::Tmp,
        "new" => Ext::New,
        "old" => Ext::Old,
        _ => return None,
    };
    Some((process.parse().ok()?, ext, counter.is_some()))
}

fn folder_of(target: &Path) -> &Path {
    target.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// The files in `folder` that saves of a file named `stem` left there. `may_read` is asked before the
/// folder, and then each file, is looked at.
fn left_in(folder: &Path, stem: &str, may_read: &dyn Fn(&Path) -> bool) -> Vec<Left> {
    if !may_read(folder) {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let left = entries.take(MAX_ENTRIES).flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let (process, ext, disposable) = parts(&name, stem)?;
        if !may_read(&entry.path()) {
            return None;
        }
        let about = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
        let save = Path::new(&name).file_stem()?.to_str()?.to_owned();
        Some(Left { path: entry.path(), save, process, ext, disposable, modified: about.modified().ok() })
    });
    left.collect()
}

/// Whole or partial copies of the file at `path` that a save left when it was cut short, newest first:
/// beside the file, and in the system's temporary folder, where the name alone says which file they
/// are of. A temporary file counts when the old content was copied aside too, or when its process no
/// longer runs. This applies to both marked and legacy names. Only folders and files that `may_read`
/// allows are looked at.
pub fn copies_left_by_a_save(path: &Path, may_read: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let target = file_there(path).unwrap_or_else(|_| path.to_path_buf());
    let Some(stem) = temp_stem(&target) else { return Vec::new() };
    let folder = folder_of(&target);
    let mut left = left_in(folder, &stem, &may_read);
    let elsewhere = std::env::temp_dir();
    if elsewhere != folder {
        left.extend(left_in(&elsewhere, &stem, &may_read));
    }
    let copied: HashSet<_> = left.iter().filter(|l| l.ext == Ext::Old).map(|l| l.save.clone()).collect();
    left.retain(|l| l.ext != Ext::Tmp || copied.contains(&l.save) || !process_runs(l.process));
    left.sort_by_key(|l| std::cmp::Reverse(l.modified));
    left.into_iter().map(|l| l.path).collect()
}

/// Removes marked `.tmp` files beside `path` if the save process has ended and no `.old` copy exists.
/// Cleanup keeps legacy `.tmp` files and recovery files with the `.old` or `.new` extension.
/// A shared folder can receive writes from another computer, so a candidate must be more than an
/// hour older than the saved file.
/// The first call for a file in this process looks at its folder. Nothing is removed unless `may_read`
/// allows the file itself and the system's temporary folder, where the old content can be, and
/// `may_write` is asked about each file. Best effort.
pub fn remove_unfinished(path: &Path, may_read: impl Fn(&Path) -> bool, may_write: impl Fn(&Path) -> bool) {
    static LOOKED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let Ok(target) = file_there(path) else { return };
    let first = LOOKED.lock().unwrap_or_else(PoisonError::into_inner).insert(target.clone());
    if first {
        remove_unfinished_of(&target, &may_read, &may_write);
    }
}

fn remove_unfinished_of(target: &Path, may_read: &dyn Fn(&Path) -> bool, may_write: &dyn Fn(&Path) -> bool) {
    let elsewhere = std::env::temp_dir();
    let Some(stem) = temp_stem(target).filter(|_| may_read(target) && may_read(&elsewhere)) else { return };
    let Some(before) = std::fs::metadata(target).and_then(|m| m.modified()).ok().and_then(|saved| saved.checked_sub(MIN_AGE)) else { return };
    let left = left_in(folder_of(target), &stem, may_read);
    let is_copied_aside = |l: &&Left| {
        let name = format!("{}.old", l.save);
        [folder_of(target), elsewhere.as_path()].iter().any(|folder| std::fs::symlink_metadata(folder.join(&name)).is_ok())
    };
    let old = left.iter().filter(|l| l.disposable && l.ext == Ext::Tmp && l.modified.is_some_and(|m| m < before) && !process_runs(l.process));
    for l in old.filter(|l| !is_copied_aside(l) && may_write(&l.path)) {
        let _ = std::fs::remove_file(&l.path);
    }
}

/// Whether the process `id` runs, as far as the system says: `true` when it does not say.
fn process_runs(id: u32) -> bool {
    #[cfg(windows)]
    {
        use winsafe::co;
        match winsafe::HPROCESS::OpenProcess(co::PROCESS::SYNCHRONIZE, false, id) {
            // A process that has ended stays there while another one holds a handle of it.
            Ok(process) => process.WaitForSingleObject(Some(0)) != Ok(co::WAIT::OBJECT_0),
            Err(e) => e != co::ERROR::INVALID_PARAMETER,
        }
    }
    #[cfg(unix)]
    {
        let Some(id) = i32::try_from(id).ok().filter(|id| *id > 0).and_then(rustix::process::Pid::from_raw) else { return true };
        rustix::process::test_kill_process(id) != Err(rustix::io::Errno::SRCH)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = id;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The id of a process that has ended.
    fn ended() -> u32 {
        let (program, args): (_, &[&str]) = if cfg!(windows) { ("cmd", &["/c", "exit"]) } else { ("true", &[]) };
        let mut child = std::process::Command::new(program).args(args).spawn().unwrap();
        child.wait().unwrap();
        child.id()
    }

    #[test]
    fn only_the_names_a_save_gives_are_its_files() {
        let of_doc = |name: &str| parts(name, "doc.vectorcraft");
        assert_eq!(of_doc(".doc.vectorcraft.41-7.tmp"), Some((41, Ext::Tmp, false)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7.old"), Some((41, Ext::Old, false)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7.new"), Some((41, Ext::New, false)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7w.tmp"), Some((41, Ext::Tmp, true)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7w.old"), Some((41, Ext::Old, true)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7w.new"), Some((41, Ext::New, true)));
        for name in [
            "doc.vectorcraft",
            "doc.vectorcraft.41-7.tmp",
            ".doc.vectorcraft.tmp",
            ".doc.vectorcraft.41.tmp",
            ".doc.vectorcraft.41-x.tmp",
            ".doc.vectorcraft.41-7ww.tmp",
            ".doc.vectorcraft.41-7.txt",
            ".doc.vectorcraft.41-7.tmp.bak",
            ".other.doc.vectorcraft.41-7.tmp",
            ".doc.vectorcraft.copy.41-7.tmp",
        ] {
            assert_eq!(of_doc(name), None, "{name}");
        }
    }

    #[test]
    fn only_old_marked_temporary_files_of_ended_processes_are_removed() {
        let dir = vectorcraft_testkit::TempDir::new("unfinished-saves");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"saved").unwrap();
        let saved = std::fs::metadata(&path).unwrap().modified().unwrap();
        let (me, gone) = (std::process::id(), ended());
        let leave = |name: String, age: Duration| {
            let file = std::fs::File::create(dir.join(&name)).unwrap();
            file.set_modified(saved - age).unwrap();
            name
        };
        let old = MIN_AGE * 2;
        let removed = leave(format!(".doc.vectorcraft.{gone}-1w.tmp"), old);
        let refused = leave(format!(".doc.vectorcraft.{gone}-2w.tmp"), old);
        let mut kept = vec![
            leave(format!(".doc.vectorcraft.{me}-3w.tmp"), old),
            leave(format!(".doc.vectorcraft.{gone}-4w.tmp"), MIN_AGE / 2),
            leave(format!(".doc.vectorcraft.{gone}-5w.tmp"), old),
            leave(format!(".doc.vectorcraft.{gone}-5w.old"), old),
            leave(format!(".doc.vectorcraft.{gone}-6w.new"), old),
            leave(format!(".other.vectorcraft.{gone}-7w.tmp"), old),
            leave(format!(".doc.vectorcraft.{gone}-9.tmp"), old),
            "doc.vectorcraft".to_owned(),
        ];
        kept.push(refused.clone());
        // One whose old content is in the system's temporary folder.
        let name = format!(".doc.vectorcraft.{gone}-8w");
        kept.push(leave(format!("{name}.tmp"), old));
        let elsewhere = std::env::temp_dir().join(format!("{name}.old"));
        std::fs::write(&elsewhere, b"old").unwrap();
        let names = || -> HashSet<_> { std::fs::read_dir(&*dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect() };
        let before = names();
        remove_unfinished_of(&path, &|file| file.starts_with(&*dir), &|_| true);
        assert_eq!(names(), before, "the temporary folder may not be looked at");
        remove_unfinished(&path, |_| true, |file| !file.ends_with(&refused));
        std::fs::remove_file(elsewhere).unwrap();
        assert!(!names().contains(&removed), "{:?}", names());
        assert_eq!(names(), kept.into_iter().collect());
    }

    #[test]
    fn the_copies_of_a_save_cut_short_are_found() {
        let dir = vectorcraft_testkit::TempDir::new("copies-of-a-cut-save");
        let path = dir.join("copies-of-a-cut-save.vectorcraft");
        let file = |rest: String| dir.join(format!(".copies-of-a-cut-save.vectorcraft.{rest}"));
        let (me, gone) = (std::process::id(), ended());
        // A save of this process that is under way, with nothing copied aside.
        std::fs::write(file(format!("{me}-0w.tmp")), b"writing").unwrap();
        std::fs::write(dir.join(format!(".other.vectorcraft.{gone}-0.tmp")), b"another file").unwrap();
        let copies = || copies_left_by_a_save(&path, |file| file.starts_with(&*dir));
        assert_eq!(copies(), Vec::<PathBuf>::new());
        let left = [format!("{me}-1w.tmp"), format!("{me}-1w.old"), format!("{gone}-2.tmp"), format!("{gone}-3w.new")].map(file);
        for copy in &left {
            std::fs::write(copy, b"whole").unwrap();
        }
        let found: HashSet<_> = copies().into_iter().map(|p| p.file_name().unwrap().to_owned()).collect();
        assert_eq!(found, left.iter().map(|p| p.file_name().unwrap().to_owned()).collect());
    }
}
