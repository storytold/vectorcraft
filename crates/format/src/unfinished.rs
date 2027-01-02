//! A save uses the stem `.{name}.{process}-{n}w{host}` for its temporary and recovery files. The extension
//! is `tmp` for new content, `old` for a copy of the original content, or `new` for whole new content
//! kept for recovery. An `unfinished` file marks a `.tmp` file that is still being written: cleanup
//! removes no other. It is made before the `.tmp` file, and goes after it. On Windows the system can leave
//! a second name of the original file with `~RF`, a number and `.TMP` after the name of the `.tmp` file, and
//! the mark counts for it too. An empty `keep` file marks a `.tmp` file whose whole content an error named.
//! The host hash identifies which computer can clean up a `.tmp` file.
//! Legacy stems omit the hash, and some omit the `w` too. Cleanup keeps both forms.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

use crate::atomic::{KEPT_MARK, UNFINISHED_MARK, file_there, temp_stem};

/// The eight-digit FNV-1a hash of this computer's name.
pub(crate) fn host_hash() -> &'static str {
    static HOST_HASH: OnceLock<String> = OnceLock::new();
    HOST_HASH.get_or_init(|| {
        #[cfg(windows)]
        let computer = std::env::var_os("COMPUTERNAME").unwrap_or_default();
        #[cfg(windows)]
        let name = computer.to_string_lossy();
        #[cfg(windows)]
        let bytes = name.as_bytes();
        #[cfg(unix)]
        let computer = rustix::system::uname();
        #[cfg(unix)]
        let bytes = computer.nodename().to_bytes();
        #[cfg(not(any(windows, unix)))]
        let bytes = b"";

        let hash = bytes.iter().fold(0x811c_9dc5_u32, |hash, &byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
        format!("{hash:08x}")
    })
}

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
    /// Whether the name marks this computer's save.
    disposable: bool,
    legacy_unmarked: bool,
    modified: Option<SystemTime>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ext {
    Tmp,
    New,
    Old,
    /// The second name that the system gives a file while `ReplaceFileW` replaces it.
    Replaced,
    /// The mark of the save's other files.
    Unfinished,
}

/// Whether `rest` follows `.tmp~RF` in the name that `ReplaceFileW` gives the file it replaces.
fn follows_replaced(rest: &str) -> bool {
    rest.strip_suffix(".TMP").is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The part of `name` that the files of one save share: all before the extension.
fn save_in(name: &str) -> Option<&str> {
    let replaced = name.rsplit_once(".tmp~RF").filter(|(_, rest)| follows_replaced(rest));
    Some(replaced.or_else(|| name.rsplit_once('.'))?.0)
}

/// Returns the process ID, extension, and whether the name is local or unmarked.
fn parts(name: &str, stem: &str) -> Option<(u32, Ext, bool, bool)> {
    let (id, ext) = name.strip_prefix('.')?.strip_prefix(stem)?.strip_prefix('.')?.split_once('.')?;
    let (process, n) = id.split_once('-')?;
    let (counter, host) = n.split_once('w').map_or((n, None), |(counter, host)| (counter, Some(host)));
    counter.parse::<u64>().ok()?;
    if host.is_some_and(|host| !host.is_empty() && (host.len() != 8 || !host.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))) {
        return None;
    }
    let ext = match ext {
        "tmp" => Ext::Tmp,
        "new" => Ext::New,
        "old" => Ext::Old,
        UNFINISHED_MARK => Ext::Unfinished,
        _ if ext.strip_prefix("tmp~RF").is_some_and(follows_replaced) => Ext::Replaced,
        _ => return None,
    };
    Some((process.parse().ok()?, ext, host == Some(host_hash()), host.is_none()))
}

/// The stem that a save's file named `name` has, when `name` has the form of one.
fn stem_in(name: &str) -> Option<&str> {
    Some(save_in(name)?.strip_prefix('.')?.rsplit_once('.')?.0)
}

/// Whether the file system takes the name of `file`, which has the stem `named`, with `stem` in its
/// place for the same file, as one that ignores case does.
fn same_with_stem(file: &Path, name: &str, named: &str, stem: &str) -> bool {
    let Some(rest) = name.strip_prefix('.').and_then(|name| name.strip_prefix(named)) else { return false };
    let Ok(other) = std::fs::canonicalize(file.with_file_name(format!(".{stem}{rest}"))) else { return false };
    std::fs::canonicalize(file).is_ok_and(|file| file == other)
}

fn folder_of(target: &Path) -> &Path {
    target.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// The files in `folder` that saves of a file named `stem` left there. The name can differ in case where
/// the file system ignores case. `may_read` is asked before the folder, and then each file, is looked at.
/// Also whether these are all of them: not where the folder has more than [`MAX_ENTRIES`], or where an entry
/// can't be looked at.
fn left_in(folder: &Path, stem: &str, may_read: &dyn Fn(&Path) -> bool) -> (Vec<Left>, bool) {
    if !may_read(folder) {
        return (Vec::new(), false);
    }
    let Ok(mut entries) = std::fs::read_dir(folder) else { return (Vec::new(), false) };
    let mut all = true;
    let left = entries.by_ref().take(MAX_ENTRIES).filter_map(|entry| {
        let Ok(entry) = entry else {
            all = false;
            return None;
        };
        let name = entry.file_name().into_string().ok()?;
        let named = stem_in(&name)?;
        let (process, ext, disposable, legacy_unmarked) = parts(&name, named)?;
        if !may_read(&entry.path()) {
            all = false;
            return None;
        }
        if named != stem && !same_with_stem(&entry.path(), &name, named, stem) {
            return None;
        }
        let Ok(about) = entry.metadata() else {
            all = false;
            return None;
        };
        let save = save_in(&name)?.to_owned();
        about.is_file().then(|| Left { path: entry.path(), save, process, ext, disposable, legacy_unmarked, modified: about.modified().ok() })
    });
    let left = left.collect();
    (left, all && entries.next().is_none())
}

/// Whole or partial copies of the file at `path` that a save left when it was cut short, newest first:
/// beside the file, and in the system's temporary folder, where the name alone says which file they
/// are of. A temporary file counts when it has an `.old` partner, or a `.keep` file beside it or in the
/// system's temporary folder. If its process no longer runs, it also counts if its name has this
/// computer's hash or no `w`. Only folders and files that `may_read` allows are looked at.
pub fn copies_left_by_a_save(path: &Path, may_read: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let target = file_there(path).unwrap_or_else(|_| path.to_path_buf());
    let Some(stem) = temp_stem(&target) else { return Vec::new() };
    let folder = folder_of(&target);
    let (mut left, _) = left_in(folder, &stem, &may_read);
    let elsewhere = std::env::temp_dir();
    if elsewhere != folder {
        // It can be the same folder by another path (a relative one, a link).
        let beside: HashSet<_> = left.iter().filter_map(|l| std::fs::canonicalize(&l.path).ok()).collect();
        let is_listed = |l: &Left| std::fs::canonicalize(&l.path).is_ok_and(|file| beside.contains(&file));
        left.extend(left_in(&elsewhere, &stem, &may_read).0.into_iter().filter(|l| !is_listed(l)));
    }
    let copied: HashSet<_> = left.iter().filter(|l| l.ext == Ext::Old).map(|l| l.save.clone()).collect();
    let is_marked = |l: &Left| {
        let name = format!("{}.{KEPT_MARK}", l.save);
        [folder_of(&l.path), elsewhere.as_path()].iter().any(|folder| {
            let mark = folder.join(&name);
            may_read(folder) && may_read(&mark) && std::fs::symlink_metadata(&mark).is_ok()
        })
    };
    left.retain(|l| match l.ext {
        Ext::New | Ext::Old => true,
        Ext::Tmp => copied.contains(&l.save) || ((l.disposable || l.legacy_unmarked) && !process_runs(l.process)) || is_marked(l),
        // No copy of their own: a mark, and a second name of the file that the save did not replace.
        Ext::Unfinished | Ext::Replaced => false,
    });
    left.sort_by_key(|l| std::cmp::Reverse(l.modified));
    left.into_iter().map(|l| l.path).collect()
}

/// Removes this computer's `.tmp` files beside `path` that an `.unfinished` file marks as not whole, if the
/// process has ended and neither an `.old` copy nor a `.keep` file, which marks content that an error named,
/// exists. The names that `ReplaceFileW` left for the same mark go too, and then the mark. A mark whose
/// process has ended also goes when it has no file and the whole folder could be looked at. A file without
/// the `.unfinished` mark, or with an empty one, can be the only whole copy and stays. A candidate must be
/// more than an hour older than the saved file. The first call for a file in this process looks at its
/// folder. Nothing is removed unless `may_read` allows the file itself and the system's temporary folder,
/// where the old content can be, and `may_write` is asked about each file. Best effort.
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
    let (left, all) = left_in(folder_of(target), &stem, may_read);
    // Only a name that is not there says that the file can go: one that can't be looked at does not.
    let is_there = |file: PathBuf| !matches!(std::fs::symlink_metadata(file), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    let is_kept = |l: &&Left| {
        let names = ["old", KEPT_MARK].map(|ext| format!("{}.{ext}", l.save));
        [folder_of(target), elsewhere.as_path()].iter().any(|folder| names.iter().any(|name| is_there(folder.join(name))))
    };
    let is_unfinished = |l: &&Left| {
        let mark = l.path.with_file_name(format!("{}.{UNFINISHED_MARK}", l.save));
        may_read(&mark) && std::fs::symlink_metadata(mark).is_ok_and(|mark| mark.is_file() && mark.len() > 0)
    };
    let is_content = |l: &&Left| matches!(l.ext, Ext::Tmp | Ext::Replaced);
    let old = left.iter().filter(|l| l.disposable && is_content(l) && l.modified.is_some_and(|m| m < before) && !process_runs(l.process));
    for l in old.filter(|l| is_unfinished(l) && !is_kept(l) && may_write(&l.path)) {
        let _ = std::fs::remove_file(&l.path);
    }
    // A mark stays as long as a file that it marks, and where such a file may not have been seen.
    if !all {
        return;
    }
    let marked: HashSet<_> = left.iter().filter(|l| is_content(l) && is_there(l.path.clone())).map(|l| l.save.as_str()).collect();
    let marks = left.iter().filter(|l| l.disposable && l.ext == Ext::Unfinished && !marked.contains(l.save.as_str()));
    for l in marks.filter(|l| !is_there(l.path.with_extension("tmp")) && !process_runs(l.process) && may_write(&l.path)) {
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

    fn foreign_hash() -> &'static str {
        if host_hash() == "00000000" { "00000001" } else { "00000000" }
    }

    #[test]
    fn only_the_names_a_save_gives_are_its_files() {
        let of_doc = |name: &str| parts(name, "doc.vectorcraft");
        let host = host_hash();
        assert_eq!(of_doc(".doc.vectorcraft.41-7.tmp"), Some((41, Ext::Tmp, false, true)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7.old"), Some((41, Ext::Old, false, true)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7.new"), Some((41, Ext::New, false, true)));
        assert_eq!(of_doc(".doc.vectorcraft.41-7w.tmp"), Some((41, Ext::Tmp, false, false)));
        assert_eq!(of_doc(&format!(".doc.vectorcraft.41-7w{host}.tmp")), Some((41, Ext::Tmp, true, false)));
        assert_eq!(of_doc(&format!(".doc.vectorcraft.41-7w{host}.old")), Some((41, Ext::Old, true, false)));
        assert_eq!(of_doc(&format!(".doc.vectorcraft.41-7w{host}.new")), Some((41, Ext::New, true, false)));
        assert_eq!(of_doc(&format!(".doc.vectorcraft.41-7w{}.tmp", foreign_hash())), Some((41, Ext::Tmp, false, false)));
        assert_eq!(of_doc(&format!(".doc.vectorcraft.41-7w{host}.unfinished")), Some((41, Ext::Unfinished, true, false)));
        let replaced = format!(".doc.vectorcraft.41-7w{host}.tmp~RF1a2B3c.TMP");
        assert_eq!(of_doc(&replaced), Some((41, Ext::Replaced, true, false)));
        assert_eq!(stem_in(&replaced), Some("doc.vectorcraft"));
        assert_eq!(stem_in(&format!(".a.tmp~RF1.TMP.41-7w{host}.tmp")), Some("a.tmp~RF1.TMP"));
        for name in [
            ".doc.vectorcraft.41-7.tmp~RF.TMP",
            ".doc.vectorcraft.41-7.tmp~RF1g.TMP",
            ".doc.vectorcraft.41-7.tmp~RF12.tmp",
            ".doc.vectorcraft.41-7.old~RF12.TMP",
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
            if name.ends_with(".tmp") {
                crate::atomic::mark_unfinished(&dir.join(&name), crate::atomic::create_private).unwrap();
            }
            name
        };
        let old = MIN_AGE * 2;
        let host = host_hash();
        let removed = leave(format!(".doc.vectorcraft.{gone}-1w{host}.tmp"), old);
        let refused = leave(format!(".doc.vectorcraft.{gone}-2w{host}.tmp"), old);
        let mut kept = vec![
            leave(format!(".doc.vectorcraft.{me}-3w{host}.tmp"), old),
            leave(format!(".doc.vectorcraft.{gone}-4w{host}.tmp"), MIN_AGE / 2),
            leave(format!(".doc.vectorcraft.{gone}-5w{host}.tmp"), old),
            leave(format!(".doc.vectorcraft.{gone}-5w{host}.old"), old),
            leave(format!(".doc.vectorcraft.{gone}-6w{host}.new"), old),
            leave(format!(".other.vectorcraft.{gone}-7w{host}.tmp"), old),
            leave(format!(".doc.vectorcraft.{gone}-9.tmp"), old),
            leave(format!(".doc.vectorcraft.{gone}-10w{}.tmp", foreign_hash()), old),
            leave(format!(".doc.vectorcraft.{gone}-11w.tmp"), old),
            "doc.vectorcraft".to_owned(),
        ];
        kept.push(refused.clone());
        // This save keeps its old content in the system's temporary folder.
        let name = format!(".doc.vectorcraft.{gone}-8w{host}");
        kept.push(leave(format!("{name}.tmp"), old));
        let elsewhere = std::env::temp_dir().join(format!("{name}.old"));
        std::fs::write(&elsewhere, b"old").unwrap();
        // The mark of a file that stays does too.
        let marks: Vec<_> = kept.iter().filter_map(|name| Some(format!("{}.{UNFINISHED_MARK}", name.strip_suffix(".tmp")?))).collect();
        kept.extend(marks);
        let names = || -> HashSet<_> { std::fs::read_dir(&*dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect() };
        let before = names();
        remove_unfinished_of(&path, &|file| file.starts_with(&*dir), &|_| true);
        assert_eq!(names(), before, "the temporary folder may not be looked at");
        remove_unfinished(&path, |_| true, |file| !file.ends_with(&refused));
        std::fs::remove_file(elsewhere).unwrap();
        assert!(!names().contains(&removed), "{:?}", names());
        assert_eq!(names(), kept.into_iter().collect());
    }

    /// The second names that the system leaves of a file go with the temporary file of the same mark, and the
    /// mark goes after them. One without a mark stays, as does one whose process runs. A mark without a file
    /// goes too, unless its process runs.
    #[test]
    fn marked_second_names_and_marks_without_a_file_are_removed() {
        let dir = vectorcraft_testkit::TempDir::new("second-names-left");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"saved").unwrap();
        let saved = std::fs::metadata(&path).unwrap().modified().unwrap();
        let (me, gone, host) = (std::process::id(), ended(), host_hash());
        let leave = |save: &str, ext: &str| {
            let name = format!(".doc.vectorcraft.{save}w{host}.{ext}");
            let file = dir.join(&name);
            std::fs::write(&file, b"left").unwrap();
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(saved - MIN_AGE * 2).unwrap();
            name
        };
        let (both, second, alone) = (format!("{gone}-1"), format!("{gone}-2"), format!("{gone}-3"));
        let (unmarked, running) = (format!("{gone}-4"), format!("{me}-5"));
        for (save, ext) in [
            (&both, "tmp"),
            (&both, "tmp~RF1a2b.TMP"),
            (&both, "unfinished"),
            (&second, "tmp~RF7.TMP"),
            (&second, "unfinished"),
            (&alone, "unfinished"),
        ] {
            leave(save, ext);
        }
        let mut stay = vec!["doc.vectorcraft".to_owned(), leave(&unmarked, "tmp~RF1a2b.TMP")];
        stay.extend(["tmp~RF1a2b.TMP", "unfinished"].map(|ext| leave(&running, ext)));
        stay.push(leave(&format!("{me}-6"), "unfinished"));
        assert_eq!(copies_left_by_a_save(&path, |file| file.starts_with(&*dir)), [dir.join(format!(".doc.vectorcraft.{both}w{host}.tmp"))]);
        remove_unfinished_of(&path, &|_| true, &|_| true);
        let names: HashSet<_> = std::fs::read_dir(&*dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(names, stay.into_iter().collect());
    }

    /// The file of a mark can be one that the cleanup may not look at.
    #[test]
    fn a_mark_stays_where_a_file_could_not_be_looked_at() {
        let dir = vectorcraft_testkit::TempDir::new("mark-of-an-unseen-file");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"saved").unwrap();
        let save = format!(".doc.vectorcraft.{}-1w{}", ended(), host_hash());
        let (second, mark) = (dir.join(format!("{save}.tmp~RF7.TMP")), dir.join(format!("{save}.{UNFINISHED_MARK}")));
        for file in [&second, &mark] {
            std::fs::write(file, b"left").unwrap();
        }
        let there = || [&second, &mark].map(|file| file.exists());
        remove_unfinished_of(&path, &|file| file != second, &|_| true);
        assert_eq!(there(), [true, true]);
        std::fs::remove_file(&second).unwrap();
        remove_unfinished_of(&path, &|_| true, &|_| true);
        assert_eq!(there(), [false, false]);
    }

    /// Whole content stays when nothing says that it is unfinished: the mark that an error's file got was
    /// never made or is gone, or the unfinished mark could only be emptied.
    #[test]
    fn a_temporary_file_without_an_unfinished_mark_is_not_removed() {
        let dir = vectorcraft_testkit::TempDir::new("no-unfinished-mark");
        let path = dir.join("no-unfinished-mark.vectorcraft");
        std::fs::write(&path, b"saved").unwrap();
        let saved = std::fs::metadata(&path).unwrap().modified().unwrap();
        let (gone, host) = (ended(), host_hash());
        let files = [1, 2, 3].map(|n| {
            let tmp = dir.join(format!(".no-unfinished-mark.vectorcraft.{gone}-{n}w{host}.tmp"));
            std::fs::write(&tmp, b"new").unwrap();
            std::fs::File::options().write(true).open(&tmp).unwrap().set_modified(saved - MIN_AGE * 2).unwrap();
            tmp
        });
        let [named, emptied, unfinished] = &files;
        crate::atomic::mark_kept(named, crate::atomic::create_private);
        std::fs::remove_file(named.with_extension(KEPT_MARK)).unwrap();
        std::fs::write(emptied.with_extension(UNFINISHED_MARK), b"").unwrap();
        crate::atomic::mark_unfinished(unfinished, crate::atomic::create_private).unwrap();
        remove_unfinished_of(&path, &|_| true, &|_| true);
        assert_eq!(files.each_ref().map(|tmp| std::fs::read(tmp).ok()), [Some(b"new".to_vec()), Some(b"new".to_vec()), None]);
    }

    /// Recovery files are listed once when the document's folder is the system's temporary folder by
    /// another path.
    #[test]
    fn copies_in_the_temporary_folder_by_another_path_are_listed_once() {
        let dir = vectorcraft_testkit::TempDir::new("one-folder-two-paths");
        let folder = dir.join("..");
        assert_eq!(folder.canonicalize().unwrap(), std::env::temp_dir().canonicalize().unwrap());
        let stem = format!("one-folder-two-paths-{}.vectorcraft", std::process::id());
        let name = format!(".{stem}.{}-1w{}.old", std::process::id(), host_hash());
        std::fs::write(folder.join(&name), b"old").unwrap();
        let copies = copies_left_by_a_save(&folder.join(&stem), |_| true);
        let by_one_path = copies_left_by_a_save(&folder.join(&stem), |file| !file.starts_with(&*dir));
        std::fs::remove_file(folder.join(&name)).unwrap();
        assert_eq!(copies, [folder.join(&name)]);
        assert_eq!(by_one_path, [std::env::temp_dir().join(&name)], "the other path may not be read");
    }

    /// Whole content that an error names under its `.tmp` name stays, whether the mark is beside it or in
    /// the system's temporary folder, also where an unfinished mark is left. Without a mark that keeps it,
    /// the same file is removed.
    #[test]
    fn a_temporary_file_that_an_error_named_is_not_removed() {
        let dir = vectorcraft_testkit::TempDir::new("named-unfinished");
        let path = dir.join("named-unfinished.vectorcraft");
        std::fs::write(&path, b"saved").unwrap();
        let saved = std::fs::metadata(&path).unwrap().modified().unwrap();
        let (gone, host) = (ended(), host_hash());
        let whole = |n: u32| {
            let tmp = dir.join(format!(".named-unfinished.vectorcraft.{gone}-{n}w{host}.tmp"));
            std::fs::write(&tmp, b"new").unwrap();
            std::fs::File::options().write(true).open(&tmp).unwrap().set_modified(saved - MIN_AGE * 2).unwrap();
            crate::atomic::mark_unfinished(&tmp, crate::atomic::create_private).unwrap();
            tmp
        };
        let (beside, elsewhere) = (whole(1), whole(2));
        // The name is taken, so the content can be neither renamed nor copied to it.
        std::fs::write(beside.with_extension("new"), b"another file").unwrap();
        assert_eq!(crate::atomic::keep_whole(&beside), beside);
        crate::atomic::mark_kept(&elsewhere, |_| Err(std::io::ErrorKind::PermissionDenied.into()));
        let marks = [beside.with_extension(KEPT_MARK), std::env::temp_dir().join(elsewhere.with_extension(KEPT_MARK).file_name().unwrap())];
        remove_unfinished_of(&path, &|_| true, &|_| true);
        let kept = [&beside, &elsewhere].map(|tmp| std::fs::read(tmp).ok());
        for mark in marks {
            std::fs::remove_file(mark).unwrap();
        }
        assert_eq!(kept, [Some(b"new".to_vec()), Some(b"new".to_vec())]);
        remove_unfinished_of(&path, &|_| true, &|_| true);
        assert_eq!([&beside, &elsewhere].map(|tmp| tmp.exists()), [false, false], "without a mark");
    }

    /// The copies of a document opened by a name in another case are found where the file system takes
    /// both names for one file, and are another document's elsewhere.
    #[test]
    fn copies_are_found_by_the_case_rules_of_the_file_system() {
        let dir = vectorcraft_testkit::TempDir::new("copies-in-another-case");
        let copy = dir.join(format!(".cased-\u{e4}pfel.vectorcraft.{}-1w{}.old", std::process::id(), host_hash()));
        std::fs::write(&copy, b"old").unwrap();
        let probe = dir.join("cased-\u{e4}pfel.probe");
        std::fs::write(&probe, b"").unwrap();
        let found = |name: &str| copies_left_by_a_save(&dir.join(name), |file| file.starts_with(&*dir));
        assert_eq!(found("cased-\u{e4}pfel.vectorcraft"), std::slice::from_ref(&copy));
        let ignores_case = dir.join("CASED-\u{c4}PFEL.PROBE").exists();
        assert_eq!(found("CASED-\u{c4}PFEL.VECTORCRAFT"), if ignores_case { vec![copy] } else { vec![] });
        assert_eq!(found("cased-other.vectorcraft"), Vec::<PathBuf>::new());
    }

    /// Content that an error named under its `.tmp` name is found while its process runs, by the mark
    /// beside it or in the system's temporary folder. A mark that may not be read is not looked at.
    #[test]
    fn a_marked_temporary_file_is_found_while_its_process_runs() {
        let dir = vectorcraft_testkit::TempDir::new("marked-running");
        let path = dir.join("marked-running.vectorcraft");
        let written = |n: u32| {
            let tmp = dir.join(format!(".marked-running.vectorcraft.{}-{n}w{}.tmp", std::process::id(), host_hash()));
            std::fs::write(&tmp, b"new").unwrap();
            tmp
        };
        let (beside, elsewhere, _unmarked) = (written(1), written(2), written(3));
        crate::atomic::mark_kept(&beside, crate::atomic::create_private);
        crate::atomic::mark_kept(&elsewhere, |_| Err(std::io::ErrorKind::PermissionDenied.into()));
        let all: HashSet<_> = copies_left_by_a_save(&path, |_| true).into_iter().collect();
        let confined = copies_left_by_a_save(&path, |file| file.starts_with(&*dir) && file != elsewhere);
        let unread = copies_left_by_a_save(&path, |file| file.extension().is_none_or(|ext| ext != KEPT_MARK));
        std::fs::remove_file(std::env::temp_dir().join(elsewhere.with_extension(KEPT_MARK).file_name().unwrap())).unwrap();
        assert_eq!(all, HashSet::from([beside.clone(), elsewhere]));
        assert_eq!(confined, [beside]);
        assert_eq!(unread, Vec::<PathBuf>::new());
    }

    #[test]
    fn the_copies_of_a_save_cut_short_are_found() {
        let dir = vectorcraft_testkit::TempDir::new("copies-of-a-cut-save");
        let path = dir.join("copies-of-a-cut-save.vectorcraft");
        let file = |rest: String| dir.join(format!(".copies-of-a-cut-save.vectorcraft.{rest}"));
        let (me, gone) = (std::process::id(), ended());
        let (host, foreign) = (host_hash(), foreign_hash());
        std::fs::write(file(format!("{me}-0w{host}.tmp")), b"writing").unwrap();
        std::fs::write(file(format!("{gone}-0w{foreign}.tmp")), b"foreign").unwrap();
        std::fs::write(file(format!("{gone}-0w.tmp")), b"legacy").unwrap();
        std::fs::write(dir.join(format!(".other.vectorcraft.{gone}-0.tmp")), b"another file").unwrap();
        let copies = || copies_left_by_a_save(&path, |file| file.starts_with(&*dir));
        assert_eq!(copies(), Vec::<PathBuf>::new());
        let left = [
            format!("{me}-1w{host}.tmp"),
            format!("{me}-1w{host}.old"),
            format!("{gone}-2.tmp"),
            format!("{gone}-3w{host}.new"),
            format!("{gone}-4w{host}.tmp"),
            format!("{gone}-5w{foreign}.tmp"),
            format!("{gone}-5w{foreign}.old"),
        ]
        .map(file);
        for copy in &left {
            std::fs::write(copy, b"whole").unwrap();
        }
        let found: HashSet<_> = copies().into_iter().map(|p| p.file_name().unwrap().to_owned()).collect();
        assert_eq!(found, left.iter().map(|p| p.file_name().unwrap().to_owned()).collect());
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_finds_copies_beside_its_target() {
        let dir = vectorcraft_testkit::TempDir::new("copies-of-dangling-link");
        let folder = dir.join("documents");
        std::fs::create_dir(&folder).unwrap();
        let link = dir.join("link.vectorcraft");
        std::os::unix::fs::symlink("documents/doc.vectorcraft", &link).unwrap();
        let folder = folder.canonicalize().unwrap();
        let copy = folder.join(format!(".doc.vectorcraft.{}-1w{}.old", std::process::id(), host_hash()));
        std::fs::write(&copy, b"old").unwrap();
        assert_eq!(copies_left_by_a_save(&link, |path| path.starts_with(&folder)), [copy]);
    }
}
