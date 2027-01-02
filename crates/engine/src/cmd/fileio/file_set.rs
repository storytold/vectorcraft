//! The files that one command writes one after the other, and the folders that it makes for them. When the
//! command stops at one of them, its new files and folders are removed again, or its error names the files that
//! it replaced.

#[cfg(not(target_arch = "wasm32"))]
use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;

use vectorcraft_doc::cancel::{self, CancelToken};

use super::OwnFile;
use super::access::source_stamp;
use crate::{EngineError, Result, SourceStamp};

/// What a command has put on the disk so far.
#[derive(Default)]
struct Written {
    /// The folders that it made, each one after the folder that holds it.
    folders: Vec<PathBuf>,
    /// The files that it wrote where there was none, each in the version that it wrote and with its [`identity`].
    files: Vec<(OwnFile, Option<[u64; 2]>)>,
    /// The paths where it replaced a file.
    replaced: Vec<String>,
}

/// The files and folders of one command, noted while it makes and writes them.
#[derive(Default)]
pub(crate) struct FileSet(RefCell<Written>);

impl FileSet {
    /// Makes the folder at `path`, and the folders around it that are missing.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn make_folder(&self, path: &str) -> Result<()> {
        super::may_write(path)?;
        let make = |folder: &Path| match std::fs::create_dir(folder) {
            Ok(()) => {
                self.0.borrow_mut().folders.push(folder.to_path_buf());
                Ok(())
            }
            Err(_) if folder.is_dir() => Ok(()),
            Err(e) => Err(e),
        };
        let failed = |e: std::io::Error| EngineError::Other(format!("{path}: {e}"));
        // The folders whose own folder is missing, the innermost first.
        let mut waiting = vec![];
        for folder in Path::new(path).ancestors().filter(|folder| !folder.as_os_str().is_empty()) {
            match make(folder) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => waiting.push(folder),
                made => {
                    made.map_err(failed)?;
                    break;
                }
            }
        }
        waiting.into_iter().rev().try_for_each(make).map_err(failed)
    }

    /// The web has no folders.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn make_folder(&self, path: &str) -> Result<()> {
        super::create_dir(path)
    }

    /// Makes the folders of the files at `paths`, before the command writes the first of them. It refuses a path
    /// where something else than a file is. It also refuses a new file that its folder does not take, when the
    /// command is about to replace another one of the files.
    pub(crate) fn prepare(&self, paths: &[String]) -> Result<()> {
        paths.iter().try_for_each(|path| check_target(path))?;
        let new: Vec<&String> = paths.iter().filter(|path| !Path::new(path).is_file()).collect();
        let replaces = new.len() < paths.len();
        let mut folders = HashSet::new();
        for path in new {
            let folder = Path::new(path).parent().and_then(Path::to_str).filter(|folder| !folder.is_empty());
            let Some(folder) = folder.filter(|folder| folders.insert(*folder)) else { continue };
            self.make_folder(folder)?;
            if replaces {
                takes_new_file(path)?;
            }
        }
        Ok(())
    }

    /// Runs `write`, which writes `bytes` to `path` with the writers of this module and says whether it did. Notes what
    /// it left there, also when it failed.
    pub(crate) fn write(&self, path: &str, bytes: &[u8], write: impl FnOnce() -> Result<bool>) -> Result<bool> {
        let new = stamp(path).is_none();
        let (written, put, cut_short) = noting_writes(write);
        if !new && (put || cut_short) {
            // A file that the failed write had begun to overwrite does not hold what it held either.
            self.0.borrow_mut().replaced.push(path.to_string());
        } else if new && put {
            self.note_new(path, bytes);
        }
        written
    }

    /// Notes the file that `bytes` were written to at `path`, or where the link at `path` leads.
    fn note_new(&self, path: &str, bytes: &[u8]) {
        let file = if Path::new(path).is_symlink() {
            crate::file_access::resolve(path).ok().and_then(|file| file.into_os_string().into_string().ok())
        } else {
            Some(path.to_string())
        };
        let digest = <sha2::Sha256 as sha2::Digest>::digest(bytes).into();
        let noted = file.and_then(|file| Some((OwnFile::just_written(&file, digest)?, identity(&file))));
        self.0.borrow_mut().files.extend(noted);
    }

    /// Whether the command replaced a file.
    fn has_replaced(&self) -> bool {
        !self.0.borrow().replaced.is_empty()
    }

    /// Keeps the files written so far when the command gives up.
    pub(crate) fn keep_files(&self) {
        let mut written = self.0.borrow_mut();
        written.files.clear();
        written.replaced.clear();
    }

    /// Removes the new files again, then each new folder that is empty. A file that is another one than the command
    /// wrote stays.
    pub(crate) fn undo(&self) {
        let written = self.0.take();
        for (file, id) in written.files.iter().rev() {
            let path = file.path();
            if crate::file_access::check_write_unrecorded(path).is_ok() && identity(path) == *id && !file.changed() {
                #[cfg(not(target_arch = "wasm32"))]
                crate::file_access::forget_name(Path::new(path));
                let _ = std::fs::remove_file(path);
            }
        }
        for folder in written.folders.iter().rev() {
            if folder.to_str().is_some_and(|folder| crate::file_access::check_write_unrecorded(folder).is_ok()) {
                // A folder that holds something stays.
                let _ = std::fs::remove_dir(folder);
            }
        }
    }

    /// The error of a command that stopped with `error`. Its new files and folders are removed again when it has
    /// replaced no file. Otherwise its files stay, and the error names each file that was replaced.
    pub(crate) fn give_up(&self, error: EngineError) -> EngineError {
        let replaced = self.0.borrow().replaced.join(", ");
        if replaced.is_empty() {
            self.undo();
            return error;
        }
        // A file that was replaced can name a new one: a page its images, a drawing its pictures.
        self.keep_files();
        self.undo();
        let named = |e: &str| format!("{e}. These files were already replaced: {replaced}");
        match error {
            EngineError::BadParams { cmd, msg } => EngineError::BadParams { cmd, msg: named(&msg) },
            EngineError::ReadOnlyLocation(msg) => EngineError::ReadOnlyLocation(named(&msg)),
            EngineError::Cancelled => EngineError::Cancelled,
            e => EngineError::Other(named(&e.to_string())),
        }
    }
}

/// Runs `write` and tells whether a writer of this module put a file in place, also when it failed after that, and
/// whether one failed after it had begun to overwrite a file.
#[cfg(not(target_arch = "wasm32"))]
fn noting_writes<T>(write: impl FnOnce() -> T) -> (T, bool, bool) {
    let put = Rc::new(Cell::new(false));
    let noted = put.clone();
    let record = Rc::new(move |_: &Path| noted.set(true));
    let (written, cut_short) = super::access::noting_cut_short(|| crate::file_access::with_write_record(record, write));
    (written, put.get(), cut_short)
}

/// The web writes no files.
#[cfg(target_arch = "wasm32")]
fn noting_writes<T>(write: impl FnOnce() -> T) -> (T, bool, bool) {
    (write(), false, false)
}

/// The stamp of the file at `path`, also where automation may not read. `None` when no file is there.
fn stamp(path: &str) -> Option<SourceStamp> {
    crate::file_access::unconfined(|| source_stamp(path))
}

/// The device and the inode of the file at `path`, which another file with the same contents does not have. `None`
/// where they aren't known.
fn identity(path: &str) -> Option<[u64; 2]> {
    let [device, inode, ..] = stamp(path)?.id?;
    Some([device, inode])
}

/// An error when the command may not write `path`, or when something else than a file is there.
fn check_target(path: &str) -> Result<()> {
    crate::file_access::check_write_unguarded(path).map_err(EngineError::Other)?;
    if Path::new(path).metadata().is_ok_and(|there| !there.is_file()) {
        return Err(EngineError::Other(format!("{path}: not a file")));
    }
    Ok(())
}

/// The error of a write to `path`, where no file is, when the folder takes no new file. The folder stays as it is.
#[cfg(not(target_arch = "wasm32"))]
fn takes_new_file(path: &str) -> Result<()> {
    let probe = FileSet::default();
    // An empty file, put there as the writers put the real one. A name noted as free stays noted.
    let made = probe.write(path, &[], || match super::NewNames::apart(|| super::write_new_file_with(path, |_| Ok(()))) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(super::access::write_error(path, e)),
    });
    probe.undo();
    made.map(drop)
}

/// The web has no folders.
#[cfg(target_arch = "wasm32")]
fn takes_new_file(_: &str) -> Result<()> {
    Ok(())
}

/// The error of a new file in the folder of the file at `path`, when that folder takes none. The folder stays as it is.
pub(super) fn takes_file_beside(path: &str) -> Result<()> {
    let beside = |n: u32| Path::new(path).with_file_name(format!("new-{n}.png")).to_str().map(str::to_string);
    // A folder or a link that leads nowhere takes a name too. The write refuses a name that the command may not write.
    let is_free = |name: &String| crate::file_access::check_write_unguarded(name).is_err() || Path::new(name).symlink_metadata().is_err();
    let free = (0..).filter_map(beside).find(is_free);
    free.map_or(Ok(()), |name| takes_new_file(&name))
}

/// The files that a command has ready, each with its path, its bytes and what else the command needs to write it. They
/// are in the order in which they are written: first the new files, then those that replace a file.
pub(crate) struct ReadyFiles<'a, T>(Vec<(&'a str, &'a [u8], T)>);

impl<'a, T: Copy> ReadyFiles<'a, T> {
    /// The files in `files`. New files keep their order, and so do the files that replace one.
    pub(crate) fn new(files: impl IntoIterator<Item = (&'a str, &'a [u8], T)>) -> Self {
        let mut files: Vec<_> = files.into_iter().collect();
        files.sort_by_cached_key(|(path, ..)| Path::new(path).is_file());
        Self(files)
    }

    /// The paths, in the order in which the files are written.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &'a str> {
        self.0.iter().map(|(path, ..)| *path)
    }

    /// Makes `folders`, then writes each file with `write`, which says whether it wrote the file. Gives the path of the
    /// file that `write` did not write, which ends the files. The files before it are removed again when none of them
    /// replaced one. Those before a file that failed end as [`FileSet::give_up`] says. Once a file is replaced, a
    /// cancel does not stop the others.
    pub(crate) fn write(&self, folders: &[&str], mut write: impl FnMut(&str, &[u8], T) -> Result<bool>) -> Result<Option<&'a str>> {
        if folders.is_empty()
            && let &[(path, bytes, with)] = self.0.as_slice()
        {
            return Ok((!write(path, bytes, with)?).then_some(path));
        }
        let set = FileSet::default();
        self.write_to(&set, folders, &mut write).map_err(|e| set.give_up(e))
    }

    /// [`Self::write`] with the files and folders noted in `set`.
    fn write_to(&self, set: &FileSet, folders: &[&str], write: &mut impl FnMut(&str, &[u8], T) -> Result<bool>) -> Result<Option<&'a str>> {
        self.paths().try_for_each(check_target)?;
        cancel::check()?;
        folders.iter().try_for_each(|folder| set.make_folder(folder))?;
        let uncanceled = CancelToken::new();
        for &(path, bytes, with) in &self.0 {
            let replaced = set.has_replaced();
            let mut write = || set.write(path, bytes, || write(path, bytes, with));
            let written = if replaced { cancel::scope(&uncanceled, None, write) } else { write() }?;
            if !written {
                if !replaced {
                    set.undo();
                }
                return Ok(Some(path));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use vectorcraft_testkit::TempDir;

    use super::super::access::write_file;
    use super::*;

    fn put(path: &str) -> Result<bool> {
        write_file(path, b"after").map(|()| true)
    }

    /// The names in `dir`, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    /// The paths of `names` in `dir`, where the files of `there` are made.
    fn paths<const N: usize>(dir: &Path, names: [&str; N], there: &[&str]) -> [String; N] {
        for name in there {
            std::fs::write(dir.join(name), "before").unwrap();
        }
        names.map(|name| dir.join(name).to_string_lossy().into_owned())
    }

    /// The name of the file can be nearly as long as the system allows.
    #[test]
    fn a_folder_that_takes_a_file_beside_a_long_name_stays_as_it_is() {
        let dir = TempDir::new("file-set-beside");
        let long = format!("{}.dxf", "a".repeat(246));
        let [path, _] = paths(&dir, [&long, "new-0.png"], &[&long, "new-0.png"]);
        takes_file_beside(&path).unwrap();
        assert_eq!(names(&dir), [long.as_str(), "new-0.png"]);
        assert_eq!(std::fs::read(dir.join("new-0.png")).unwrap(), b"before");
    }

    /// Another program changes one of the new files, puts a file of its own into the new folder, and writes the same file
    /// as the command when the command can't.
    #[test]
    fn giving_up_removes_only_what_the_command_wrote() {
        let dir = TempDir::new("file-set-undo");
        let folder = dir.join("new");
        let set = FileSet::default();
        set.make_folder(&folder.join("inner").to_string_lossy()).unwrap();
        for path in paths(&folder, ["ours", "changed", "inner/ours"], &[]) {
            assert!(set.write(&path, b"after", || put(&path)).unwrap(), "{path}");
        }
        for name in ["changed", "theirs"] {
            std::fs::write(folder.join(name), "another program's").unwrap();
        }
        let [same] = paths(&folder, ["same"], &[]);
        let failed = set.write(&same, b"after", || {
            std::fs::write(&same, "after").unwrap();
            Err(EngineError::Cancelled)
        });
        let error = set.give_up(failed.unwrap_err());
        assert!(matches!(error, EngineError::Cancelled), "{error}");
        assert_eq!(names(&folder), ["changed", "same", "theirs"]);
    }

    /// Another program puts a file with the same contents in the place of the command's file.
    #[cfg(unix)]
    #[test]
    fn giving_up_keeps_an_equal_file_of_another_program() {
        let dir = TempDir::new("file-set-equal");
        let [ours, equal, theirs] = paths(&dir, ["ours", "equal", "theirs"], &[]);
        let set = FileSet::default();
        for path in [&ours, &equal] {
            assert!(set.write(path, b"after", || put(path)).unwrap(), "{path}");
        }
        std::fs::write(&theirs, "after").unwrap();
        std::fs::rename(&theirs, &equal).unwrap();
        set.undo();
        assert_eq!(names(&dir), ["equal"]);
    }

    /// Another program writes a newer version while the command gets its own ready, and the writer leaves it.
    #[test]
    fn a_file_that_the_writer_left_is_not_named_as_replaced() {
        let dir = TempDir::new("file-set-refused");
        let [new, changed] = paths(&dir, ["new", "changed"], &["changed"]);
        let set = FileSet::default();
        assert!(set.write(&new, b"after", || put(&new)).unwrap());
        let refused = set.write(&changed, b"after", || {
            std::fs::write(&changed, "another program's").unwrap();
            Err(EngineError::ChangedOnDisk)
        });
        let error = set.give_up(refused.unwrap_err());
        assert!(matches!(error, EngineError::ChangedOnDisk), "{error}");
        assert_eq!(names(&dir), ["changed"]);
    }

    /// The new file is written first, and a cancel then leaves every file as it was. One that comes when a file is
    /// replaced does not stop the next file.
    #[test]
    fn a_cancel_stops_the_files_until_one_is_replaced() {
        let dir = TempDir::new("file-set-cancel");
        let [first, new, last] = paths(&dir, ["first", "new", "last"], &["first", "last"]);
        let files = ReadyFiles::new([&first, &new, &last].map(|path| (path.as_str(), b"after".as_slice(), ())));
        assert_eq!(files.paths().collect::<Vec<_>>(), [&new, &first, &last]);
        let canceled_at = |at: &str| {
            let token = CancelToken::new();
            let write = |path: &str, _: &[u8], ()| {
                let written = put(path)?;
                if path == at {
                    token.cancel();
                }
                Ok(written)
            };
            let result = cancel::scope(&token, None, || files.write(&[], write));
            (result, names(&dir), [&first, &last].map(|path| std::fs::read_to_string(path).unwrap()))
        };

        let (result, there, held) = canceled_at(&new);
        assert!(matches!(result, Err(EngineError::Cancelled)), "{result:?}");
        assert_eq!((there, held), (vec!["first".to_string(), "last".into()], ["before"; 2].map(String::from)));
        let (result, there, held) = canceled_at(&first);
        assert!(matches!(result, Ok(None)), "{result:?}");
        assert_eq!((there.len(), held), (3, ["after"; 2].map(String::from)));
    }

    /// The command leaves a file to another program. The new files before it go, and they stay when a page that can show
    /// them was replaced.
    #[test]
    fn a_file_that_is_left_out_ends_the_files_and_is_named() {
        for (there, left) in [(vec![], vec![]), (vec!["page", "taken"], vec!["image", "page", "taken"])] {
            let dir = TempDir::new("file-set-taken");
            let [page, image, taken] = paths(&dir, ["page", "image", "taken"], &there);
            let files = ReadyFiles::new([&page, &image, &taken].map(|path| (path.as_str(), b"after".as_slice(), ())));
            let result = files.write(&[], |path, _, ()| if path == taken { Ok(false) } else { put(path) });
            assert_eq!(result.unwrap(), Some(taken.as_str()), "{there:?}");
            assert_eq!(names(&dir), left, "{there:?}");
        }
    }

    /// The link was there before the command. The file that it leads to is the one that the command wrote, with a
    /// writer that follows the link.
    #[cfg(unix)]
    #[test]
    fn undoing_a_write_through_a_dangling_link_keeps_the_link() {
        let dir = TempDir::new("file-set-link");
        let [link, file] = paths(&dir, ["link", "file"], &[]);
        std::os::unix::fs::symlink("file", &link).unwrap();
        let set = FileSet::default();
        assert!(set.write(&link, b"after", || put(&file)).unwrap());
        assert_eq!(names(&dir), ["file", "link"]);
        set.undo();
        assert_eq!(names(&dir), ["link"]);
    }
}
