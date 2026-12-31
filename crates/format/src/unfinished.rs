//! The files that a save leaves when its process ends before it is done: `.{name}.{process}-{n}` with
//! the extension `tmp` (the new content), `old` (the file as it was, while the new content is copied
//! into it) or `new` (whole new content that an error message named).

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
    modified: Option<SystemTime>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ext {
    Tmp,
    New,
    Old,
}

/// The process and the extension in `name`, when it is a name that a save of the file `stem` gives
/// its temporary files.
fn parts(name: &str, stem: &str) -> Option<(u32, Ext)> {
    let (id, ext) = name.strip_prefix('.')?.strip_prefix(stem)?.strip_prefix('.')?.split_once('.')?;
    let (process, n) = id.split_once('-')?;
    n.parse::<u64>().ok()?;
    let ext = match ext {
        "tmp" => Ext::Tmp,
        "new" => Ext::New,
        "old" => Ext::Old,
        _ => return None,
    };
    Some((process.parse().ok()?, ext))
}

fn folder_of(target: &Path) -> &Path {
    target.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// The files in `folder` that saves of a file named `stem` left there.
fn left_in(folder: &Path, stem: &str) -> Vec<Left> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let left = entries.take(MAX_ENTRIES).flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let (process, ext) = parts(&name, stem)?;
        let about = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
        let save = Path::new(&name).file_stem()?.to_str()?.to_owned();
        Some(Left { path: entry.path(), save, process, ext, modified: about.modified().ok() })
    });
    left.collect()
}

/// Whole or partial copies of the file at `path` that a save left when it was cut short, newest first:
/// beside the file, and in the system's temporary folder, where the name alone says which file they
/// are of. A temporary file counts when the old content was copied aside too, or when its process no
/// longer runs.
pub fn copies_left_by_a_save(path: &Path) -> Vec<PathBuf> {
    let Ok(target) = file_there(path) else { return Vec::new() };
    let Some(stem) = temp_stem(&target) else { return Vec::new() };
    let folder = folder_of(&target);
    let mut left = left_in(folder, &stem);
    let elsewhere = std::env::temp_dir();
    if elsewhere != folder {
        left.extend(left_in(&elsewhere, &stem));
    }
    let copied: HashSet<_> = left.iter().filter(|l| l.ext == Ext::Old).map(|l| l.save.clone()).collect();
    left.retain(|l| l.ext != Ext::Tmp || copied.contains(&l.save) || !process_runs(l.process));
    left.sort_by_key(|l| std::cmp::Reverse(l.modified));
    left.into_iter().map(|l| l.path).collect()
}

/// Removes the temporary files that saves of the file at `path` left beside it when their process ended:
/// never one of a process that runs, one whose old content was copied aside (it is whole then), or
/// whole content that an error message named (its extension is `new`). A process of another computer
/// can write to a shared folder, so only files that are an hour older than the file itself are removed.
/// The first call for a file in this process looks at its folder, and `allowed` is asked about each
/// file. Best effort.
pub fn remove_unfinished(path: &Path, allowed: impl Fn(&Path) -> bool) {
    static LOOKED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let Ok(target) = file_there(path) else { return };
    let first = LOOKED.lock().unwrap_or_else(PoisonError::into_inner).insert(target.clone());
    if first {
        remove_unfinished_of(&target, allowed);
    }
}

fn remove_unfinished_of(target: &Path, allowed: impl Fn(&Path) -> bool) {
    let Some(stem) = temp_stem(target) else { return };
    let Some(before) = std::fs::metadata(target).and_then(|m| m.modified()).ok().and_then(|saved| saved.checked_sub(MIN_AGE)) else { return };
    let left = left_in(folder_of(target), &stem);
    let copied: HashSet<_> = left.iter().filter(|l| l.ext == Ext::Old).map(|l| &l.save).collect();
    let unfinished = left.iter().filter(|l| l.ext == Ext::Tmp && !copied.contains(&l.save) && l.modified.is_some_and(|m| m < before));
    for l in unfinished {
        if !process_runs(l.process) && allowed(&l.path) {
            let _ = std::fs::remove_file(&l.path);
        }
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
        assert_eq!(of_doc(".doc.vectorcraft.41-7.tmp"), Some((41, Ext::Tmp)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7.old"), Some((41, Ext::Old)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7.new"), Some((41, Ext::New)));
        for name in [
            "doc.vectorcraft",
            "doc.vectorcraft.41-7.tmp",
            ".doc.vectorcraft.tmp",
            ".doc.vectorcraft.41.tmp",
            ".doc.vectorcraft.41-x.tmp",
            ".doc.vectorcraft.41-7.txt",
            ".doc.vectorcraft.41-7.tmp.bak",
            ".other.doc.vectorcraft.41-7.tmp",
            ".doc.vectorcraft.copy.41-7.tmp",
        ] {
            assert_eq!(of_doc(name), None, "{name}");
        }
    }

    #[test]
    fn only_old_temporary_files_of_ended_processes_are_removed() {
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
        let removed = leave(format!(".doc.vectorcraft.{gone}-1.tmp"), old);
        let refused = leave(format!(".doc.vectorcraft.{gone}-2.tmp"), old);
        let mut kept = vec![
            leave(format!(".doc.vectorcraft.{me}-3.tmp"), old),
            leave(format!(".doc.vectorcraft.{gone}-4.tmp"), MIN_AGE / 2),
            leave(format!(".doc.vectorcraft.{gone}-5.tmp"), old),
            leave(format!(".doc.vectorcraft.{gone}-5.old"), old),
            leave(format!(".doc.vectorcraft.{gone}-6.new"), old),
            leave(format!(".other.vectorcraft.{gone}-7.tmp"), old),
            "doc.vectorcraft".to_owned(),
        ];
        kept.push(refused.clone());
        remove_unfinished(&path, |file| !file.ends_with(&refused));
        let left: HashSet<_> = std::fs::read_dir(&*dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert!(!left.contains(&removed), "{left:?}");
        assert_eq!(left, kept.into_iter().collect());
    }

    #[test]
    fn the_copies_of_a_save_cut_short_are_found() {
        let dir = vectorcraft_testkit::TempDir::new("copies-of-a-cut-save");
        let path = dir.join("copies-of-a-cut-save.vectorcraft");
        let file = |rest: String| dir.join(format!(".copies-of-a-cut-save.vectorcraft.{rest}"));
        let (me, gone) = (std::process::id(), ended());
        // A save of this process that is under way, with nothing copied aside.
        std::fs::write(file(format!("{me}-0.tmp")), b"writing").unwrap();
        std::fs::write(dir.join(format!(".other.vectorcraft.{gone}-0.tmp")), b"another file").unwrap();
        assert_eq!(copies_left_by_a_save(&path), Vec::<PathBuf>::new());
        let left = [format!("{me}-1.tmp"), format!("{me}-1.old"), format!("{gone}-2.tmp"), format!("{gone}-3.new")].map(file);
        for copy in &left {
            std::fs::write(copy, b"whole").unwrap();
        }
        let found: HashSet<_> = copies_left_by_a_save(&path).into_iter().map(|p| p.file_name().unwrap().to_owned()).collect();
        assert_eq!(found, left.iter().map(|p| p.file_name().unwrap().to_owned()).collect());
    }
}
