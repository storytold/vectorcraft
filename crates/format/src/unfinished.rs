//! A save uses the stem `.{name}.{process}-{n}w{host}` for its temporary and recovery files. The extension
//! is `tmp` for new content, `old` for a copy of the original content, or `new` for whole new content
//! kept for recovery. An `unfinished` file that says `{process}-{n}w{host}` marks the `.tmp` file of that
//! save, which is still being written: cleanup removes no other. An empty `keep` file marks a `.tmp`
//! file whose whole content an error named.
//! A name that is too long for these files, as it is or with its accents as characters of their own, is cut
//! ([`temp_stem`]). Earlier versions named some of them another way ([`stems_of`]).
//! The host hash identifies which computer can clean up a `.tmp` file.
//! Legacy stems omit the hash, and some omit the `w` too. Cleanup keeps both forms.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

use crate::atomic::{GENERIC_STEM, KEPT_MARK, UNFINISHED_MARK, file_there, marks_unfinished, open_mark, stems_of, temp_stem};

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
        _ => return None,
    };
    Some((process.parse().ok()?, ext, host == Some(host_hash()), host.is_none()))
}

/// The stem that a save's file named `name` has, when `name` has the form of one.
fn stem_in(name: &str) -> Option<&str> {
    let (save, _) = name.strip_prefix('.')?.rsplit_once('.')?;
    Some(save.rsplit_once('.')?.0)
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

/// The files in `folder` that saves of a file with one of `stems` left there. The name can differ in case, or in
/// how its accents are stored, where the file system ignores that, but one with the [`GENERIC_STEM`] is no file's.
/// `may_read` is asked before the folder, and then each file, is looked at.
fn left_in(folder: &Path, stems: &[String], may_read: &dyn Fn(&Path) -> bool) -> Vec<Left> {
    if !may_read(folder) {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let left = entries.take(MAX_ENTRIES).flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let named = stem_in(&name).filter(|named| *named != GENERIC_STEM)?;
        let (process, ext, disposable, legacy_unmarked) = parts(&name, named)?;
        let has = |stem: &String| named == stem || same_with_stem(&entry.path(), &name, named, stem);
        if !may_read(&entry.path()) || !stems.iter().any(has) {
            return None;
        }
        let about = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
        let save = Path::new(&name).file_stem()?.to_str()?.to_owned();
        Some(Left { path: entry.path(), save, process, ext, disposable, legacy_unmarked, modified: about.modified().ok() })
    });
    left.collect()
}

/// Whole or partial copies of the file at `path` that a save left when it was cut short, newest first:
/// beside the file, and in the system's temporary folder, where the name alone says which file they
/// are of. A temporary file counts when it has an `.old` partner, or a `.keep` file beside it or in the
/// system's temporary folder. If its process no longer runs, it also counts if its name has this
/// computer's hash or no `w`. Only folders and files that `may_read` allows are looked at.
pub fn copies_left_by_a_save(path: &Path, may_read: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let target = file_there(path).unwrap_or_else(|_| path.to_path_buf());
    let stems = stems_of(&target);
    if stems.is_empty() {
        return Vec::new();
    }
    let folder = folder_of(&target);
    let mut left = left_in(folder, &stems, &may_read);
    let elsewhere = std::env::temp_dir();
    if elsewhere != folder {
        // It can be the same folder by another path (a relative one, a link).
        let beside: HashSet<_> = left.iter().filter_map(|l| std::fs::canonicalize(&l.path).ok()).collect();
        let is_listed = |l: &Left| std::fs::canonicalize(&l.path).is_ok_and(|file| beside.contains(&file));
        left.extend(left_in(&elsewhere, &stems, &may_read).into_iter().filter(|l| !is_listed(l)));
    }
    let copied: HashSet<_> = left.iter().filter(|l| l.ext == Ext::Old).map(|l| l.save.clone()).collect();
    let is_marked = |l: &Left| {
        let name = format!("{}.{KEPT_MARK}", l.save);
        [folder_of(&l.path), elsewhere.as_path()].iter().any(|folder| {
            let mark = folder.join(&name);
            may_read(folder) && may_read(&mark) && std::fs::symlink_metadata(&mark).is_ok()
        })
    };
    left.retain(|l| {
        l.ext != Ext::Tmp || copied.contains(&l.save) || ((l.disposable || l.legacy_unmarked) && !process_runs(l.process)) || is_marked(l)
    });
    left.sort_by_key(|l| std::cmp::Reverse(l.modified));
    left.into_iter().map(|l| l.path).collect()
}

/// Removes this computer's `.tmp` files beside `path` that an `.unfinished` file marks as not whole, if the
/// process has ended and neither an `.old` copy nor a `.keep` file, which marks content that an error named,
/// exists. A file without the `.unfinished` mark can be the only whole copy and stays, also when an empty
/// file or one that does not name its save has the mark's name. A candidate must be more than an hour older
/// than the saved file.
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
    // The files that earlier versions named another way have no mark that names their save, so none of them can go.
    let left = left_in(folder_of(target), &[stem], may_read);
    // Only a name that is not there says that the file can go: one that can't be looked at does not.
    let is_there = |file: PathBuf| !matches!(std::fs::symlink_metadata(file), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    let is_kept = |l: &&Left| {
        let names = ["old", KEPT_MARK].map(|ext| format!("{}.{ext}", l.save));
        [folder_of(target), elsewhere.as_path()].iter().any(|folder| names.iter().any(|name| is_there(folder.join(name))))
    };
    let is_unfinished = |l: &&Left| {
        let mark = l.path.with_extension(UNFINISHED_MARK);
        may_read(&mark) && marks_unfinished(open_mark(&mark), &l.path)
    };
    let old = left.iter().filter(|l| l.disposable && l.ext == Ext::Tmp && l.modified.is_some_and(|m| m < before) && !process_runs(l.process));
    for l in old.filter(|l| is_unfinished(l) && !is_kept(l) && may_write(&l.path)) {
        let mark = l.path.with_extension(UNFINISHED_MARK);
        if std::fs::remove_file(&l.path).is_ok() && may_write(&mark) {
            let _ = std::fs::remove_file(mark);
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

    /// Whole content stays when nothing says that it is unfinished: the mark that an error's file got was
    /// never made or is gone, or the unfinished mark could only be emptied, also after it was moved and
    /// another save's mark got its name.
    #[test]
    fn a_temporary_file_without_an_unfinished_mark_is_not_removed() {
        let dir = vectorcraft_testkit::TempDir::new("no-unfinished-mark");
        let path = dir.join("no-unfinished-mark.vectorcraft");
        std::fs::write(&path, b"saved").unwrap();
        let saved = std::fs::metadata(&path).unwrap().modified().unwrap();
        let (gone, host) = (ended(), host_hash());
        let files = [1, 2, 3, 4].map(|n| {
            let tmp = dir.join(format!(".no-unfinished-mark.vectorcraft.{gone}-{n}w{host}.tmp"));
            std::fs::write(&tmp, b"new").unwrap();
            std::fs::File::options().write(true).open(&tmp).unwrap().set_modified(saved - MIN_AGE * 2).unwrap();
            tmp
        });
        let [named, emptied, replaced, unfinished] = &files;
        crate::atomic::mark_kept(named, crate::atomic::create_private);
        std::fs::remove_file(named.with_extension(KEPT_MARK)).unwrap();
        std::fs::write(emptied.with_extension(UNFINISHED_MARK), b"").unwrap();
        crate::atomic::mark_unfinished(unfinished, crate::atomic::create_private).unwrap();

        let marked = crate::atomic::mark_unfinished(replaced, crate::atomic::create_private);
        let mark = replaced.with_extension(UNFINISHED_MARK);
        std::fs::rename(&mark, dir.join("moved")).unwrap();
        let another = std::fs::read(unfinished.with_extension(UNFINISHED_MARK)).unwrap();
        std::fs::write(&mark, &another).unwrap();
        let denied = |_: &Path| -> std::io::Result<()> { Err(std::io::ErrorKind::PermissionDenied.into()) };
        crate::atomic::unmark_filled(Ok(()), Some(marked), replaced, denied, open_mark).unwrap();

        remove_unfinished_of(&path, &|_| true, &|_| true);
        let whole = || Some(b"new".to_vec());
        assert_eq!(files.each_ref().map(|tmp| std::fs::read(tmp).ok()), [whole(), whole(), whole(), None]);
        assert_eq!(std::fs::read(mark).unwrap(), another);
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
    /// both names for one file, and are another document's elsewhere. That also goes for a name that is too
    /// long for its copies, whose stem is the start of it. Another name that starts the same has other
    /// copies, and the ones with the stem that earlier versions gave every long name belong to none. A file
    /// named as the stem of another one has copies of its own.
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

        std::fs::write(dir.join(format!(".vectorcraft.{}-1w{}.old", std::process::id(), host_hash())), b"old").unwrap();
        let start = format!("cased-\u{e4}pfel{}", "-long".repeat(40));
        let name = format!("{start}.vectorcraft");
        let copy = crate::atomic::temp_path(&dir.join(&name)).unwrap().with_extension("old");
        std::fs::write(&copy, b"old").unwrap();
        assert_eq!(found(&name), std::slice::from_ref(&copy));
        let in_another_case = if ignores_case { vec![copy] } else { vec![] };
        for cased in [name.to_uppercase(), format!("{start}.VECTORCRAFT")] {
            assert_eq!(found(&cased), in_another_case, "{cased}");
        }
        for other in [format!("{start}.other").as_str(), "vectorcraft", "VectorCraft"] {
            assert_eq!(found(other), Vec::<PathBuf>::new(), "{other}");
        }
        let named = dir.join("vectorcraft");
        let copy = crate::atomic::temp_path(&named).unwrap().with_extension("old");
        std::fs::write(&copy, b"old").unwrap();
        let alike = temp_stem(&named).unwrap();
        assert_eq!([found("vectorcraft"), found(&alike)], [vec![copy], vec![]], "{alike}");
    }

    /// Earlier versions named the copies after a short name alone, also where the stem has letters now. Those copies
    /// are found too, but not by a name that is the stem of another file, and the ones with the stem of every long
    /// name are no file's.
    #[test]
    fn copies_that_earlier_versions_named_after_a_short_name_are_found() {
        let dir = vectorcraft_testkit::TempDir::new("copies-of-earlier-versions");
        let leave = |n: u32, stem: &str| {
            let copy = dir.join(format!(".{stem}.{}-{n}w{}.old", std::process::id(), host_hash()));
            std::fs::write(&copy, b"old").unwrap();
            copy
        };
        // Sorted by name, since the copies come in the order of their times.
        let found = |name: &str| {
            let mut copies = copies_left_by_a_save(&dir.join(name), |file| file.starts_with(&*dir));
            copies.sort();
            copies
        };
        let draft = "draft;abcdefghijklmnop";
        let now = temp_stem(&dir.join(draft)).unwrap();
        assert_ne!(now, draft);
        let copies = [leave(1, draft), leave(2, &now)];
        assert_eq!(found(draft), copies);
        for other in ["draft", now.as_str()] {
            assert_eq!(found(other), Vec::<PathBuf>::new(), "{other}");
        }

        let capitals = vec![leave(3, "VectorCraft")];
        leave(4, "vectorcraft");
        std::fs::write(dir.join("probe"), b"").unwrap();
        let ignores_case = dir.join("PROBE").exists();
        assert_eq!(found("VectorCraft"), capitals);
        assert_eq!(found("vectorcraft"), if ignores_case { capitals } else { vec![] });

        // A name that is too long for these files only with its syllables taken apart.
        let syllables = "\u{d55c}".repeat(25);
        assert_ne!(temp_stem(&dir.join(&syllables)).unwrap(), syllables);
        let copy = leave(5, &syllables);
        assert_eq!(found(&syllables), [copy]);
    }

    /// A Σ at the end of a word becomes ς in a text in lower case, and the file systems that ignore case take it for
    /// σ. The copies of a long name that ends in one are found by the other where the file system does.
    #[test]
    fn copies_of_a_long_name_that_ends_in_a_sigma_are_found_in_another_case() {
        let dir = vectorcraft_testkit::TempDir::new("copies-of-a-sigma");
        let [capital, small] = ["\u{3a3}", "\u{3c3}"].map(|sigma| dir.join(format!("{}{sigma}", "-long".repeat(40))));
        let stems = [&capital, &small].map(|path| temp_stem(path).unwrap());
        assert_eq!(stems[0].to_ascii_lowercase(), stems[1].to_ascii_lowercase());
        assert_ne!(stems[0], stems[1], "a file system that minds case tells them apart");
        let copy = crate::atomic::temp_path(&capital).unwrap().with_extension("old");
        std::fs::write(&copy, b"old").unwrap();
        std::fs::write(dir.join("\u{3a3}"), b"").unwrap();
        let one_letter = dir.join("\u{3c3}").exists();
        let found = copies_left_by_a_save(&small, |file| file.starts_with(&*dir));
        assert_eq!(found, if one_letter { vec![copy] } else { vec![] });
    }

    /// Two names can differ only in how their characters are stored, and some file systems take them for one file. Each
    /// finds the copies of both there, and only its own copy elsewhere. A file that has the name of a stem finds none.
    #[test]
    fn copies_of_a_long_name_are_found_however_its_accents_are_stored() {
        use unicode_normalization::UnicodeNormalization as _;

        let long = "-long".repeat(40);
        let pairs = [
            // After the part of the name that its stem has, and in that part.
            [format!("{long}\u{e9}"), format!("{long}e\u{301}")],
            [format!("\u{e9}{long}"), format!("e\u{301}{long}")],
            // One letter as three characters, and as two different ones. All of them have the same capitals.
            [format!("{long}\u{390}"), format!("{long}\u{3b9}\u{308}\u{301}")],
            [format!("{long}\u{390}"), format!("{long}\u{1fd3}")],
            // A K and the Kelvin sign, in a name that is ASCII apart from the sign.
            [format!("{long}K"), format!("{long}\u{212a}")],
            // Syllables that are too long only when they are taken apart.
            ["\u{d55c}".repeat(25), "\u{1112}\u{1161}\u{11ab}".repeat(25)],
        ];
        for names in pairs {
            let dir = vectorcraft_testkit::TempDir::new("copies-of-accents");
            std::fs::write(dir.join("\u{e9}"), b"").unwrap();
            let one_file = dir.join("e\u{301}").exists();
            // Sorted by name, since the copies come in the order of their times.
            let found = |name: &String| {
                let mut copies = copies_left_by_a_save(&dir.join(name), |file| file.starts_with(&*dir));
                copies.sort();
                copies
            };
            let stems = names.each_ref().map(|name| temp_stem(&dir.join(name)).unwrap());
            assert_ne!(stems[0], stems[1], "a file system that minds how characters are stored tells them apart");
            let composed = stems.each_ref().map(|stem| stem.nfc().collect::<String>());
            assert_eq!(composed[0], composed[1], "another one takes them for one name");
            let own = names.each_ref().map(|name| {
                let copy = crate::atomic::temp_path(&dir.join(name)).unwrap().with_extension("old");
                std::fs::write(&copy, b"old").unwrap();
                vec![copy]
            });
            let mut all = own.concat();
            all.sort();
            let expected = if one_file { [all.clone(), all] } else { own };
            assert_eq!(names.each_ref().map(found), expected, "{names:?}");
            assert_eq!(found(&stems[0]), Vec::<PathBuf>::new(), "{names:?}");
        }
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
