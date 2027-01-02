//! Replacing a file on Windows so that the new file has the old one's access control list,
//! attributes, creation time and named streams (the zone mark of a downloaded file is one).
//!
//! `ReplaceFileW` gives all of these to the file that takes the other's place
//! (<https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew>), but it
//! replaces the file in more than one step. [`keep_permissions`] calls it on a second name (a hard
//! link) of the old file, which stays whole under its own name. The temporary file then has what
//! `ReplaceFileW` gave it, and one rename puts it in place. Where the volume or the file takes no
//! hard link, or one could not be removed again, [`put`] calls `ReplaceFileW` on the file itself, with a
//! backup name.

use std::fs::{File, FileTimes, OpenOptions};
use std::io;
use std::os::windows::fs::{FileTimesExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use winsafe::co;

use crate::atomic::{
    OverwriteError, RecoveryError, UNFINISHED_MARK, at_free_temp_path, at_marked_temp_path, create_private, held_by_other, keep_whole, name_in_use,
    rename_no_replace, sync_file, temp_path, verbatim_if_long,
};

/// How often [`replace_file`] tries a file that another program holds open. A virus scanner opens a
/// new file for a moment, and `ReplaceFileW` shares the replacement with nobody.
const TRIES: u32 = 10;
const PAUSE: Duration = Duration::from_millis(20);

/// The error of a file that denies writing: its access control list, or its read-only attribute. A
/// file that isn't there, or that another program holds open, is `Ok`.
pub(crate) fn writable(target: &Path) -> io::Result<()> {
    match OpenOptions::new().write(true).open(target) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Err(e),
        _ => Ok(()),
    }
}

/// The right to delete a file, `DELETE`
/// (<https://learn.microsoft.com/en-us/windows/win32/secauthz/standard-access-rights>).
const DELETE: u32 = 0x0001_0000;

/// The error of a file whose names can't be removed: its access control list and that of its folder both
/// deny it. A file that isn't there, or that another program holds open, is `Ok`.
fn removable(target: &Path) -> io::Result<()> {
    match OpenOptions::new().access_mode(DELETE).open(target) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Err(e),
        _ => Ok(()),
    }
}

/// This returns `PermissionDenied` if the folder does not allow creating or deleting a new file beside `target`.
/// When no temporary name is free, this returns `AlreadyExists` so the caller uses the system's temporary folder.
/// The write itself handles other errors. The test file is removed when it is closed or the process ends,
/// even if its access control list denies deleting it
/// (<https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>).
pub(crate) fn new_files_removable(target: &Path) -> io::Result<()> {
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).access_mode(GENERIC_WRITE | DELETE).custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
    let asked = at_free_temp_path(target, name_in_use, |tried| {
        // A folder at the name gives the same error as a folder that takes no new file.
        let open = match options.open(tried) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && name_in_use(tried) => return Err(io::ErrorKind::AlreadyExists.into()),
            result => result?,
        };
        // The system grants the right to the one that creates the file, so it is asked for again.
        let asked = removable(tried);
        drop(open);
        asked
    });
    match asked {
        Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::AlreadyExists) => Err(e),
        _ => Ok(()),
    }
}

/// Give the closed file `tmp` the access control list, attributes, creation time and named streams of
/// `target`, which stays as it is. Nothing to keep when `target` isn't there. An error when `target`
/// denies writing or any of them can't be kept. `tmp` then still has its content, or the error names
/// the file that has it.
pub fn keep_permissions(target: &Path, tmp: &Path) -> io::Result<()> {
    take_over(target, tmp, false).map_err(Stopped::into_error)
}

/// Why [`take_over`] stopped.
struct Stopped {
    error: io::Error,
    /// The one file that has the whole content of the temporary file, when that file does not.
    only_at: Option<PathBuf>,
}

impl From<io::Error> for Stopped {
    fn from(error: io::Error) -> Self {
        Stopped { error, only_at: None }
    }
}

impl Stopped {
    /// The error for the caller. It names the file at `only_at`, which stays.
    fn into_error(self) -> io::Error {
        let Some(only_at) = self.only_at else { return self.error };
        let why = format!("{} (the new content is kept in {})", self.error, keep_whole(&only_at).display());
        io::Error::new(self.error.kind(), RecoveryError(why))
    }
}

/// A second name of `target` beside it. For a replacement that is still `empty` it has an unfinished mark,
/// because everything that gets the name then can be removed: `target` itself stays whole. One that has
/// content is at this name only for a moment, so the name has no mark then.
fn second_name(target: &Path, empty: bool) -> io::Result<PathBuf> {
    let link = |other: &Path| std::fs::hard_link(target, other);
    if empty {
        at_marked_temp_path(target, name_in_use, create_private, |file| std::fs::remove_file(file), link).map(|(other, _)| other)
    } else {
        at_free_temp_path(target, name_in_use, link).map(|(other, ())| other)
    }
}

/// Removes the unfinished mark of `file` once no file has that name. Best effort.
fn unmark_gone(file: &Path) {
    if !name_in_use(file) {
        let _ = std::fs::remove_file(file.with_extension(UNFINISHED_MARK));
    }
}

/// Removes the second name `other` ([`second_name`]) after a replacement that failed, and its mark. The system
/// can have moved it to a name with `~RF` in it
/// (<https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew>). The mark then
/// stays, for the cleanup of a later process. Best effort.
fn remove_second_name(other: &Path) {
    if std::fs::remove_file(other).is_ok() {
        unmark_gone(other);
    }
}

/// [`keep_permissions`], with the place of the content apart from the error. `empty` says that nothing is
/// written to `tmp` yet.
fn take_over(target: &Path, tmp: &Path, empty: bool) -> Result<(), Stopped> {
    if let Err(e) = std::fs::symlink_metadata(target) {
        return if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e.into()) };
    }
    writable(target)?;
    // The documentation of `ReplaceFileW` does not list the hidden attribute.
    let attributes = winsafe::GetFileAttributes(&text(target)?).map_err(os_error)?;
    let set_attributes = |file: &Path| winsafe::SetFileAttributes(&text(file)?, attributes).map_err(os_error);
    if !has_access_lists(target) {
        // The attributes come last: a read-only file can't be opened to set its time.
        keep_creation_time(target, tmp)?;
        return Ok(set_attributes(tmp)?);
    }
    // A second name has the access control list of the file, so it would stay where the file's own name can't
    // be removed.
    removable(target)?;
    let written = std::fs::metadata(tmp).and_then(|m| m.modified());
    let other = second_name(target, empty)?;
    let moved = match replace_file(&other, tmp, None, &|| Ok(())) {
        Ok(()) => {
            let moved = move_back(&other, tmp);
            if empty {
                unmark_gone(&other);
            }
            moved
        }
        Err(error) => {
            remove_second_name(&other);
            Err(error.into())
        }
    };
    moved?;
    if let Ok(written) = written {
        // A named stream that `ReplaceFileW` copies gives the file a later time, and the app knows the
        // version it saved by its time. Best effort: another program can hold the file for a moment.
        let _ = OpenOptions::new().write(true).open(tmp).and_then(|file| file.set_modified(written));
    }
    Ok(set_attributes(tmp)?)
}

/// Gives `tmp` the creation time of `target`, for a volume where `ReplaceFileW` is not called.
fn keep_creation_time(target: &Path, tmp: &Path) -> io::Result<()> {
    let created = std::fs::symlink_metadata(target)?.created()?;
    OpenOptions::new().write(true).open(tmp)?.set_times(FileTimes::new().set_created(created))
}

/// Gives `other`, which has the whole new content, the free name `tmp`. When it can't be renamed, the
/// result is an error, with the content copied to `tmp` or, when that fails too, left at `other` only.
fn move_back(other: &Path, tmp: &Path) -> Result<(), Stopped> {
    let Err(error) = std::fs::rename(other, tmp) else { return Ok(()) };
    let copied = std::fs::copy(other, tmp).and_then(|_| OpenOptions::new().write(true).open(tmp)).and_then(|file| sync_file(&file));
    // Best effort: one whole copy is enough, and a partial one is of no use.
    let (extra, only_at) = if copied.is_ok() { (other, None) } else { (tmp, Some(other.to_path_buf())) };
    let _ = std::fs::remove_file(extra);
    Err(Stopped { error, only_at })
}

/// A new file `tmp` that is about to replace `target`, with what [`keep_permissions`] keeps except the
/// named streams, which [`put`] gives it, so that a private document is not readable beside `target` while
/// it is written. A file that can't have them is a plain new file, with the permissions its folder gives it
/// until [`put`].
pub(crate) fn create_like(tmp: &Path, target: &Path) -> io::Result<File> {
    drop(create_private(tmp)?);
    match take_over(target, tmp, true) {
        Ok(()) => {
            // `ReplaceFileW` copies a named stream only where the replacement has none of that name, so the
            // save would keep these as they are now, and not as the document has them when it is replaced.
            if let Ok(file) = remove_streams(tmp).and_then(|()| OpenOptions::new().write(true).open(tmp)) {
                return Ok(file);
            }
        }
        // Nothing is written yet, so the file left there is empty.
        Err(Stopped { only_at: Some(empty), .. }) => {
            let _ = std::fs::remove_file(&empty);
            unmark_gone(&empty);
        }
        Err(_) => {}
    }
    // Best effort: `create_private` reports a file that is still there.
    let _ = std::fs::remove_file(tmp);
    create_private(tmp)
}

/// Removes the content and every named stream of `tmp`: `CREATE_ALWAYS` does both to a file that is there,
/// which keeps its access control list and creation time.
fn remove_streams(tmp: &Path) -> io::Result<()> {
    let tmp = text(tmp)?;
    let has = winsafe::GetFileAttributes(&tmp).map_err(os_error)?;
    // The call refuses a hidden or system file unless it is given the same attributes
    // (<https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>).
    let given = [co::FILE_ATTRIBUTE::HIDDEN, co::FILE_ATTRIBUTE::SYSTEM].into_iter().filter(|a| has.has(*a));
    let given = given.fold(co::FILE_ATTRIBUTE::default(), |all, a| all | a);
    let share = co::FILE_SHARE::READ | co::FILE_SHARE::WRITE | co::FILE_SHARE::DELETE;
    let (access, always) = (co::GENERIC::WRITE, co::DISPOSITION::CREATE_ALWAYS);
    winsafe::HFILE::CreateFile(&tmp, access, Some(share), None, always, given, None, None, None).map(drop).map_err(os_error)
}

/// Put the closed file `tmp` in place of `target`, with what [`keep_permissions`] keeps as `target` has
/// it now: its access control list may have changed while `tmp` was written. A `target` that denies
/// writing is not replaced. An error leaves `target` as it was and the new content in `tmp`, unless it
/// names the files that have them ([`crate::names_kept_content`]). No file is at `target` only after an
/// error of [`crate::overwrite_cut_short`].
pub fn put(tmp: &Path, target: &Path) -> io::Result<()> {
    put_checked(tmp, target, &|| Ok(()))
}

/// [`put`], with `check` asked right before each step that can replace `target`: another program can
/// write the file while `tmp` gets what [`keep_permissions`] keeps, which takes several steps and waits
/// for a file that is held open. A refusal is the error, and leaves `target` as it is and the new
/// content in `tmp`.
pub(crate) fn put_checked(tmp: &Path, target: &Path, check: &dyn Fn() -> io::Result<()>) -> io::Result<()> {
    if let Err(denied) = writable(target) {
        // `target` can deny writing since `tmp` was written. The refusal of `check` has the reason.
        return check().and(Err(denied));
    }
    match take_over(target, tmp, false) {
        Ok(()) => check().and_then(|()| std::fs::rename(tmp, target)),
        Err(stopped) if stopped.only_at.is_some() => Err(stopped.into_error()),
        Err(_) => put_with_backup(tmp, target, check),
    }
}

/// [`put_checked`] by `ReplaceFileW` on `target` itself. The old file has the backup's name in between, so a
/// process that ends right then leaves both files whole, under names that differ in their extension
/// only.
fn put_with_backup(tmp: &Path, target: &Path, check: &dyn Fn() -> io::Result<()>) -> io::Result<()> {
    let attributes = winsafe::GetFileAttributes(&text(target)?).map_err(os_error)?;
    let mut backup = tmp.with_extension("old");
    // `ReplaceFileW` replaces a file at the backup's name: an earlier process with the same id may have
    // left one.
    while std::fs::symlink_metadata(&backup).is_ok() {
        backup = temp_path(target)?.with_extension("old");
    }
    let Err(e) = replace_file(target, tmp, Some(&backup), check) else {
        // Best effort: the file is saved.
        let _ = winsafe::SetFileAttributes(&text(target)?, attributes);
        let _ = std::fs::remove_file(&backup);
        return Ok(());
    };
    Err(restore(e, tmp, target, &backup))
}

/// The error for a replacement of `target` that failed with `error`. When the old file has the backup's
/// name (`ERROR_UNABLE_TO_MOVE_REPLACEMENT_2`), it gets its own name back, unless another program put a file
/// there meanwhile, which stays. When it does not get its name back, the old file is not at `target`: the
/// error names both files and is one of [`crate::overwrite_cut_short`].
fn restore(error: io::Error, tmp: &Path, target: &Path, backup: &Path) -> io::Error {
    // Nothing had the backup's name before the replacement ([`put_with_backup`]).
    let moved = std::fs::symlink_metadata(backup).is_ok();
    if !moved || rename_no_replace(backup, target).is_ok() {
        return error;
    }
    let why = format!("{error} (the new content is kept in {}, the file as it was in {})", keep_whole(tmp).display(), backup.display());
    io::Error::new(error.kind(), OverwriteError(why))
}

/// `ReplaceFileW`: `replacement` takes the place of `replaced`, which gets the name `backup` when one
/// is given. No error is ignored, so what can't be kept fails the call. `check` is asked before each try,
/// and its refusal ends them.
fn replace_file(replaced: &Path, replacement: &Path, backup: Option<&Path>, check: &dyn Fn() -> io::Result<()>) -> io::Result<()> {
    let (replaced, replacement) = (text(replaced)?, text(replacement)?);
    let backup = backup.map(text).transpose()?;
    let mut tries = 1;
    loop {
        check()?;
        let Err(e) = winsafe::ReplaceFile(&replaced, &replacement, backup.as_deref(), co::REPLACEFILE::default()) else { return Ok(()) };
        let e = os_error(e);
        if tries == TRIES || !held_by_other(&e) {
            return Err(e);
        }
        tries += 1;
        std::thread::sleep(PAUSE);
    }
}

/// Whether the volume of `target` keeps access control lists. FAT and exFAT keep none, and no hard
/// links either. `true` when the system does not say.
fn has_access_lists(target: &Path) -> bool {
    let Ok(target) = text(target) else { return true };
    let Ok(root) = winsafe::GetVolumePathName(&target) else { return true };
    let mut flags = co::FILE_VOL::default();
    let asked = winsafe::GetVolumeInformation(Some(&root), None, None, None, Some(&mut flags), None);
    asked.is_err() || flags.has(co::FILE_VOL::PERSISTENT_ACLS)
}

/// `path` for a system call that reads names up to `MAX_PATH`: a longer one in its verbatim form. An
/// error for a name that is not valid Unicode, which these calls can't be given, and for one with a NUL
/// in it, which they would take to end there.
fn text(path: &Path) -> io::Result<String> {
    let long = verbatim_if_long(path);
    let name = long.as_deref().unwrap_or(path).to_str().filter(|name| !name.contains('\0'));
    name.map(str::to_owned).ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

fn os_error(e: co::ERROR) -> io::Error {
    io::Error::from_raw_os_error(e.raw().cast_signed())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::os::windows::fs::MetadataExt as _;
    use std::process::Command;

    use super::*;
    use crate::atomic::{leave_files, leave_next_files};
    use crate::{write_atomic, write_atomic_checked, write_atomic_with};

    const HIDDEN: u32 = 0x2;
    const ZONE: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\n";

    /// The path of the stream `name` of `file`.
    fn stream(file: &Path, name: &str) -> PathBuf {
        let mut path = file.as_os_str().to_owned();
        path.push(":");
        path.push(name);
        path.into()
    }

    fn zone_mark(file: &Path) -> PathBuf {
        stream(file, "Zone.Identifier")
    }

    /// Changes the access control list of `file` with the system's `icacls`.
    fn icacls(file: &Path, args: &[&str]) {
        let done = Command::new("icacls").arg(file).args(args).output().unwrap();
        assert!(done.status.success(), "icacls {args:?}: {}", String::from_utf8_lossy(&done.stdout));
    }

    /// The access control list of `file` as `icacls` prints it, without the file's name.
    fn access(file: &Path) -> String {
        let done = Command::new("icacls").arg(file).output().unwrap();
        let shown = String::from_utf8_lossy(&done.stdout).replace(&*file.to_string_lossy(), "");
        shown.lines().take_while(|line| !line.trim().is_empty()).map(str::trim).collect::<Vec<_>>().join("\n")
    }

    /// Whether the access control list of `file` is protected, so that it takes nothing from the folder
    /// it is in. This is what [`make_private`] changes. `icacls` prints the same list for a file that
    /// inherits and one that is protected when both have the same entries, so PowerShell is asked.
    fn protected(file: &Path) -> bool {
        let quoted = file.to_string_lossy().replace('\'', "''");
        let command = format!("(Get-Acl -LiteralPath '{quoted}').AreAccessRulesProtected");
        let done = Command::new("powershell").args(["-NoProfile", "-Command", command.as_str()]).output().unwrap();
        assert!(done.status.success(), "Get-Acl: {}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8_lossy(&done.stdout).trim().eq_ignore_ascii_case("true")
    }

    /// Makes `file` one that only the user of this process may open.
    fn make_private(file: &Path) {
        icacls(file, &["/inheritance:r", "/grant:r", &format!("{}:(F)", me())]);
    }

    fn me() -> String {
        std::env::var("USERNAME").unwrap()
    }

    fn names(folder: &Path) -> Vec<String> {
        std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
    }

    /// A saved file keeps the access control list, the hidden attribute, the creation time and the
    /// zone mark of the file it replaces, whether or not writes are checked.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_save_keeps_what_the_replaced_file_had() {
        let dir = vectorcraft_testkit::TempDir::new("windows-keeps-access");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        std::fs::write(zone_mark(&path), ZONE).unwrap();
        let inherits = !protected(&path);
        make_private(&path);
        winsafe::SetFileAttributes(path.to_str().unwrap(), co::FILE_ATTRIBUTE::HIDDEN).unwrap();
        let (own, before) = (access(&path), std::fs::metadata(&path).unwrap());
        assert!(inherits && protected(&path), "the file has a list of its own");
        for checked in [false, true] {
            let content = if checked { "checked" } else { "plain" };
            if checked {
                write_atomic_checked(&path, |f| f.write_all(content.as_bytes()), |_| Ok(())).unwrap();
            } else {
                write_atomic(&path, content.as_bytes()).unwrap();
            }
            assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
            let after = std::fs::metadata(&path).unwrap();
            assert_eq!(access(&path), own, "{content}");
            assert!(protected(&path), "{content}");
            assert_eq!(after.file_attributes() & HIDDEN, HIDDEN, "{content}");
            assert_eq!(after.creation_time(), before.creation_time(), "{content}");
            assert_eq!(std::fs::read(zone_mark(&path)).unwrap(), ZONE, "{content}");
            assert_eq!(names(&dir), ["doc.vectorcraft"], "{content}");
        }
    }

    /// The access control list a document gets while it is saved is the one that the saved file has.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_list_changed_during_the_save_is_kept() {
        let dir = vectorcraft_testkit::TempDir::new("windows-list-changed");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        let mut own = String::new();
        write_atomic_with(&path, |f| {
            make_private(&path);
            own = access(&path);
            f.write_all(b"new")
        })
        .unwrap();
        assert_eq!((std::fs::read(&path).unwrap(), access(&path)), (b"new".to_vec(), own));
        assert!(protected(&path), "the saved file takes nothing from the folder either");
    }

    /// The saved document stays unmarked when its zone mark is removed during the save.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_zone_mark_removed_during_the_save_stays_removed() {
        let dir = vectorcraft_testkit::TempDir::new("windows-zone-removed");
        let path = dir.join("doc.vectorcraft");
        let mark = zone_mark(&path);
        std::fs::write(&path, b"old").unwrap();
        std::fs::write(&mark, ZONE).unwrap();
        write_atomic_with(&path, |f| {
            std::fs::remove_file(&mark)?;
            f.write_all(b"new")
        })
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read(&mark).unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    /// The saved document has the named streams that the document has when it is replaced: one changed
    /// during the save has its new content, one removed is not there, and an unchanged one stays. A hidden
    /// document is no exception, and its temporary file has its private list all the same.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn named_streams_changed_during_the_save_are_kept_as_changed() {
        let dir = vectorcraft_testkit::TempDir::new("windows-streams-changed");
        let path = dir.join("doc.vectorcraft");
        let [changed, removed, same] = ["changed", "removed", "same"].map(|name| stream(&path, name));
        for attributes in [co::FILE_ATTRIBUTE::NORMAL, co::FILE_ATTRIBUTE::HIDDEN] {
            std::fs::write(&path, b"old").unwrap();
            for file in [&changed, &removed, &same] {
                std::fs::write(file, b"before").unwrap();
            }
            make_private(&path);
            winsafe::SetFileAttributes(path.to_str().unwrap(), attributes).unwrap();
            let (own, mut staged) = (access(&path), None);
            write_atomic_with(&path, |f| {
                let name = names(&dir).into_iter().find(|name| name.ends_with(".tmp")).unwrap();
                staged = Some(access(&dir.join(name)));
                OpenOptions::new().write(true).truncate(true).open(&changed)?.write_all(b"after")?;
                std::fs::remove_file(&removed)?;
                f.write_all(b"new")
            })
            .unwrap();
            assert_eq!(staged, Some(own), "{attributes}");
            let now = [&path, &changed, &same].map(|file| std::fs::read(file).unwrap());
            assert_eq!(now, [b"new".to_vec(), b"after".to_vec(), b"before".to_vec()], "{attributes}");
            assert_eq!(std::fs::read(&removed).unwrap_err().kind(), io::ErrorKind::NotFound, "{attributes}");
            std::fs::remove_file(&path).unwrap();
        }
    }

    /// The temporary file has the private list of the document while the document is written.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_private_document_is_private_while_it_is_written() {
        let dir = vectorcraft_testkit::TempDir::new("windows-private-staging");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        make_private(&path);
        let own = access(&path);
        let mut staged = None;
        write_atomic_with(&path, |f| {
            let name = names(&dir).into_iter().find(|name| name.ends_with(".tmp")).unwrap();
            staged = Some(access(&dir.join(name)));
            f.write_all(b"new")
        })
        .unwrap();
        assert_eq!(staged, Some(own));
    }

    /// A folder at a temporary name is skipped and stays in place.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_folder_at_a_temporary_name_is_skipped() {
        let dir = vectorcraft_testkit::TempDir::new("windows-temp-folder");
        let path = dir.join("doc.vectorcraft");
        let left = leave_files(&path, "tmp");
        let folder = &left[0];
        std::fs::remove_file(folder).unwrap();
        std::fs::create_dir(folder).unwrap();
        assert_eq!(new_files_removable(&path).map_err(|e| e.kind()), Ok(()));
        assert!(folder.is_dir(), "the folder stays");
    }

    /// The check reports when every temporary name it tried was taken.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn no_temporary_name_is_free() {
        let dir = vectorcraft_testkit::TempDir::new("windows-no-temp-name");
        let path = dir.join("doc.vectorcraft");
        leave_next_files(&path, "old", 100);
        assert_eq!(new_files_removable(&path).map_err(|e| e.kind()), Err(io::ErrorKind::AlreadyExists));
    }

    /// The temporary file has that list, and the document is replaced with it, also when an ended process left
    /// files at the next temporary names. Those files stay.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_private_document_is_private_past_files_left_at_the_temporary_names() {
        let dir = vectorcraft_testkit::TempDir::new("windows-names-left");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        make_private(&path);
        let (own, left) = (access(&path), leave_files(&path, "tmp"));
        let mut staged = vec![];
        write_atomic_with(&path, |f| {
            let files = names(&dir).into_iter().filter(|name| name.ends_with(".tmp")).map(|name| dir.join(name));
            staged.extend(files.filter(|file| !left.contains(file)).map(|file| access(&file)));
            f.write_all(b"new")
        })
        .unwrap();
        assert_eq!(staged, std::slice::from_ref(&own), "one temporary file, beside the document");
        assert_eq!((std::fs::read(&path).unwrap(), access(&path)), (b"new".to_vec(), own));
        assert_eq!(names(&dir).len(), 1 + left.len(), "only the files of the ended process stay");
    }

    /// A document that can't be deleted, by its own access control list and by that of its folder, is saved
    /// without a second name of it, which could not be removed.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_save_leaves_no_second_name_of_a_document_that_denies_deleting() {
        let dir = vectorcraft_testkit::TempDir::new("windows-denies-deleting");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        icacls(&path, &["/deny", &format!("{}:(DE)", me())]);
        icacls(&dir, &["/deny", &format!("{}:(DC)", me())]);
        let saved = ["first", "second"].map(|content| write_atomic(&path, content.as_bytes()));
        let (content, left, own) = (std::fs::read_to_string(&path).unwrap(), names(&dir), access(&path));
        icacls(&dir, &["/remove:d", &me()]);
        icacls(&path, &["/remove:d", &me()]);
        saved.into_iter().for_each(Result::unwrap);
        assert_eq!((content.as_str(), left), ("second", vec!["doc.vectorcraft".to_string()]));
        assert!(own.contains("(DENY)"), "the document keeps its list: {own}");
    }

    /// A folder whose files can be read and written and not deleted keeps no file of a save, neither when a
    /// document is saved again nor when it is new.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_save_leaves_no_file_in_a_folder_that_denies_deleting() {
        let dir = vectorcraft_testkit::TempDir::new("windows-folder-denies-deleting");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        icacls(&dir, &["/deny", &format!("{}:(OI)(CI)(DE,DC)", me())]);
        let asked = new_files_removable(&path).map_err(|e| e.kind());
        let saved = ["first", "second"].map(|content| write_atomic(&path, content.as_bytes()));
        let made = crate::write_new_with(&dir.join("new.svg"), |f| f.write_all(b"made"));
        let mut left = names(&dir);
        icacls(&dir, &["/remove:d", &me()]);
        left.sort();
        assert_eq!(asked, Err(io::ErrorKind::PermissionDenied));
        saved.into_iter().chain([made]).for_each(Result::unwrap);
        assert_eq!(left, ["doc.vectorcraft", "new.svg"]);
        assert_eq!([&path, &dir.join("new.svg")].map(|file| std::fs::read(file).unwrap()), [b"second".to_vec(), b"made".to_vec()]);
        assert_eq!(new_files_removable(&path).map_err(|e| e.kind()), Ok(()), "once the folder allows it");
        assert_eq!(names(&dir).len(), 2, "the file that is tried does not stay");
    }

    /// The error of a copy that failed names the incomplete new file where the folder denies deleting it, and
    /// is the error of the copy alone where the file was removed.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn an_incomplete_new_file_that_can_not_be_deleted_is_named() {
        let dir = vectorcraft_testkit::TempDir::new("windows-incomplete-file");
        let (missing, path) = (dir.join("missing.tmp"), dir.join("new.svg"));
        let copy = || crate::atomic::copy_to_new(&missing, &path, crate::atomic::create_held(&path).unwrap()).unwrap_err().to_string();
        let removed = copy();
        assert_eq!(names(&dir), [""; 0]);
        icacls(&dir, &["/deny", &format!("{}:(OI)(CI)(DE,DC)", me())]);
        let (left, stays) = (copy(), names(&dir));
        icacls(&dir, &["/remove:d", &me()]);
        assert_eq!(stays, ["new.svg"]);
        assert_eq!(left, format!("{removed} (an incomplete file may be left at {})", path.display()));
    }

    /// The second name of a document has an unfinished mark while its replacement is empty, and none when the
    /// replacement has content. Both go when the replacement fails.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_second_name_is_marked_only_for_an_empty_replacement() {
        let dir = vectorcraft_testkit::TempDir::new("windows-second-name");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        for empty in [true, false] {
            let other = second_name(&path, empty).unwrap();
            let mark = other.with_extension(UNFINISHED_MARK);
            assert_eq!((std::fs::read(&other).unwrap(), std::fs::read(&mark).ok()), (b"old".to_vec(), empty.then(|| b"unfinished".to_vec())));
            std::fs::remove_file(&other).unwrap();
            unmark_gone(&other);
            assert!(take_over(&path, &dir.join("missing.tmp"), empty).is_err());
            assert_eq!(names(&dir), ["doc.vectorcraft"], "{empty}");
        }
        // A second name that the system moved keeps its mark.
        let other = second_name(&path, true).unwrap();
        let moved = other.with_extension("tmp~RF1a2b.TMP");
        std::fs::rename(&other, &moved).unwrap();
        remove_second_name(&other);
        assert_eq!([&moved, &other.with_extension(UNFINISHED_MARK)].map(|file| file.exists()), [true, true]);
    }

    /// A file whose access control list denies writing is not replaced, and keeps its list.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_file_that_denies_writing_is_not_replaced() {
        let dir = vectorcraft_testkit::TempDir::new("windows-denies-writing");
        let path = dir.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        icacls(&path, &["/deny", &format!("{}:(WD,AD)", me())]);
        let own = access(&path);
        let refused = write_atomic(&path, b"new").unwrap_err();
        assert!(crate::read_only_location(&refused), "{refused:?}");
        assert_eq!((std::fs::read(&path).unwrap(), access(&path)), (b"old".to_vec(), own));
        assert_eq!(names(&dir), ["doc.vectorcraft"]);
    }

    /// A file that became read-only while its replacement was written is refused with the error of the
    /// caller's check, and with the system's error when the check allows it.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_file_that_became_read_only_is_refused_with_the_reason_of_the_check() {
        let dir = vectorcraft_testkit::TempDir::new("windows-read-only-meanwhile");
        let path = dir.join("doc.svg");
        std::fs::write(&path, b"old").unwrap();
        let writable = std::fs::metadata(&path).unwrap().permissions();
        assert!(!writable.readonly(), "the file starts writable");
        let save = |check: &dyn Fn() -> io::Result<()>| {
            let saved = crate::write_atomic_with_check(
                &path,
                |f| {
                    let mut read_only = writable.clone();
                    read_only.set_readonly(true);
                    std::fs::set_permissions(&path, read_only)?;
                    f.write_all(b"new")
                },
                check,
            );
            std::fs::set_permissions(&path, writable.clone()).unwrap();
            assert_eq!((std::fs::read(&path).unwrap(), names(&dir)), (b"old".to_vec(), vec!["doc.svg".to_string()]));
            saved.unwrap_err()
        };
        assert_eq!(save(&|| Err(io::Error::other("it is read-only"))).to_string(), "it is read-only");
        assert_eq!(save(&|| Ok(())).kind(), io::ErrorKind::PermissionDenied);
    }

    /// A name with a NUL in it is refused, and the file whose name is the part before the NUL stays as it is.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_name_with_a_nul_replaces_no_other_file() {
        let dir = vectorcraft_testkit::TempDir::new("windows-nul");
        let (victim, tmp) = (dir.join("victim.svg"), dir.join("new.tmp"));
        std::fs::write(&victim, b"old").unwrap();
        // A name this long is left out of the temporary file's name.
        let path = dir.join(format!("victim.svg\0{}", "a".repeat(190)));
        assert_eq!(write_atomic(&path, b"new").unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(names(&dir), ["victim.svg"]);
        std::fs::write(&tmp, b"new").unwrap();
        assert_eq!(put(&tmp, &path).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(put_with_backup(&tmp, &path, &|| Ok(())).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!((std::fs::read(&victim).unwrap(), std::fs::read(&tmp).unwrap()), (b"old".to_vec(), b"new".to_vec()));
    }

    /// The step for a volume without access control lists gives the new file the old one's creation time.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn the_creation_time_is_copied_without_a_replacement() {
        let dir = vectorcraft_testkit::TempDir::new("windows-creation-time");
        let (path, tmp) = (dir.join("doc.vectorcraft"), dir.join("new.tmp"));
        let created = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        File::create(&path).unwrap().set_times(FileTimes::new().set_created(created)).unwrap();
        std::fs::write(&tmp, b"new").unwrap();
        keep_creation_time(&path, &tmp).unwrap();
        assert_eq!(std::fs::metadata(&tmp).unwrap().created().unwrap(), created);
        assert_eq!(std::fs::read(&tmp).unwrap(), b"new");
    }

    /// Content that can be neither renamed nor copied back stays in a file, and the error names it.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn content_that_cannot_be_moved_back_is_named() {
        let dir = vectorcraft_testkit::TempDir::new("windows-move-back");
        let (tmp, other) = (dir.join("a.tmp"), dir.join("b.tmp"));
        // No file can take the name of a folder with a file in it.
        std::fs::create_dir(&tmp).unwrap();
        std::fs::write(tmp.join("inside"), b"").unwrap();
        std::fs::write(&other, b"new").unwrap();
        let error = move_back(&other, &tmp).unwrap_err().into_error();
        assert!(crate::names_kept_content(&error), "{error:?}");
        let kept = dir.join("b.new");
        assert!(error.to_string().contains(&*kept.to_string_lossy()), "{error}");
        assert_eq!(std::fs::read(&kept).unwrap(), b"new");
        assert!(!crate::overwrite_cut_short(&error), "the file itself was not touched: {error:?}");
    }

    /// After a replacement that moved the old file away, the old file gets its name back. When it can't,
    /// the error says that the file is not as it was, and names the old and the new content.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_file_that_cannot_be_restored_is_reported_as_damaged() {
        let dir = vectorcraft_testkit::TempDir::new("windows-restore");
        let (path, tmp, backup) = (dir.join("doc.vectorcraft"), dir.join("a.tmp"), dir.join("a.old"));
        let failed = || io::Error::from_raw_os_error(1177);
        std::fs::write(&tmp, b"new").unwrap();
        std::fs::write(&backup, b"old").unwrap();
        let restored = restore(failed(), &tmp, &path, &backup);
        assert!(!crate::names_kept_content(&restored), "{restored:?}");
        assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(&tmp).unwrap()), (b"old".to_vec(), b"new".to_vec()));
        std::fs::rename(&path, &backup).unwrap();
        // No file can get a name in a folder that is not there.
        let error = restore(failed(), &tmp, &dir.join("missing").join("doc.vectorcraft"), &backup);
        assert!(crate::overwrite_cut_short(&error), "{error:?}");
        let kept = dir.join("a.new");
        for (file, content) in [(&kept, b"new"), (&backup, b"old")] {
            assert!(error.to_string().contains(&*file.to_string_lossy()), "{error}");
            assert_eq!(std::fs::read(file).unwrap(), content);
        }
        // A file that another program put at the free name stays, and so do the other two.
        std::fs::rename(&kept, &tmp).unwrap();
        std::fs::write(&path, b"theirs").unwrap();
        let error = restore(failed(), &tmp, &path, &backup);
        assert!(crate::overwrite_cut_short(&error), "{error:?}");
        assert!(error.to_string().contains(&*backup.to_string_lossy()), "{error}");
        assert_eq!([&path, &kept, &backup].map(|file| std::fs::read(file).unwrap()), [b"theirs".to_vec(), b"new".to_vec(), b"old".to_vec()]);
    }

    /// Where no second name of the file can be made, the file itself is replaced, with the same things
    /// kept, and the backup is removed. A replacement that isn't there leaves the file as it was.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_replacement_with_a_backup_keeps_the_same() {
        let dir = vectorcraft_testkit::TempDir::new("windows-backup");
        let (path, tmp) = (dir.join("doc.vectorcraft"), dir.join("new.tmp"));
        std::fs::write(&path, b"old").unwrap();
        std::fs::write(&tmp, b"new").unwrap();
        make_private(&path);
        let own = access(&path);
        put_with_backup(&tmp, &path, &|| Ok(())).unwrap();
        assert_eq!((std::fs::read(&path).unwrap(), access(&path)), (b"new".to_vec(), own));
        assert_eq!(names(&dir), ["doc.vectorcraft"]);
        assert!(put_with_backup(&tmp, &path, &|| Ok(())).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(names(&dir), ["doc.vectorcraft"]);
    }

    /// The new file has the zone mark of the old one and the time at which its own content was written.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_replacement_that_gets_a_zone_mark_keeps_its_time() {
        let dir = vectorcraft_testkit::TempDir::new("windows-zone-time");
        let (path, tmp) = (dir.join("doc.vectorcraft"), dir.join("new.tmp"));
        std::fs::write(&path, b"old").unwrap();
        std::fs::write(zone_mark(&path), ZONE).unwrap();
        let written = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        std::fs::write(&tmp, b"new").unwrap();
        OpenOptions::new().write(true).open(&tmp).unwrap().set_modified(written).unwrap();
        put(&tmp, &path).unwrap();
        assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(zone_mark(&path)).unwrap()), (b"new".to_vec(), ZONE.to_vec()));
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), written);
    }

    /// The file is compared once the temporary file has its access control list, right before it is
    /// replaced. A refusal then keeps the file, and a save leaves no temporary file.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[test]
    fn a_file_changed_while_its_replacement_is_prepared_is_kept() {
        let dir = vectorcraft_testkit::TempDir::new("windows-late-check");
        let (path, tmp) = (dir.join("doc.vectorcraft"), dir.join("new.tmp"));
        std::fs::write(&path, b"old").unwrap();
        make_private(&path);
        let own = access(&path);
        std::fs::write(&tmp, b"new").unwrap();
        let refuse = || {
            assert_eq!(access(&tmp), own, "the replacement is ready");
            std::fs::write(&path, b"newer")?;
            Err(io::Error::other("changed"))
        };
        assert_eq!(put_checked(&tmp, &path, &refuse).unwrap_err().to_string(), "changed");
        assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(&tmp).unwrap()), (b"newer".to_vec(), b"new".to_vec()));
        assert_eq!(put_with_backup(&tmp, &path, &|| Err(io::Error::other("changed"))).unwrap_err().to_string(), "changed");
        assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(&tmp).unwrap()), (b"newer".to_vec(), b"new".to_vec()));
        std::fs::remove_file(&tmp).unwrap();
        let saved = crate::write_atomic_with_check(&path, |f| f.write_all(b"new"), || Err(io::Error::other("changed")));
        assert_eq!(saved.unwrap_err().to_string(), "changed");
        assert_eq!((std::fs::read(&path).unwrap(), names(&dir)), (b"newer".to_vec(), vec!["doc.vectorcraft".to_string()]));
    }
}
