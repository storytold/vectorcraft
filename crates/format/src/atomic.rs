//! [`write_atomic_with`] writes and flushes a temporary file, then renames it over its destination.
//! A failure while writing or flushing the temporary file leaves the original file unchanged.
//! On Unix, saves also flush the destination directory after the complete file is written.
//! An error at that step reports that the file was written. A flush that does not answer within two
//! seconds does not hold the save, which is then reported as done with the directory not known to
//! be flushed ([`sync_parent`]). The writers that check the open directory
//! ([`write_atomic_checked`], [`write_new_checked`]) fail and write nothing when it does not open
//! within two seconds. They wait for it without a limit where the system starts no thread to open it.
//! [`write_new_with`] creates a file the same way without ever replacing one.
//!
//! Where a folder refuses the temporary file or the rename (some network shares, a file another
//! program holds open), the new content is first written and flushed elsewhere and only then copied
//! into the file itself. That copy isn't atomic, so the file as it was is copied and flushed beside
//! the temporary file first (#1695): if the copy into the file fails or is cut short, both versions
//! are on disk, and the error names them. Where that copy of the old file can't be made, the file
//! is left as it was and the save fails.
//!
//! Work canceled ([`vectorcraft_doc::cancel`]) by the time the temporary file is written and flushed
//! puts nothing in place: the temporary file is removed, the file stays as it was (or absent), and
//! the error wraps [`vectorcraft_doc::cancel::Cancelled`].
//!
//! On macOS `File::sync_all` is a full flush (`F_FULLFSYNC`), which SMB shares refuse with
//! `ENOTSUP` and virtiofs shares (folders shared into a macOS VM) with `ENOTTY`, while a plain
//! `fsync` works: [`sync_file`] falls back to the plain one there (#1620).

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(unix)]
use crate::folder_flush::{FLUSH_WAIT, flush_folder};
#[cfg(unix)]
use crate::folder_open::open_in_time;
use crate::unfinished::host_hash;
#[cfg(unix)]
use crate::unflushed::note_without_flush;
#[cfg(windows)]
pub use crate::windows_replace::keep_permissions;
#[cfg(windows)]
use crate::windows_replace::{create_like, put_checked, writable};

/// Reports whether a write error identifies a read-only location.
/// It returns false for recovery errors and for errors flushing a directory after a completed write, including PermissionDenied.
pub fn read_only_location(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::ReadOnlyFilesystem | io::ErrorKind::PermissionDenied)
        && !error.get_ref().is_some_and(|e| e.is::<RecoveryError>() || e.is::<OverwriteError>() || e.is::<WrittenError>())
}

/// Reports whether a write that failed with `error` had already put the file in place: only its
/// folder could not be flushed afterwards.
pub fn put_in_place(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<WrittenError>())
}

/// Reports whether exclusive placement fails because the destination name is taken.
pub fn name_taken(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<NameTakenError>())
}

fn mark_name_taken(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::AlreadyExists { io::Error::new(error.kind(), NameTakenError(error)) } else { error }
}

#[derive(Debug)]
struct NameTakenError(io::Error);

impl std::fmt::Display for NameTakenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for NameTakenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Reports whether a write that failed with `error` had already begun to overwrite the file, which
/// may then hold neither its old content nor the new one, or, on Windows, be missing. Every other
/// failed write leaves the file as it was or, by [`put_in_place`], holding the new content.
pub fn overwrite_cut_short(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<OverwriteError>())
}

/// Reports whether `error` names the file that has the new content of the write that failed. That file
/// can be the temporary one, so the caller does not remove it.
pub fn names_kept_content(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<RecoveryError>() || e.is::<OverwriteError>())
}

#[derive(Debug)]
struct WrittenError {
    path: PathBuf,
    error: io::Error,
}

impl std::fmt::Display for WrittenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "The file was written to {}. Its folder could not be flushed: {}", self.path.display(), self.error)
    }
}

impl std::error::Error for WrittenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Marks the existing recovery message without changing its text or the returned error kind.
#[derive(Debug)]
pub(crate) struct RecoveryError(pub(crate) String);

impl std::fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RecoveryError {}

/// The recovery message of a write that failed while its content was copied into the file itself, or
/// after the file was moved away ([`overwrite_cut_short`]).
#[derive(Debug)]
pub struct OverwriteError(pub String);

impl std::fmt::Display for OverwriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OverwriteError {}

/// Write `bytes` to `path` atomically (see the module docs).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, |f| f.write_all(bytes))
}

/// This function writes `path` atomically with `fill`, which writes content into a temporary file.
/// A failure from `fill`, flushing that file, or cancellation ([`vectorcraft_doc::cancel`]) leaves `path` unchanged.
/// A link at `path` is followed once. When it leads to another file once `fill` is done, the write fails and replaces neither.
/// Cleanup attempts to remove the temporary file and ignores removal errors.
/// When the folder refuses the temporary file or the rename, the content is copied into `path` instead (see the module docs).
/// The new file keeps the old one's permissions ([`keep_permissions`]). On Windows a file that denies writing is refused before `fill` runs.
pub fn write_atomic_with(path: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    write_atomic_with_check(path, fill, || Ok(()))
}

/// What a caller of [`write_atomic_with_check`] does as the file is put in place. A closure is its
/// [`Self::check`].
pub trait Replacing {
    /// Runs before anything is written, with the file that the write replaces: the path, with a link at its
    /// end followed.
    fn resolved(&self, _target: &Path) {}

    /// Runs just before the staged file is renamed or the destination is written in place.
    fn check(&self) -> io::Result<()>;

    /// Runs after the last [`Self::check`], right before the content is copied into the file that was there, open as
    /// `destination`. Another program can have moved that file to another path since the writer opened it. An error
    /// leaves it as it was.
    fn writes_into(&self, _destination: &File) -> io::Result<()> {
        Ok(())
    }

    /// Runs right before the content is copied into the new file that the writer has just created, open as
    /// `destination`.
    fn created(&self, _destination: &File) {}

    /// Runs once the content is copied into the destination itself, open as `destination`, because the
    /// folder refused the staged file or its rename.
    fn copied(&self, _destination: &File) {}
}

impl<F: Fn() -> io::Result<()>> Replacing for F {
    fn check(&self) -> io::Result<()> {
        self()
    }
}

/// Runs the check of `before_replace` just before renaming the staged file or writing the destination
/// in place. A refusal leaves the destination alone and removes the staging file and any backup.
pub fn write_atomic_with_check(path: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>, before_replace: impl Replacing) -> io::Result<()> {
    #[cfg(windows)]
    {
        write_keeping(path, fill, || Ok(()), before_replace)
    }
    #[cfg(not(windows))]
    {
        // Replacing a file: its staging copy starts owner-only, so a private document is never readable
        // beside the target before `keep_permissions` has run (#1712). A new file keeps the default mode.
        let resolved = resolve_link(path)?;
        let replacing = resolved.target.exists();
        let create = |tmp: &Path| if replacing { create_private(tmp) } else { create_new(tmp) };
        write_atomic_staged(path, &resolved, fill, create, || Ok(()), before_replace, rename_over)
    }
}

#[cfg(feature = "test-access")]
thread_local! {
    static REFUSE_NEXT_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes the folder refuse the next rename over a file on this thread, so the content is copied into it.
#[cfg(feature = "test-access")]
pub fn refuse_next_rename() {
    REFUSE_NEXT_RENAME.set(true);
}

/// Whether [`refuse_next_rename`] asked to refuse this rename.
fn rename_refused_once() -> bool {
    #[cfg(feature = "test-access")]
    return REFUSE_NEXT_RENAME.replace(false);
    #[cfg(not(feature = "test-access"))]
    false
}

/// Puts `tmp` in place of `target` once `check` allows it, asked right before that step. On Windows
/// `target` keeps what [`put_checked`] keeps.
fn rename_over(tmp: &Path, target: &Path, check: &dyn Fn() -> io::Result<()>) -> io::Result<()> {
    if rename_refused_once() {
        check()?;
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(windows)]
    return put_checked(tmp, target, check);
    #[cfg(not(windows))]
    check().and_then(|()| std::fs::rename(tmp, target))
}

/// [`write_atomic_staged`] with a temporary file that has the replaced file's access control list
/// and attributes from the start. It gets the streams that the file has when it is replaced.
#[cfg(windows)]
fn write_keeping(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    check: impl Fn() -> io::Result<()>,
    before_replace: impl Replacing,
) -> io::Result<()> {
    let resolved = resolve_link(path)?;
    let target = &resolved.target;
    writable(target)?;
    let replacing = target.exists();
    let create = |tmp: &Path| if replacing { create_like(tmp, target) } else { create_new(tmp) };
    write_atomic_staged(path, &resolved, fill, create, check, before_replace, rename_over)
}

fn create_new(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// [`write_atomic_with`] for a `path` the caller has allowed by its name. On Unix the folder that
/// holds the file is opened once, and `allowed` is asked again with the path that open folder has
/// then, joined with the file's name. The temporary file, the replacement, a copy over the file
/// where the folder refuses the replacement, and the folder flush all go through that open folder,
/// and none of them looks its path up again. A folder that does not open within two seconds fails the
/// write with [`io::ErrorKind::TimedOut`], and nothing is written; where the system starts no thread to
/// open it, the write waits for it without a limit. A folder replaced (or swapped for a link) before it is
/// opened fails `allowed`. A folder replaced after it is opened does not receive the file. A link at
/// the final name is followed once before the folder is opened, as [`write_atomic_with`] follows it,
/// and fails the write when it leads to another file by the time the file is put in place;
/// a link put there later is replaced, never followed. A folder that moved after it was opened is
/// checked with `allowed` again at its new path right before the file is put in place, and a folder
/// whose new path the system does not report fails. Elsewhere this is `allowed(path)` followed by
/// [`write_atomic_with`].
#[cfg(unix)]
pub fn write_atomic_checked(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    allowed: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    write_atomic_checked_with(path, fill, allowed, || Ok(()))
}

/// Like [`write_atomic_checked`], with a separate check just before renaming the staged file or
/// writing the destination in place. A refusal removes the staging file and any backup.
#[cfg(unix)]
pub fn write_atomic_checked_with(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    allowed: impl Fn(&Path) -> io::Result<()>,
    before_replace: impl Replacing,
) -> io::Result<()> {
    write_checked_in(path, fill, allowed, before_replace, false)
}

/// Exclusive creation with the same open-folder checks and time limit as [`write_atomic_checked`].
/// Existing entries, including symbolic links, are never followed or replaced.
#[cfg(unix)]
pub fn write_new_checked(path: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>, allowed: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    write_new_checked_with(path, fill, allowed, || Ok(()))
}

/// [`write_new_checked`] with the separate check `before_create`, as in [`write_new_with_check`].
#[cfg(unix)]
pub fn write_new_checked_with(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    allowed: impl Fn(&Path) -> io::Result<()>,
    before_create: impl Replacing,
) -> io::Result<()> {
    write_checked_in(path, fill, allowed, before_create, true)
}

#[cfg(unix)]
fn write_checked_in(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    allowed: impl Fn(&Path) -> io::Result<()>,
    before_replace: impl Replacing,
    exclusive: bool,
) -> io::Result<()> {
    use rustix::fs::{AtFlags, Mode, OFlags};
    // A path written as a folder (`draft.svg/`, `draft.svg/.`) is not a file path: `file_name`
    // would drop the slash and save `draft.svg`.
    let spelled = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str());
    if spelled.ends_with(b"/") || spelled.ends_with(b"/.") || spelled == b"." {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{}: not a file path", path.display())));
    }
    let resolved = if exclusive { Resolved { target: path.to_path_buf(), named: None } } else { resolve_link(path)? };
    let name = resolved
        .target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("{}: not a file path", resolved.target.display())))?
        .to_os_string();
    let parent = resolved.target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let dir = open_in_time(parent, open_folder)?;
    let real = opened_folder_path(&dir, parent)?;
    let target = real.join(stored_name(&dir, &real, &name));
    allowed(&target)?;
    before_replace.resolved(&target);
    // Only whether a file is there: its permissions are read again once it is about to be replaced.
    let replacing = rustix::fs::statat(&dir, &name, AtFlags::SYMLINK_NOFOLLOW).is_ok();
    let tmp_name = temp_path(&target)?.file_name().map(std::ffi::OsStr::to_os_string).unwrap_or_default();
    // Replacing a file: owner-only while it is written, as in `write_atomic_with`.
    let mode = if replacing { Mode::RUSR | Mode::WUSR } else { Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::WGRP | Mode::ROTH | Mode::WOTH };
    let new_file = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let remove_tmp = || {
        // Best effort: the temporary file is all there is to clean up.
        let _ = rustix::fs::unlinkat(&dir, &tmp_name, AtFlags::empty());
    };
    // The folder may have moved since it was opened: messages name it where it is now.
    let now = |file: &std::ffi::OsStr| folder_now(&dir, &real).join(file);
    // Right before the file is put in place: a folder that moved since it was opened is checked
    // again where it is now, so a move out of the allowed folders does not receive the file.
    let still_allowed = || -> io::Result<()> {
        still_leads_to(path, &resolved)?;
        let here = folder_now(&dir, &real);
        let open = rustix::fs::fstat(&dir)?;
        // The path itself, not a link that leads to the folder from elsewhere.
        let same = |p: &Path| {
            std::fs::canonicalize(p).is_ok_and(|c| c == p) && rustix::fs::stat(p).is_ok_and(|s| (s.st_dev, s.st_ino) == (open.st_dev, open.st_ino))
        };
        if here == real && same(&real) {
            return Ok(());
        }
        if here == real || !same(&here) {
            return Err(io::Error::other(format!("{}: the folder moved while the file was written", target.display())));
        }
        allowed(&here.join(stored_name(&dir, &here, &name)))
            .map_err(|_| io::Error::other(format!("{}: the folder moved while the file was written", target.display())))
    };
    // Right before a new file is created. A file that is replaced is asked about once the new one has its permissions.
    let before_create = || if exclusive { before_replace.check() } else { Ok(()) };
    let synced = || {
        // A second handle to the same open folder: a flush that does not answer in time keeps it.
        let opened = dir.try_clone().map(File::from).and_then(|dir| Ok((dir.metadata()?, dir))).inspect_err(note_without_flush);
        let flushed = opened.and_then(|(found, dir)| {
            flush_folder((&found).into(), FLUSH_WAIT, move || {
                // Opened for reading here: the folder handle above may allow name lookups only.
                Ok(File::from(rustix::fs::openat(&dir, ".", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?))
            })
        });
        flushed.map(drop).map_err(|error| io::Error::new(error.kind(), WrittenError { path: now(&name), error }))
    };
    let open_target = |write: bool| -> io::Result<File> {
        // Opened without `O_CREAT`: a missing target, one removed meanwhile included, is created
        // only by `create_target`, after the last check.
        #[cfg(test)]
        if write && let Some(hook) = BEFORE_TARGET_OPEN.with(|h| h.borrow_mut().take()) {
            hook();
        }
        // `O_NONBLOCK`: a FIFO at the name fails the regular-file check instead of waiting for a reader.
        let flags = if write { OFlags::WRONLY | OFlags::NONBLOCK } else { OFlags::RDONLY };
        let file = File::from(rustix::fs::openat(&dir, &name, flags | OFlags::NOFOLLOW | OFlags::CLOEXEC, mode)?);
        if write {
            protected_regular(&dir, &file)?;
        }
        Ok(file)
    };
    let create_target = || -> io::Result<File> { Ok(File::from(rustix::fs::openat(&dir, &name, new_file, mode)?)) };
    // The rest of a new file whose content is copied from `from` into `to`, which `create_target` made.
    // As in the function of this name, a file that another program wrote to or put there instead stays.
    let copy_to_new = |mut from: File, mut to: File| -> io::Result<()> {
        let names_file = |to: &File| -> io::Result<bool> {
            let (named, open) = (rustix::fs::statat(&dir, &name, AtFlags::SYMLINK_NOFOLLOW)?, rustix::fs::fstat(to)?);
            Ok((named.st_dev, named.st_ino) == (open.st_dev, open.st_ino))
        };
        if file_len(&to).is_some_and(|len| len > 0) || !names_file(&to)? {
            return Err(mark_name_taken(io::ErrorKind::AlreadyExists.into()));
        }
        #[cfg(test)]
        if let Some(hook) = BEFORE_COPY.with(|h| h.borrow_mut().take()) {
            hook();
        }
        before_replace.created(&to);
        let copied = io::copy(&mut from, &mut to).and_then(|_| sync_file(&to));
        let ours = names_file(&to);
        if let Err(e) = copied {
            if !matches!(ours, Ok(true)) {
                return Err(e);
            }
            let aside = Path::new(&tmp_name).with_extension("part");
            let shown = |file: &Path| now(file.as_os_str());
            return Err(remove_incomplete(e, std::os::fd::AsFd::as_fd(&dir), (Path::new(&name), &aside), &to, &shown));
        }
        if ours? { Ok(()) } else { Err(mark_name_taken(io::ErrorKind::AlreadyExists.into())) }
    };
    #[cfg(test)]
    let rename_refused = || RENAME_REFUSED.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let rename_refused = || false;
    match rustix::fs::openat(&dir, &tmp_name, new_file, mode).map(File::from) {
        Ok(mut f) => {
            let marked =
                mark_unfinished(Path::new(&tmp_name), |mark| Ok(File::from(rustix::fs::openat(&dir, mark, new_file, Mode::RUSR | Mode::WUSR)?)));
            let filled = fill(&mut f).and_then(|()| sync_file(&f)).and_then(|()| not_cancelled());
            let filled = unmark_filled(filled, Some(marked), Path::new(&tmp_name), |file| {
                rustix::fs::unlinkat(&dir, file, AtFlags::empty()).map_err(io::Error::from)
            });
            // Checked before the temporary file takes the old file's wider permissions, and again
            // right before the rename.
            if let Err(e) = filled.and_then(|()| still_allowed()) {
                drop(f);
                remove_tmp();
                return Err(e);
            }
            if exclusive {
                // A close can take long in a network folder.
                drop(f);
                if let Err(e) = before_create() {
                    remove_tmp();
                    return Err(e);
                }
                // Both names are relative to the validated open folder. A name taken meanwhile
                // is reported to the caller so it can ask before replacing it.
                #[cfg(test)]
                let refuse = LINK_REFUSED.with(std::cell::Cell::get);
                #[cfg(not(test))]
                let refuse = false;
                let linked =
                    if refuse { Err(rustix::io::Errno::OPNOTSUPP) } else { rustix::fs::linkat(&dir, &tmp_name, &dir, &name, AtFlags::empty()) };
                let placed = match linked {
                    Ok(()) => Ok(()),
                    Err(e) if e == rustix::io::Errno::EXIST => Err(mark_name_taken(e.into())),
                    Err(_) => (|| {
                        let from =
                            File::from(rustix::fs::openat(&dir, &tmp_name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())?);
                        still_allowed().and_then(|()| before_create())?;
                        match rename_no_replace_at(std::os::fd::AsFd::as_fd(&dir), Path::new(&tmp_name), Path::new(&name)) {
                            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                                before_create()?;
                                copy_to_new(from, create_target().map_err(mark_name_taken)?)
                            }
                            renamed => renamed.map_err(mark_name_taken),
                        }
                    })(),
                };
                remove_tmp();
                return placed.and_then(|()| synced());
            }
            // The file's permissions as they are now, after `fill`, as in `write_atomic_with`: a
            // change made to them meanwhile is kept. Best effort; a file that can't be looked at
            // leaves the replacement owner-only.
            if let Ok(old) = rustix::fs::statat(&dir, &name, AtFlags::SYMLINK_NOFOLLOW) {
                let _ = keep_permissions_at(&dir, &name, &old, &f);
            }
            drop(f);
            if let Err(e) = still_allowed().and_then(|()| before_replace.check()) {
                remove_tmp();
                return Err(e);
            }
            let renamed = if rename_refused() || rename_refused_once() {
                Err(rustix::io::Errno::ACCESS)
            } else {
                rustix::fs::renameat(&dir, &tmp_name, &dir, &name)
            };
            let Err(refused) = renamed else { return synced() };
            // The file as it was is copied beside the temporary file, through the open folder, or
            // to the system's folder where the open folder takes no new file.
            let old_name = Path::new(&tmp_name).with_extension("old").into_os_string();
            let old_elsewhere = std::env::temp_dir().join(&old_name);
            let old_in_folder = std::cell::Cell::new(true);
            let over = Over {
                keep_tmp: &|| {
                    let whole = Path::new(&tmp_name).with_extension("new");
                    let free = rustix::fs::statat(&dir, &whole, AtFlags::SYMLINK_NOFOLLOW).is_err();
                    let renamed = free && rustix::fs::renameat(&dir, &tmp_name, &dir, &whole).is_ok();
                    if !renamed {
                        let owner_only = Mode::RUSR | Mode::WUSR;
                        mark_kept(Path::new(&tmp_name), |mark| Ok(File::from(rustix::fs::openat(&dir, mark, new_file, owner_only)?)));
                    }
                    now(if renamed { whole.as_os_str() } else { &tmp_name })
                },
                create_old: &|| match rustix::fs::openat(&dir, &old_name, new_file, Mode::RUSR | Mode::WUSR) {
                    Ok(f) => {
                        old_in_folder.set(true);
                        Ok(File::from(f))
                    }
                    Err(e) if e == rustix::io::Errno::EXIST => Err(e.into()),
                    Err(_) => {
                        old_in_folder.set(false);
                        create_private(&old_elsewhere)
                    }
                },
                old: &|| if old_in_folder.get() { now(&old_name) } else { old_elsewhere.clone() },
                remove_old: &|| {
                    // Best effort: an unfinished copy is of no use.
                    if old_in_folder.get() {
                        let _ = rustix::fs::unlinkat(&dir, &old_name, AtFlags::empty());
                    } else {
                        let _ = std::fs::remove_file(&old_elsewhere);
                    }
                },
                open_tmp: &|| {
                    Ok(File::from(rustix::fs::openat(&dir, &tmp_name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())?))
                },
                remove_tmp: &remove_tmp,
                open_target: &open_target,
                create_target: &create_target,
                synced: &synced,
                still_allowed: &still_allowed,
            };
            write_over_in(&over, refused.into(), &before_replace)
        }
        // A folder that isn't there, a full volume: nothing can be saved there.
        Err(e) if matches!(io::Error::from(e).kind(), io::ErrorKind::NotFound | io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded) => {
            Err(e.into())
        }
        Err(refused) => {
            // The folder takes no temporary file: it is written in the system's folder and copied in.
            let elsewhere = std::env::temp_dir().join(&tmp_name);
            let mut f = create_private(&elsewhere).map_err(|_| io::Error::from(refused))?;
            let filled = fill(&mut f).and_then(|()| sync_file(&f)).and_then(|()| not_cancelled());
            drop(f);
            let remove = || {
                // Best effort: the temporary file is all there is to clean up.
                let _ = std::fs::remove_file(&elsewhere);
            };
            if let Err(e) = filled.and_then(|()| still_allowed()) {
                remove();
                return Err(e);
            }
            if exclusive {
                let placed = File::open(&elsewhere).and_then(|from| {
                    #[cfg(test)]
                    if let Some(hook) = AFTER_SYSTEM_TEMP_OPEN.with(|h| h.borrow_mut().take()) {
                        hook();
                    }
                    before_create()?;
                    match create_target() {
                        Ok(to) => copy_to_new(from, to),
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(mark_name_taken(e)),
                        Err(_) => Err(refused.into()),
                    }
                });
                remove();
                return placed.and_then(|()| synced());
            }
            let old = elsewhere.with_extension("old");
            let over = Over {
                keep_tmp: &|| keep_whole(&elsewhere),
                create_old: &|| create_private(&old),
                old: &|| old.clone(),
                remove_old: &|| {
                    let _ = std::fs::remove_file(&old);
                },
                open_tmp: &|| File::open(&elsewhere),
                remove_tmp: &remove,
                open_target: &open_target,
                create_target: &create_target,
                synced: &synced,
                still_allowed: &still_allowed,
            };
            write_over_in(&over, refused.into(), &before_replace)
        }
    }
}

/// The target [`write_atomic_checked`] opened without `O_CREAT`, checked as Linux's strictest
/// `fs.protected_regular` checks an `O_CREAT` open of an existing file: anything but a regular
/// file is refused, and so is a file in a sticky folder that others or the group can write to
/// when neither this process nor the folder's owner owns it.
#[cfg(unix)]
fn protected_regular(dir: &std::os::fd::OwnedFd, file: &File) -> io::Result<()> {
    let (folder, opened) = (rustix::fs::fstat(dir)?, rustix::fs::fstat(file)?);
    if rustix::fs::FileType::from_raw_mode(opened.st_mode) != rustix::fs::FileType::RegularFile {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    if refused_in_sticky_folder(rustix::fs::Mode::from_raw_mode(folder.st_mode), folder.st_uid, opened.st_uid, rustix::process::geteuid().as_raw()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

/// Whether a file owned by `owner` in a folder with mode `folder_mode` owned by `folder_owner` is
/// refused to the user `me`: the folder is sticky, others or the group can write to it, and
/// neither `me` nor `folder_owner` owns the file.
#[cfg(unix)]
fn refused_in_sticky_folder(folder_mode: rustix::fs::Mode, folder_owner: u32, owner: u32, me: u32) -> bool {
    use rustix::fs::Mode;
    folder_mode.contains(Mode::SVTX) && folder_mode.intersects(Mode::WGRP | Mode::WOTH) && owner != me && owner != folder_owner
}

/// See the Unix version. Here `allowed(path)` runs before the file is written and again after it is
/// filled, right before it is put in place; a refusal then removes the temporary file and leaves
/// `path` unchanged.
#[cfg(not(unix))]
pub fn write_atomic_checked(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    allowed: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    write_atomic_checked_with(path, fill, allowed, || Ok(()))
}

/// Checks the path before staging and before putting the file in place. Runs `before_replace`
/// right before renaming the staged file or writing in place. Removes the staged file after a
/// refusal when possible.
#[cfg(not(unix))]
pub fn write_atomic_checked_with(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    allowed: impl Fn(&Path) -> io::Result<()>,
    before_replace: impl Replacing,
) -> io::Result<()> {
    allowed(path)?;
    #[cfg(windows)]
    {
        write_keeping(path, fill, || allowed(path), before_replace)
    }
    #[cfg(not(windows))]
    {
        let resolved = resolve_link(path)?;
        let replacing = resolved.target.exists();
        let create = |tmp: &Path| if replacing { create_private(tmp) } else { create_new(tmp) };
        write_atomic_staged(path, &resolved, fill, create, || allowed(path), before_replace, rename_over)
    }
}

/// Exclusive creation checked before staging and again before placement. Off Unix these checks
/// have the same pathname-based limits as [`write_atomic_checked`].
#[cfg(not(unix))]
pub fn write_new_checked(path: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>, allowed: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    write_new_checked_with(path, fill, allowed, || Ok(()))
}

/// [`write_new_checked`] with the separate check `before_create`, as in [`write_new_with_check`].
#[cfg(not(unix))]
pub fn write_new_checked_with(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    allowed: impl Fn(&Path) -> io::Result<()>,
    before_create: impl Replacing,
) -> io::Result<()> {
    /// `before_create`, whose check follows that of `allowed`.
    struct Allowed<A, R> {
        allowed: A,
        before_create: R,
    }

    impl<A: Fn() -> io::Result<()>, R: Replacing> Replacing for Allowed<A, R> {
        fn check(&self) -> io::Result<()> {
            (self.allowed)().and_then(|()| self.before_create.check())
        }

        fn writes_into(&self, destination: &File) -> io::Result<()> {
            self.before_create.writes_into(destination)
        }

        fn created(&self, destination: &File) {
            self.before_create.created(destination);
        }
    }

    allowed(path)?;
    write_new_with_check(path, fill, Allowed { allowed: || allowed(path), before_create })
}

/// The path folder `dir` has now, which `parent` named when it was opened: `parent` with its links
/// followed, when that is still the folder `dir` holds (the same device and inode). A folder
/// replaced in between is an error.
#[cfg(unix)]
fn opened_folder_path(dir: &std::os::fd::OwnedFd, parent: &Path) -> io::Result<PathBuf> {
    let real = std::fs::canonicalize(parent)?;
    let (open, now) = (rustix::fs::fstat(dir)?, rustix::fs::stat(&real)?);
    if (open.st_dev, open.st_ino) != (now.st_dev, now.st_ino) {
        // Not a permission the file system refused: [`read_only_location`] does not take it for one.
        return Err(io::Error::other(format!("{}: the folder changed while it was opened", parent.display())));
    }
    Ok(real)
}

/// The name the entry `name` in the open folder `dir`, whose real path is `real`, is stored under.
/// On a volume that ignores letter case, `report.svg` can be stored as `Report.svg`, the name a
/// grant for that file was given. `name` itself when nothing is there, or when the entry the path
/// leads to is not the one in `dir` (the same device and inode, links not followed).
#[cfg(unix)]
fn stored_name(dir: &std::os::fd::OwnedFd, real: &Path, name: &std::ffi::OsStr) -> std::ffi::OsString {
    use rustix::fs::AtFlags;
    let Ok(here) = rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) else { return name.to_os_string() };
    let Ok(stored) = std::fs::canonicalize(real.join(name)) else { return name.to_os_string() };
    let same = stored.parent() == Some(real) && rustix::fs::lstat(&stored).is_ok_and(|s| (s.st_dev, s.st_ino) == (here.st_dev, here.st_ino));
    match stored.file_name() {
        Some(stored) if same => stored.to_os_string(),
        _ => name.to_os_string(),
    }
}

/// The folder at `parent`, opened for looking names up in it. On Linux, Android and FreeBSD that
/// is `O_PATH`, and on Apple platforms `O_SEARCH`: neither needs permission to list the folder, so
/// a folder that can be written and searched but not listed still takes the file. Where the system
/// refuses `O_SEARCH`, the folder is opened for reading.
#[cfg(unix)]
fn open_folder(parent: &Path) -> io::Result<std::os::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags};
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    let access = OFlags::PATH;
    #[cfg(target_vendor = "apple")]
    {
        // `O_EXEC`, which with `O_DIRECTORY` is `O_SEARCH` (<sys/fcntl.h>).
        let search = OFlags::from_bits_retain(0x4000_0000);
        match rustix::fs::open(parent, search | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()) {
            Err(e) if e == rustix::io::Errno::INVAL => {}
            opened => return Ok(opened?),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
    let access = OFlags::RDONLY;
    Ok(rustix::fs::open(parent, access | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?)
}

/// The path the open folder `dir` has now, which may differ from `opened`, its real path when it
/// was opened, after it moved. `opened` where the system does not say.
#[cfg(unix)]
fn folder_now(dir: &std::os::fd::OwnedFd, opened: &Path) -> PathBuf {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Ok(now) = std::fs::read_link(format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(dir)))
        && now.is_absolute()
    {
        return now;
    }
    #[cfg(target_vendor = "apple")]
    if let Ok(now) = rustix::fs::getpath(dir) {
        return PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(now.into_bytes()));
    }
    let _ = dir;
    opened.to_path_buf()
}

/// [`keep_permissions`] for the temporary file `tmp`, about to replace `name` in folder `dir`, whose
/// file has the status `old`. A name that does not hold a plain file has none to keep. The ACL is
/// read only from that same file (the same device and inode); when it can't be, the replacement
/// keeps no group or other permissions.
#[cfg(unix)]
fn keep_permissions_at(dir: &std::os::fd::OwnedFd, name: &std::ffi::OsStr, old: &rustix::fs::Stat, tmp: &File) -> io::Result<()> {
    use rustix::fs::{FileType, Mode};
    if FileType::from_raw_mode(old.st_mode) != FileType::RegularFile {
        return Ok(());
    }
    let mut mode = Mode::from_raw_mode(old.st_mode);
    let gid = rustix::fs::Gid::from_raw(old.st_gid);
    let kept_group = rustix::fs::fstat(tmp).is_ok_and(|t| t.st_gid == old.st_gid) || rustix::fs::fchown(tmp, None, Some(gid)).is_ok();
    if !kept_group || !keep_acl_at(dir, name, old, tmp) {
        mode.remove(Mode::RWXG | Mode::RWXO);
    }
    rustix::fs::fchmod(tmp, mode).map_err(io::Error::from)
}

/// [`keep_acl`] for `name` in folder `dir`, when it is still the file with the status `old`. The
/// file is opened with `O_PATH` without following a link, which needs no permission to read it, and
/// its ACL is read through `/proc/self/fd`, which names that open file.
#[cfg(target_os = "linux")]
fn keep_acl_at(dir: &std::os::fd::OwnedFd, name: &std::ffi::OsStr, old: &rustix::fs::Stat, tmp: &File) -> bool {
    use rustix::fs::{Mode, OFlags};
    use rustix::io::Errno;
    const ACL: &str = "system.posix_acl_access";
    let Ok(target) = rustix::fs::openat(dir, name, OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()) else {
        return false;
    };
    if !rustix::fs::fstat(&target).is_ok_and(|t| (t.st_dev, t.st_ino) == (old.st_dev, old.st_ino)) {
        return false;
    }
    let opened = format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&target));
    let mut buf = vec![0u8; 64 << 10];
    match rustix::fs::getxattr(opened.as_str(), ACL, &mut buf[..]) {
        Ok(n) => buf.get(..n).is_some_and(|acl| rustix::fs::fsetxattr(tmp, ACL, acl, rustix::fs::XattrFlags::empty()).is_ok()),
        Err(e) if e == Errno::NODATA => match rustix::fs::fremovexattr(tmp, ACL) {
            Ok(()) => true,
            Err(e) => e == Errno::NODATA || e == Errno::NOTSUP,
        },
        Err(e) => e == Errno::NOTSUP,
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn keep_acl_at(_: &std::os::fd::OwnedFd, _: &std::ffi::OsStr, _: &rustix::fs::Stat, _: &File) -> bool {
    true
}

/// [`write_atomic_with`], with `create` making the temporary file beside the target and `rename`
/// moving it over the target.
#[cfg(test)]
fn write_atomic_stepping(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    create: impl FnOnce(&Path) -> io::Result<File>,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    write_atomic_staged(path, &resolve_link(path)?, fill, create, || Ok(()), || Ok(()), |tmp, target, _| rename(tmp, target))
}

/// [`write_atomic_with`], with `create` making the temporary file beside the target. `check` runs after
/// the temporary file is filled, and again with `before_replace` right before it is put in place. An
/// error from either removes the temporary file and leaves `path` unchanged. `rename` puts the temporary
/// file in place. It gets both checks as one, asks it right before that step, and returns its refusal.
/// `resolved` is the file that `path` led to when the caller looked at it ([`resolve_link`]). The link is
/// not followed again for another target: one that leads elsewhere by then fails the write.
fn write_atomic_staged(
    path: &Path,
    resolved: &Resolved,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    create: impl FnOnce(&Path) -> io::Result<File>,
    check: impl Fn() -> io::Result<()>,
    before_replace: impl Replacing,
    rename: impl FnOnce(&Path, &Path, &dyn Fn() -> io::Result<()>) -> io::Result<()>,
) -> io::Result<()> {
    #[cfg(test)]
    if let Some(hook) = BEFORE_STAGING.with(|h| h.borrow_mut().take()) {
        hook();
    }
    let target = &resolved.target;
    before_replace.resolved(target);
    let check = || still_leads_to(path, resolved).and_then(|()| check());
    let beside = temp_path(target)?;
    // `refused`: why the folder takes no temporary file (it is in the system's folder then).
    let (tmp, mut f, refused) = match create(&beside) {
        Ok(f) => (beside, f, None),
        // A folder that isn't there, a full volume: nothing can be saved there.
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded) => return Err(e),
        Err(e) => {
            let Some(tmp) = beside.file_name().map(|n| std::env::temp_dir().join(n)) else { return Err(e) };
            let Ok(f) = create_private(&tmp) else { return Err(e) };
            (tmp, f, Some(e))
        }
    };
    // Cleanup looks only beside the target.
    let marked = refused.is_none().then(|| mark_unfinished(&tmp, create_private));
    let filled = fill(&mut f).and_then(|()| sync_file(&f)).and_then(|()| not_cancelled());
    drop(f);
    let filled = unmark_filled(filled, marked, &tmp, |file| std::fs::remove_file(file));
    if let Err(e) = filled.and_then(|()| check()) {
        // Best effort: the temporary file is all there is to clean up.
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let refused = match refused {
        Some(e) => e,
        None => {
            // Best effort: a volume without Unix permissions (SMB, FAT) refuses them, and has none
            // to keep. On Windows `rename` keeps them ([`write_keeping`]).
            #[cfg(not(windows))]
            let _ = keep_permissions(target, &tmp);
            let refused_by_check = std::cell::Cell::new(false);
            // `path` too: on Windows `rename` takes a while before it asks.
            let last_check = || check().and_then(|()| before_replace.check()).inspect_err(|_| refused_by_check.set(true));
            let Err(e) = rename(&tmp, target, &last_check) else { return sync_written_parent(target) };
            // The new content is in the file that the error names, and may not be in `tmp`.
            if names_kept_content(&e) {
                return Err(e);
            }
            if refused_by_check.get() {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
            e
        }
    };
    write_over(&tmp, target, refused, &check, &before_replace)
}

/// The content of `tmp`, which is whole and flushed, copied into `target` itself, and `tmp`
/// removed: for a folder that `refused` the atomic replacement. When `target` can't be opened for
/// writing it is untouched: `tmp` is removed and `refused` returned, or the system's own error when
/// another program holds the file open ([`held_by_other`]). When what it holds can't be
/// copied aside first ([`keep_old`]) it is untouched too: `tmp` stays and the error names it. When
/// the copy into `target` fails it is damaged: `tmp` and the copy of the old content stay and the
/// error says where they are. Both stay too when `target` can't be emptied for the copy, which leaves
/// it as it was ([`overwrite_cut_short`] is `false` then). `check` runs again right before `target` is
/// overwritten.
fn write_over(tmp: &Path, target: &Path, refused: io::Error, check: &dyn Fn() -> io::Result<()>, before_replace: &dyn Replacing) -> io::Result<()> {
    let old = tmp.with_extension("old");
    let over = Over {
        keep_tmp: &|| keep_whole(tmp),
        create_old: &|| create_private(&old),
        old: &|| old.clone(),
        remove_old: &|| {
            let _ = std::fs::remove_file(&old);
        },
        open_tmp: &|| File::open(tmp),
        remove_tmp: &|| {
            let _ = std::fs::remove_file(tmp);
        },
        // A missing target is created by `create_target`, after the last check. An existing one is
        // opened with `O_CREAT` as before, so Linux's `fs.protected_regular` still applies to it.
        open_target: &|write| {
            if !write {
                return File::open(target);
            }
            if matches!(std::fs::symlink_metadata(target), Err(e) if e.kind() == io::ErrorKind::NotFound) {
                return Err(io::ErrorKind::NotFound.into());
            }
            OpenOptions::new().write(true).create(true).truncate(false).open(target)
        },
        create_target: &|| create_new(target),
        synced: &|| sync_written_parent(target),
        still_allowed: check,
    };
    write_over_in(&over, refused, before_replace)
}

/// Renames `tmp`, which holds whole content, to the extension `new` ([`Over::keep_tmp`]), or copies it
/// where the folder takes a new file and refuses the rename. Content that stays in `tmp` is marked
/// ([`mark_kept`]).
pub(crate) fn keep_whole(tmp: &Path) -> PathBuf {
    let whole = tmp.with_extension("new");
    if std::fs::symlink_metadata(&whole).is_err() {
        if std::fs::rename(tmp, &whole).is_ok() {
            return whole;
        }
        let copied = std::fs::copy(tmp, &whole).and_then(|_| OpenOptions::new().write(true).open(&whole)).and_then(|file| sync_file(&file));
        // Best effort: one whole copy is enough, and a partial one is of no use.
        let _ = std::fs::remove_file(if copied.is_ok() { tmp } else { &whole });
        if copied.is_ok() {
            return whole;
        }
    }
    mark_kept(tmp, create_private);
    tmp.to_path_buf()
}

/// Makes an empty file with the name of `tmp` and the extension [`KEPT_MARK`], which tells later saves,
/// also those of other processes, that `tmp` holds whole content and is not theirs to remove. `beside`
/// makes it in the folder of `tmp`. Where that folder takes no new file, it goes to the system's
/// temporary folder. Best effort.
pub(crate) fn mark_kept(tmp: &Path, beside: impl FnOnce(&Path) -> io::Result<File>) {
    let mark = tmp.with_extension(KEPT_MARK);
    let refused = beside(&mark).is_err_and(|e| e.kind() != io::ErrorKind::AlreadyExists);
    if let Some(name) = mark.file_name().filter(|_| refused) {
        let _ = create_private(&std::env::temp_dir().join(name));
    }
}

/// The extension of the file that [`mark_kept`] makes.
pub(crate) const KEPT_MARK: &str = "keep";

/// Makes a file with the name of the new file `tmp` and the extension [`UNFINISHED_MARK`]. While it is
/// there and not empty, `tmp` is not whole, so a later save may remove it once this process has ended
/// ([`crate::remove_unfinished`]). `beside` makes it in the folder of `tmp`, and never in place of another
/// file. The save goes on without it: a `tmp` without a mark is never removed.
pub(crate) fn mark_unfinished(tmp: &Path, beside: impl FnOnce(&Path) -> io::Result<File>) -> io::Result<File> {
    let mut mark = beside(&tmp.with_extension(UNFINISHED_MARK))?;
    // Best effort: an empty mark says nothing, as none does.
    let _ = mark.write_all(b"unfinished");
    Ok(mark)
}

/// `filled`, which says whether `tmp` has its whole content, once what [`mark_unfinished`] made is taken
/// back: before the content is put in place and before an error can name it. An error when the mark
/// stays. Content that is not whole is removed first, and keeps its mark when it can't be. `remove`
/// removes a file in the folder of `tmp`.
fn unmark_filled(filled: io::Result<()>, marked: Option<io::Result<File>>, tmp: &Path, remove: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    let remove = |file: &Path| match remove(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    let mark = tmp.with_extension(UNFINISHED_MARK);
    let Some(marked) = marked else { return filled };
    if let Err(e) = filled {
        // Best effort: what stays is removed by a later save.
        let _ = remove(tmp).and_then(|()| remove(&mark));
        return Err(e);
    }
    match marked {
        // Through the open file: another one may have its name by now.
        Ok(made) => remove(&mark).or_else(|_| made.set_len(0)),
        // One that an earlier process with the same id left would mark this content too.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => remove(&mark),
        Err(_) => Ok(()),
    }
}

/// The extension of the file that [`mark_unfinished`] makes.
pub(crate) const UNFINISHED_MARK: &str = "unfinished";

/// How [`write_over_in`] reaches its files: by their paths, or through a folder opened once
/// ([`write_atomic_checked`]).
struct Over<'a> {
    /// Called once, when the temporary file stays for an error message to name: gives it the extension
    /// `new`, or marks it ([`mark_kept`]), so that no later save takes it for an unfinished one, and
    /// returns where it is (its folder may have moved).
    keep_tmp: &'a dyn Fn() -> PathBuf,
    /// A new file, for its owner only and never replacing one, that the file as it was is copied to.
    create_old: &'a dyn Fn() -> io::Result<File>,
    /// Where the file `create_old` made is when an error message names it.
    old: &'a dyn Fn() -> PathBuf,
    /// Best effort: removes the file `create_old` made.
    remove_old: &'a dyn Fn(),
    open_tmp: &'a dyn Fn() -> io::Result<File>,
    /// Best effort.
    remove_tmp: &'a dyn Fn(),
    /// Opens the target without truncating it for writing when `true`, or for reading when `false`.
    /// It never creates a missing target: `create_target` does that, after the final check.
    open_target: &'a dyn Fn(bool) -> io::Result<File>,
    /// Creates a missing target after the final check and fails if its name is taken.
    create_target: &'a dyn Fn() -> io::Result<File>,
    /// The target's folder flushed, after the target is written.
    synced: &'a dyn Fn() -> io::Result<()>,
    /// Asked right before the target is overwritten: an error leaves it as it was.
    still_allowed: &'a dyn Fn() -> io::Result<()>,
}

/// [`write_over`] through `over`.
fn write_over_in(over: &Over<'_>, refused: io::Error, before_replace: &dyn Replacing) -> io::Result<()> {
    // A missing target is created only after the final check.
    if let Err(e) = (over.still_allowed)() {
        (over.remove_tmp)();
        return Err(e);
    }
    let opened = (over.open_tmp)().and_then(|from| {
        let to = match (over.open_target)(true) {
            Ok(to) => Some(to),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok((from, to))
    });
    let (mut from, to) = match opened {
        Ok(opened) => opened,
        Err(e) => {
            // Best effort: the temporary file is all there is to clean up.
            (over.remove_tmp)();
            // A target that another program holds open can be written once that program closes it,
            // while `refused` says that the location denies writing.
            return Err(if held_by_other(&e) { e } else { refused });
        }
    };
    // Nothing to keep of a file that is new or empty. The copy is read from the file `to` writes
    // into: one put at its name meanwhile is not copied in its place.
    let len = to.as_ref().and_then(file_len);
    let kept = to.is_some() && len != Some(0);
    if kept
        && let Err(e) = (over.open_target)(false).and_then(|mut target| {
            if !to.as_ref().is_some_and(|to| same_file(&target, to)) {
                return Err(io::Error::other("the file was replaced while it was opened"));
            }
            keep_old(&mut target, over)
        })
    {
        #[cfg(unix)]
        if let Err(e) = (over.still_allowed)() {
            drop((from, to));
            (over.remove_tmp)();
            return Err(e);
        }
        let why = format!(
            "{refused}, and the file can't be copied aside before it is overwritten ({e}); the new content is kept in {}",
            (over.keep_tmp)().display()
        );
        return Err(io::Error::new(refused.kind(), RecoveryError(why)));
    }
    let allowed = (over.still_allowed)().and_then(|()| before_replace.check());
    if let Err(e) = allowed.and_then(|()| to.as_ref().map_or(Ok(()), |to| before_replace.writes_into(to))) {
        // Nothing was overwritten: neither copy is needed.
        drop((from, to));
        (over.remove_tmp)();
        if kept {
            (over.remove_old)();
        }
        return Err(e);
    }
    let mut to = match to {
        Some(to) => to,
        None => match (over.create_target)() {
            Ok(to) => {
                before_replace.created(&to);
                to
            }
            // A file put at the name meanwhile is left alone, and reported as there.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                (over.remove_tmp)();
                return Err(e);
            }
            Err(_) => {
                (over.remove_tmp)();
                return Err(refused);
            }
        },
    };
    let emptied = to.set_len(0);
    // A file that could not be emptied and still has its length was not changed. One that this call
    // created is there now, so it never counts as unchanged.
    let unchanged = emptied.is_err() && len.is_some() && file_len(&to) == len;
    let copied = emptied.and_then(|()| io::copy(&mut from, &mut to)).and_then(|_| sync_file(&to));
    if copied.is_ok() {
        before_replace.copied(&to);
    }
    drop((from, to));
    let Err(e) = copied else {
        // Best effort: the file is saved, so the copies are no longer needed.
        (over.remove_tmp)();
        if kept {
            (over.remove_old)();
        }
        return (over.synced)();
    };
    let new = (over.keep_tmp)();
    let why = if kept {
        format!("{e} (the new content is kept in {}, the file as it was in {})", new.display(), (over.old)().display())
    } else {
        format!("{e} (the new content is kept in {})", new.display())
    };
    Err(if unchanged { io::Error::new(e.kind(), RecoveryError(why)) } else { io::Error::new(e.kind(), OverwriteError(why)) })
}

/// The length of `file`, when the system tells it.
fn file_len(file: &File) -> Option<u64> {
    file.metadata().ok().map(|m| m.len())
}

/// A flushed copy of what `target` holds, in the file `over.create_old` makes. A copy this call made
/// and could not finish is removed; a file already at that name is left as it is.
fn keep_old(target: &mut File, over: &Over<'_>) -> io::Result<()> {
    let mut to = (over.create_old)()?;
    let copied = io::copy(target, &mut to).and_then(|_| sync_file(&to));
    if copied.is_err() {
        drop(to);
        (over.remove_old)();
    }
    copied
}

/// Whether `a` and `b` are open on the same file (the same device and inode). Always `true` off
/// Unix.
fn same_file(a: &File, b: &File) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((a.metadata(), b.metadata()), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        true
    }
}

/// Whether `error` says that another program holds the file open without sharing it, or has locked
/// a part of it: `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION` of Windows
/// (<https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--0-499->).
pub(crate) fn held_by_other(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33))
}

/// A new file for its owner only (Unix): the system's temporary folder is shared.
pub(crate) fn create_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Create `path` with the content `fill` writes, never replacing a file or a link of that name. The
/// content goes to a temporary file beside it, which is then linked in under `path`
/// (`std::fs::hard_link`, which fails with `AlreadyExists` when the name is taken, also when it was
/// taken meanwhile). Where hard links fail for another reason, the temporary file is renamed to
/// `path` with a rename that fails when the name is taken ([`rename_no_replace`]). Either way the
/// file appears whole or not at all. Where that rename fails too, or the folder refuses the
/// temporary file (it is in the system's folder then), `path` is created with `create_new` and the
/// content is copied into it. A file already there is still never replaced, but a crash or a power
/// failure during the copy leaves a partial file. On Unix, what another program writes into the new
/// file itself during the copy is not kept apart from the content. A failed copy removes the new
/// file unless another program has put its own file there. On Unix a file put there right before the
/// removal is kept too, and where it can't be moved back to `path` the error says where it is.
/// Cleanup attempts to remove the temporary file and ignores removal errors.
pub fn write_new_with(path: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    write_new_with_check(path, fill, || Ok(()))
}

/// Runs the check `before_create` once the temporary file of [`write_new_with`] is flushed to the disk, just before the
/// file is created, and again before each other way to create it: the rename where the temporary file can't be linked, and
/// the copy where it can't be renamed either. A refusal creates nothing and removes the temporary file. The copy
/// gives its new file to [`Replacing::created`].
pub fn write_new_with_check(path: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>, before_create: impl Replacing) -> io::Result<()> {
    write_new_staged(path, fill, create_new, before_create, |tmp, path| std::fs::hard_link(tmp, path))
}

/// [`write_new_with`], with `link` linking the temporary file in under `path`.
#[cfg(test)]
fn write_new_linking(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    link: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    write_new_staged(path, fill, create_new, || Ok(()), link)
}

/// [`write_new_with_check`], with `create` making the temporary file beside `path` and `link` linking it in under `path`.
fn write_new_staged(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    create: impl FnOnce(&Path) -> io::Result<File>,
    before_create: impl Replacing,
    link: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let beside = temp_path(path)?;
    // `refused`: why the folder takes no temporary file (it is in the system's folder then).
    let (tmp, mut f, refused) = match create(&beside) {
        Ok(f) => (beside, f, None),
        // A folder that isn't there, a full volume: nothing can be created there.
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded) => return Err(e),
        Err(e) => {
            let Some(tmp) = beside.file_name().map(|n| std::env::temp_dir().join(n)) else { return Err(e) };
            let Ok(f) = create_private(&tmp) else { return Err(e) };
            (tmp, f, Some(e))
        }
    };
    // Cleanup looks only beside `path`.
    let marked = refused.is_none().then(|| mark_unfinished(&tmp, create_private));
    let filled = fill(&mut f).and_then(|()| sync_file(&f)).and_then(|()| not_cancelled());
    drop(f);
    let unmarked = unmark_filled(filled, marked, &tmp, |file| std::fs::remove_file(file));
    let placed = unmarked.and_then(|()| before_create.check()).and_then(|()| match refused {
        Some(refused) => match create_held(path) {
            Ok(to) => copy_to_new(&tmp, path, to, &before_create),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(mark_name_taken(e)),
            Err(_) => Err(refused),
        },
        None => match link(&tmp, path) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => rename_new(&tmp, path, &before_create),
            linked => linked.map_err(mark_name_taken),
        },
    });
    // Best effort: the temporary file is all there is to clean up.
    let _ = std::fs::remove_file(&tmp);
    placed.and_then(|()| sync_written_parent(path))
}

fn sync_written_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        sync_parent(path).map_err(|error| io::Error::new(error.kind(), WrittenError { path: path.to_path_buf(), error }))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// This function flushes the directory containing `path` with `fsync`.
/// It returns errors from opening or flushing the directory when they come within two seconds.
/// A directory that has not answered by then is `Ok`, as is every further call for it until a flush
/// of it answers: the files in it are whole, but a power failure or system crash can still undo a
/// rename or creation that the directory has not stored, and an error that comes later is not reported.
/// [`crate::noting_unflushed`] tells which writes returned before their directory was known to be
/// flushed, and when it has been flushed since.
/// Where the system starts no thread for the flush, this waits for as long as the flush takes.
#[cfg(unix)]
pub fn sync_parent(path: &Path) -> io::Result<()> {
    flush_parent(path, FLUSH_WAIT).map(drop)
}

/// This function flushes the directory of the file at `path`, or of the file a symbolic link there
/// names, as [`sync_parent`] does. It returns `true` when that directory is known to be flushed and
/// `false` when it has not answered in time.
#[cfg(unix)]
pub fn parent_flushed(path: &Path) -> io::Result<bool> {
    flush_target_parent(path, FLUSH_WAIT)
}

/// Writes flush no directory here, so there is none to wait for.
#[cfg(not(unix))]
pub fn parent_flushed(_: &Path) -> io::Result<bool> {
    Ok(true)
}

/// This function starts the flush of [`parent_flushed`] and does not wait for its answer: it returns
/// `false` unless the directory has answered already. [`crate::noting_unflushed`] tells when it has.
/// Where the system starts no thread for the flush, this waits for as long as the flush takes.
#[cfg(unix)]
pub fn start_parent_flush(path: &Path) -> io::Result<bool> {
    flush_target_parent(path, std::time::Duration::ZERO)
}

/// Writes flush no directory here, so there is none to flush.
#[cfg(not(unix))]
pub fn start_parent_flush(_: &Path) -> io::Result<bool> {
    Ok(true)
}

/// [`flush_parent`] for the file at `path`, or for the one that a symbolic link there names.
#[cfg(unix)]
fn flush_target_parent(path: &Path, wait: std::time::Duration) -> io::Result<bool> {
    flush_parent(&resolve_link(path).inspect_err(note_without_flush)?.target, wait)
}

/// [`sync_parent`], which waits `wait` at most: `true` when the directory is known to be flushed.
#[cfg(unix)]
fn flush_parent(path: &Path, wait: std::time::Duration) -> io::Result<bool> {
    #[cfg(test)]
    if DIRECTORY_SYNC_FAILS.with(std::cell::Cell::get) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "directory flush failed"));
    }
    let folder = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).to_path_buf();
    // Looked up by its path only, as the write into it just did: opening it is what may not answer.
    // A relative path is not made absolute here: on macOS, `getcwd` opens the working directory.
    let id = (&std::fs::metadata(&folder).inspect_err(note_without_flush)?).into();
    flush_folder(id, wait, move || File::open(&folder))
}

/// `Err` wrapping [`vectorcraft_doc::cancel::Cancelled`] when the work running on this thread has
/// been canceled: the last check before a written temporary file is put in place.
fn not_cancelled() -> io::Result<()> {
    vectorcraft_doc::cancel::check().map_err(io::Error::other)
}

/// Create `path` (never replacing anything) by renaming the file `from` to it. Where the system or the
/// volume has no rename that keeps a file already there, the content is copied into a new file. Runs the
/// check of `before_create` before the rename and before the copy.
fn rename_new(from: &Path, path: &Path, before_create: &impl Replacing) -> io::Result<()> {
    before_create.check()?;
    match rename_no_replace(from, path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
            before_create.check()?;
            copy_to_new(from, path, create_held(path).map_err(mark_name_taken)?, before_create)
        }
        renamed => renamed.map_err(mark_name_taken),
    }
}

/// Rename `from` to `to` in one step that fails with `AlreadyExists` when anything is at `to`, a
/// link included: `renameat2` with `RENAME_NOREPLACE` on Linux, `renameatx_np` with `RENAME_EXCL` on
/// Apple platforms, `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING` on Windows. Any other error
/// moves nothing: the volume has no such rename, for one.
#[cfg(unix)]
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    rename_no_replace_at(rustix::fs::CWD, from, to)
}

/// Rename `from` to `to` in one step that fails with `AlreadyExists` when anything is at `to`, a
/// link included: `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING` on Windows, and an error on a
/// system without such a rename. Any other error moves nothing.
#[cfg(not(unix))]
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    before_rename()?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        // `MoveFileExW` would take a name to end at a NUL in it.
        if [from, to].iter().any(|path| path.as_os_str().encode_wide().any(|unit| unit == 0)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let from_verbatim = verbatim_if_long(from);
        let to_verbatim = verbatim_if_long(to);
        tempfile::TempPath::try_from_path(from_verbatim.as_deref().unwrap_or(from))?.persist_noclobber(to_verbatim.as_deref().unwrap_or(to)).map_err(
            |mut e| {
                // `from` stays: its content can still be copied.
                e.path.disable_cleanup(true);
                e.error
            },
        )
    }
    #[cfg(not(windows))]
    {
        let _ = (from, to);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Supplies a verbatim path for names that reach the limit of the raw Windows rename.
#[cfg(windows)]
pub(crate) fn verbatim_if_long(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt as _;

    const MAX_PATH: usize = 260;
    if matches!(path.components().next(), Some(std::path::Component::Prefix(prefix)) if prefix.kind().is_verbatim())
        || path.as_os_str().encode_wide().last().and_then(|unit| char::from_u32(u32::from(unit))).is_some_and(std::path::is_separator)
    {
        return None;
    }
    // Normalize the name before passing it to a verbatim path, which bypasses normalization.
    let absolute = std::path::absolute(path).ok()?;
    if absolute.as_os_str().encode_wide().count() < MAX_PATH {
        return None;
    }
    Some(std::fs::canonicalize(absolute.parent()?).ok()?.join(absolute.file_name()?))
}

/// [`rename_no_replace`] for two names in the open folder `dir`.
#[cfg(unix)]
fn rename_no_replace_at(dir: std::os::fd::BorrowedFd<'_>, from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    before_rename()?;
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        rustix::fs::renameat_with(dir, from, dir, to, rustix::fs::RenameFlags::NOREPLACE).map_err(io::Error::from)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    {
        let _ = (dir, from, to);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Tests: runs what [`BEFORE_RENAME`] holds, then refuses the rename under [`RENAME_REFUSED`].
#[cfg(test)]
fn before_rename() -> io::Result<()> {
    if let Some(hook) = BEFORE_RENAME.with(|h| h.borrow_mut().take()) {
        hook();
    }
    if RENAME_REFUSED.with(std::cell::Cell::get) { Err(io::ErrorKind::Unsupported.into()) } else { Ok(()) }
}

/// [`create_new`] for a file that [`copy_to_new`] fills. On Windows no other program can write,
/// rename or delete it while it is open.
fn create_held(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ);
    options.open(path)
}

/// Other programs may read a file opened with this, and not write, rename or delete it.
#[cfg(windows)]
const FILE_SHARE_READ: u32 = 1;

/// Copy the content of the file `from` into `to`, the new file created at `path`, which `before_create`
/// gets first ([`Replacing::created`]); a failed copy removes it again. A file that another program wrote
/// to, or put at `path` instead, stays and is reported as `AlreadyExists`.
fn copy_to_new(from: &Path, path: &Path, mut to: File, before_create: &impl Replacing) -> io::Result<()> {
    if file_len(&to).is_some_and(|len| len > 0) || !names_file(path, &to)? {
        return Err(mark_name_taken(io::ErrorKind::AlreadyExists.into()));
    }
    #[cfg(all(test, unix))]
    if let Some(hook) = BEFORE_COPY.with(|h| h.borrow_mut().take()) {
        hook();
    }
    before_create.created(&to);
    let copied = File::open(from).and_then(|mut f| io::copy(&mut f, &mut to)).and_then(|_| sync_file(&to));
    let ours = names_file(path, &to);
    if let Err(e) = copied {
        if !matches!(ours, Ok(true)) {
            return Err(e);
        }
        #[cfg(unix)]
        {
            let Ok(aside) = temp_path(path) else { return Err(e) };
            return Err(remove_incomplete(e, rustix::fs::CWD, (path, &aside), &to, &Path::to_path_buf));
        }
        #[cfg(not(unix))]
        {
            // The name stays on this file until it is closed, and Windows removes no open one.
            drop(to);
            // Best effort: the part copied is all there is to clean up.
            let _ = std::fs::remove_file(path);
            return Err(e);
        }
    }
    if ours? { Ok(()) } else { Err(mark_name_taken(io::ErrorKind::AlreadyExists.into())) }
}

/// Remove the incomplete file that `to` is open on from `name` in the folder `dir`, after the copy into
/// it failed with `error`, and give the error to report. No system call removes a name only while it is
/// a given file, so the file at `name` is first moved into `aside`, a folder made here that only this
/// user can open, and removed there only when it is the one `to` is open on. No name outside that folder
/// is taken by the move, so it replaces no file of another program, also on a volume that has no rename
/// that replaces nothing. A file that another program put at `name` meanwhile is moved back. When it
/// can't be, it stays in `aside`, and the error says so, with the path that `shown` gives. It also says
/// where an incomplete file is that can't be moved or removed, or that can't be told from another
/// program's.
#[cfg(unix)]
fn remove_incomplete(
    error: io::Error,
    dir: std::os::fd::BorrowedFd<'_>,
    (name, aside): (&Path, &Path),
    to: &File,
    shown: &dyn Fn(&Path) -> PathBuf,
) -> io::Error {
    use rustix::fs::{AtFlags, Mode, OFlags};
    #[cfg(test)]
    if let Some(hook) = BEFORE_REMOVE.with(|h| h.borrow_mut().take()) {
        hook();
    }
    let noted = |note: String| io::Error::new(error.kind(), RecoveryError(format!("{error} ({note})")));
    let left_at = |file: &Path| noted(format!("an incomplete file may be left at {}", shown(file).display()));
    let Some(file_name) = name.file_name() else { return left_at(name) };
    if rustix::fs::mkdirat(dir, aside, Mode::RWXU).is_err() {
        return left_at(name);
    }
    // Best effort: the folder is empty when this is called.
    let remove_folder = || {
        let _ = rustix::fs::unlinkat(dir, aside, AtFlags::REMOVEDIR);
    };
    #[cfg(test)]
    if let Some(hook) = BEFORE_MOVE_ASIDE.with(|h| h.borrow_mut().take()) {
        hook();
    }
    let held = aside.join(file_name);
    // An empty file there makes the move refuse a folder that another program put at `name`.
    let empty = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    if rustix::fs::openat(dir, &held, empty, Mode::RUSR | Mode::WUSR).is_err() {
        remove_folder();
        return left_at(name);
    }
    if let Err(e) = rustix::fs::renameat(dir, name, dir, &held) {
        // Best effort, as for the folder.
        let _ = rustix::fs::unlinkat(dir, &held, AtFlags::empty());
        remove_folder();
        // Nothing is at `name` when another program moved or removed it.
        return if e == rustix::io::Errno::NOENT { error } else { left_at(name) };
    }
    let moved = rustix::fs::statat(dir, &held, AtFlags::SYMLINK_NOFOLLOW);
    #[cfg(test)]
    let moved = if STAT_REFUSED.with(std::cell::Cell::get) { Err(rustix::io::Errno::IO) } else { moved };
    // Without both, whose file it is stays unknown: it is neither removed nor moved back.
    let (Ok(moved), Ok(ours)) = (moved, rustix::fs::fstat(to)) else { return left_at(&held) };
    if (moved.st_dev, moved.st_ino) == (ours.st_dev, ours.st_ino) {
        if rustix::fs::unlinkat(dir, &held, AtFlags::empty()).is_err() {
            return left_at(&held);
        }
        remove_folder();
        return error;
    }
    match rename_no_replace_at(dir, &held, name) {
        Ok(()) => {
            remove_folder();
            error
        }
        Err(_) => noted(format!("the file that another program put at {} is now {}", shown(name).display(), shown(&held).display())),
    }
}

/// Whether the file at `path` itself (not one a link there leads to) is the open `file`. Always
/// `true` off Unix, where [`create_held`] keeps the name on its file.
fn names_file(path: &Path, file: &File) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (named, open) = (std::fs::symlink_metadata(path)?, file.metadata()?);
        Ok((named.dev(), named.ino()) == (open.dev(), open.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, file);
        Ok(true)
    }
}

/// Flush `file` to stable storage (`sync_all`). On Apple platforms that is a full flush
/// (`F_FULLFSYNC`); where the volume refuses it with `ENOTSUP` (SMB shares) or `ENOTTY` (virtiofs
/// shares, #1620) this falls back to a plain `fsync`. Any other error, and a failed `fsync`, is
/// returned as it is.
pub fn sync_file(file: &File) -> io::Result<()> {
    match full_sync(file) {
        Err(e) if full_flush_unsupported(&e) => plain_fsync(file),
        r => r,
    }
}

/// Whether `e` is a volume refusing a full flush. Never off Apple platforms: there `sync_all` is
/// already a plain `fsync`. Checked by its code because std maps `ENOTSUP` and `ENOTTY` to
/// `Uncategorized`.
fn full_flush_unsupported(e: &io::Error) -> bool {
    cfg!(target_vendor = "apple") && matches!(e.raw_os_error(), Some(ENOTSUP | ENOTTY))
}

#[cfg(target_vendor = "apple")]
fn plain_fsync(file: &File) -> io::Result<()> {
    #[cfg(test)]
    {
        PLAIN_FSYNCS.with(|c| c.set(c.get() + 1));
        if let Some(errno) = PLAIN_FSYNC_FAILS.with(std::cell::Cell::get) {
            return Err(io::Error::from_raw_os_error(errno));
        }
    }
    rustix::fs::fsync(file).map_err(io::Error::from)
}

#[cfg(not(target_vendor = "apple"))]
fn plain_fsync(file: &File) -> io::Result<()> {
    file.sync_all()
}

fn full_sync(file: &File) -> io::Result<()> {
    #[cfg(test)]
    {
        if REFUSE_FULL_SYNC.with(std::cell::Cell::get) {
            return Err(io::Error::from_raw_os_error(ENOTSUP));
        }
        match FLUSHES_LEFT.with(std::cell::Cell::get) {
            Some(0) => return Err(io::Error::other("the connection was lost")),
            Some(n) => FLUSHES_LEFT.with(|c| c.set(Some(n - 1))),
            None => {}
        }
    }
    file.sync_all()
}

/// What macOS answers when a volume can't make a full flush (SMB shares).
#[cfg(target_vendor = "apple")]
const ENOTSUP: i32 = 45;
#[cfg(not(target_vendor = "apple"))]
const ENOTSUP: i32 = 95;
/// What macOS answers when a virtiofs share (a folder shared into a VM) is asked for a full flush.
/// The same number on every Unix.
const ENOTTY: i32 = 25;

#[cfg(test)]
thread_local! {
    #[cfg(unix)]
    static DIRECTORY_SYNC_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: every full flush on this thread fails as on an SMB share mounted by macOS.
    static REFUSE_FULL_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: the plain `fsync` fallback fails too, with this OS error.
    static PLAIN_FSYNC_FAILS: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
    /// Tests: after this many more flushes on this thread, every flush fails.
    static FLUSHES_LEFT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// Tests: how many plain `fsync` fallbacks were made on this thread.
    static PLAIN_FSYNCS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Tests: force exclusive creation through the copy fallback.
    #[cfg(unix)]
    static LINK_REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: the folder refuses [`write_atomic_checked`]'s rename, and the volume has no rename that
    /// replaces nothing ([`rename_no_replace`]).
    static RENAME_REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: run once after the caller of [`write_atomic_staged`] has looked at the file it replaces.
    static BEFORE_STAGING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: run once right before a new file is renamed to its name.
    static BEFORE_RENAME: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: run once right before [`write_atomic_checked`] opens its target for writing.
    #[cfg(unix)]
    static BEFORE_TARGET_OPEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: run once after opening the temporary file in the system's folder to copy it into a new file.
    #[cfg(unix)]
    static AFTER_SYSTEM_TEMP_OPEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: run once right before the content is copied into a new file.
    #[cfg(unix)]
    static BEFORE_COPY: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: run once right before the incomplete file of a failed copy is moved aside.
    #[cfg(unix)]
    static BEFORE_REMOVE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: run once when the other name is held, right before the incomplete file is moved there.
    #[cfg(unix)]
    static BEFORE_MOVE_ASIDE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: the file moved aside can't be looked at.
    #[cfg(unix)]
    static STAT_REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The file a write to a path goes to.
struct Resolved {
    target: PathBuf,
    /// Where the path is a link: the name it gave the file ([`linked_name`]), when that could be read.
    named: Option<PathBuf>,
}

/// A symbolic link keeps pointing at its file: write the file it names.
fn resolve_link(path: &Path) -> io::Result<Resolved> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            let named = linked_name(path).ok();
            Ok(Resolved { target: std::fs::canonicalize(path)?, named })
        }
        _ => Ok(Resolved { target: path.to_path_buf(), named: None }),
    }
}

/// The file that the link at `path` leads to, in its folder's real path and by the name the last link
/// gives it. The file itself may be missing.
fn linked_name(path: &Path) -> io::Result<PathBuf> {
    // Linux follows at most 40 links too.
    const MAX_LINKS: usize = 40;
    let folder = |p: &Path| p.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).to_path_buf();
    let mut at = path.to_path_buf();
    for _ in 0..=MAX_LINKS {
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => at = folder(&at).join(std::fs::read_link(&at)?),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {
                let name = at.file_name().ok_or(io::ErrorKind::InvalidInput)?;
                return Ok(std::fs::canonicalize(folder(&at))?.join(name));
            }
        }
    }
    Err(io::Error::other(format!("{}: too many links", path.display())))
}

/// Fails when `path` was a link to the file of `began` as the write began ([`resolve_link`]) and leads
/// elsewhere now: the content would go to a file that `path` no longer names. A file removed meanwhile
/// is made again only while the link still names it.
fn still_leads_to(path: &Path, began: &Resolved) -> io::Result<()> {
    let Resolved { target, named } = began;
    if path == target {
        return Ok(());
    }
    let same = match std::fs::canonicalize(path) {
        Ok(now) => now == *target,
        Err(e) => e.kind() == io::ErrorKind::NotFound && !target.exists() && named.is_some() && linked_name(path).ok() == *named,
    };
    if same { Ok(()) } else { Err(io::Error::other("the link changed while the file was written, so nothing was replaced")) }
}

/// A fresh hidden name beside `target` (the same folder, so the rename stays on one volume).
/// A `w` and the host hash follow the counter so cleanup can identify this computer's saves.
pub(crate) fn temp_path(target: &Path) -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if target.file_name().is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{}: not a file path", target.display())));
    }
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = temp_stem(target).unwrap_or_else(|| SHORT_STEM.to_owned());
    Ok(target.with_file_name(format!(".{name}.{}-{n}w{}.tmp", std::process::id(), host_hash())))
}

/// What [`temp_path`] writes for the name of a file whose own name is too long.
const SHORT_STEM: &str = "vectorcraft";

/// The part of [`temp_path`]'s name that says which file it is for. `None` for a file whose name leaves
/// no room for the process ID, counter, and host hash, and for the name that stands for all of those.
pub(crate) fn temp_stem(target: &Path) -> Option<String> {
    let name = target.file_name()?.to_string_lossy();
    (name.len() <= 180 && name != SHORT_STEM).then(|| name.into_owned())
}

/// The file that a save of `path` writes, including the name a dangling link gives it.
pub(crate) fn file_there(path: &Path) -> io::Result<PathBuf> {
    resolve_link(path).map(|resolved| resolved.target).or_else(|_| linked_name(path))
}

/// The replacement keeps the replaced file's permissions, group and (Linux) access ACL: the same
/// mode bits mean other people when the group differs, and an ACL can narrow who reads the file.
/// When the group or the ACL can't be kept, the replacement is readable by its owner alone rather
/// than by people the old file didn't let in. (Unix; `windows_replace.rs` has the Windows version.)
/// `tmp` is the file that is about to replace `target`.
#[cfg(unix)]
pub fn keep_permissions(target: &Path, tmp: &Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // A new file: the default permissions.
    let Ok(m) = std::fs::metadata(target) else { return Ok(()) };
    let mut mode = m.permissions().mode();
    let kept_group = std::fs::metadata(tmp).is_ok_and(|t| t.gid() == m.gid()) || std::os::unix::fs::chown(tmp, None, Some(m.gid())).is_ok();
    if !kept_group || !keep_acl(target, tmp) {
        mode &= !0o077;
    }
    // After the ACL: the mode's group bits are its mask, kept as they were.
    std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(mode))
}

/// Give `tmp` the access ACL of `target`; `true` when it has none (or its volume keeps none).
#[cfg(target_os = "linux")]
fn keep_acl(target: &Path, tmp: &Path) -> bool {
    use rustix::io::Errno;
    const ACL: &str = "system.posix_acl_access";
    let mut buf = vec![0u8; 64 << 10];
    match rustix::fs::getxattr(target, ACL, &mut buf[..]) {
        Ok(n) => buf.get(..n).is_some_and(|acl| rustix::fs::setxattr(tmp, ACL, acl, rustix::fs::XattrFlags::empty()).is_ok()),
        // None to keep: drop the one `tmp` may have inherited from the folder's default ACL, which
        // the old file's group bits (its mask) would otherwise open to the people it names.
        Err(e) if e == Errno::NODATA => match rustix::fs::removexattr(tmp, ACL) {
            Ok(()) => true,
            Err(e) => e == Errno::NODATA || e == Errno::NOTSUP,
        },
        Err(e) => e == Errno::NOTSUP,
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn keep_acl(_: &Path, _: &Path) -> bool {
    true
}

/// No permissions to keep on other systems (see the Unix version).
#[cfg(not(any(unix, windows)))]
pub fn keep_permissions(_: &Path, _: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Volumes that accept a no-replace rename need only the staging flush. Where the volume or
    /// platform refuses that rename, the copy needs a second flush. Probe without the writer's wrapper.
    fn flushes_without_links(folder: &Path) -> u32 {
        let to = folder.join("rename-probe-target");
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        let renamed = {
            let from = folder.join("rename-probe-source");
            File::create(&from).unwrap();
            let result = rustix::fs::renameat_with(rustix::fs::CWD, &from, rustix::fs::CWD, &to, rustix::fs::RenameFlags::NOREPLACE);
            std::fs::remove_file(if result.is_ok() { &to } else { &from }).unwrap();
            result.map_err(io::Error::from)
        };
        #[cfg(windows)]
        let renamed = {
            let result = tempfile::NamedTempFile::new_in(folder).unwrap().into_temp_path().persist_noclobber(&to);
            if result.is_ok() {
                std::fs::remove_file(&to).unwrap();
            }
            result.map_err(|e| e.error)
        };
        #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple", windows)))]
        let renamed = Err(io::Error::from(io::ErrorKind::Unsupported));
        match renamed {
            Ok(()) => 1,
            Err(error) => {
                eprintln!("{} uses the copy fallback: {error}", to.display());
                2
            }
        }
    }

    #[test]
    fn a_temporary_name_includes_the_host_hash() {
        let path = temp_path(Path::new("doc.vectorcraft")).unwrap();
        let name = path.file_name().unwrap().to_str().unwrap();
        let prefix = format!(".doc.vectorcraft.{}-", std::process::id());
        let suffix = format!("w{}.tmp", host_hash());
        let counter = name.strip_prefix(&prefix).unwrap().strip_suffix(&suffix).unwrap();
        let counter = counter.parse::<u64>().expect("the counter between the process and the host is a number");
        assert_eq!(name, format!("{prefix}{counter}{suffix}"));
    }

    #[test]
    fn staging_supports_maximum_length_destination_names() {
        let dir = vectorcraft_testkit::TempDir::new("long-write-name");
        let path = dir.join(format!("{}.ase", "a".repeat(251)));
        write_new_with(&path, |f| f.write_all(b"library")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"library");
        assert_eq!(write_new_with(&path, |f| f.write_all(b"replacement")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"library");
        std::fs::remove_file(&path).unwrap();
        assert!(write_new_with(&path, |_| Err(io::Error::other("fill refused"))).unwrap_err().to_string().contains("fill refused"));
        assert!(!path.exists());
        #[cfg(unix)]
        {
            write_new_checked(&path, |f| f.write_all(b"checked"), |_| Ok(())).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"checked");
        }
    }

    #[test]
    fn readonly_classification_uses_the_terminal_kind_and_excludes_recovery() {
        for (kind, expected) in [
            (io::ErrorKind::PermissionDenied, true),
            (io::ErrorKind::ReadOnlyFilesystem, true),
            (io::ErrorKind::StorageFull, false),
            (io::ErrorKind::QuotaExceeded, false),
            (io::ErrorKind::NotFound, false),
            (io::ErrorKind::Other, false),
        ] {
            assert_eq!(read_only_location(&io::Error::new(kind, "injected")), expected, "{kind:?}");
            let recovery = io::Error::new(kind, RecoveryError("the new content is kept in a.tmp".into()));
            assert!(!read_only_location(&recovery), "recovery: {kind:?}");
            assert_eq!(recovery.kind(), kind);
            assert_eq!(recovery.to_string(), "the new content is kept in a.tmp");
            let overwritten = io::Error::new(kind, OverwriteError("the new content is kept in a.tmp".into()));
            assert!(!read_only_location(&overwritten), "cut short: {kind:?}");
            assert_eq!((overwritten.kind(), overwritten.to_string()), (kind, "the new content is kept in a.tmp".to_string()));
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vc-atomic-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A replaced file that had no access ACL gets none from the folder's default ACL, whose named
    /// users the old file's group bits would let in. The default ACL is set through its extended
    /// attribute, so the test runs where the `acl` tools are not installed. (Skipped on a file system
    /// without ACLs.)
    #[cfg(target_os = "linux")]
    #[test]
    fn a_replacement_takes_no_inherited_acl_the_old_file_lacked() {
        let d = dir("acl");
        let f = d.join("doc.vectorcraft");
        std::fs::write(&f, b"old").unwrap();
        if !set_default_acl_for_nobody(&d) {
            let _ = std::fs::remove_dir_all(&d);
            eprintln!("skipped: the file system has no ACLs");
            return;
        }
        write_atomic(&f, b"new").unwrap();
        let mut buf = vec![0u8; 4096];
        assert_eq!(rustix::fs::getxattr(&f, "system.posix_acl_access", &mut buf[..]), Err(rustix::io::Errno::NODATA));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Give folder `d` the default ACL `u::rw-,u:nobody:rw-,g::r--,m::rw-,o::r--`, written as the
    /// kernel's `system.posix_acl_default` attribute (version 2, then tag, permissions and id per entry).
    #[cfg(target_os = "linux")]
    /// `false` when the folder's file system keeps no ACLs.
    fn set_default_acl_for_nobody(d: &Path) -> bool {
        const NO_ID: u32 = u32::MAX;
        let mut acl = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in [(0x01u16, 6u16, NO_ID), (0x02, 6, 65534), (0x04, 4, NO_ID), (0x10, 6, NO_ID), (0x20, 4, NO_ID)] {
            acl.extend(tag.to_le_bytes());
            acl.extend(perm.to_le_bytes());
            acl.extend(id.to_le_bytes());
        }
        match rustix::fs::setxattr(d, "system.posix_acl_default", &acl, rustix::fs::XattrFlags::empty()) {
            Ok(()) => {}
            Err(e) if e == rustix::io::Errno::NOTSUP => return false,
            Err(e) => panic!("setting the default ACL: {e}"),
        }
        let mut buf = vec![0u8; 4096];
        let probe = d.join("probe");
        std::fs::write(&probe, b"").unwrap();
        assert!(rustix::fs::getxattr(&probe, "system.posix_acl_access", &mut buf[..]).is_ok(), "a new file takes the default ACL");
        std::fs::remove_file(&probe).unwrap();
        true
    }

    /// A folder `root/inside` and a folder `outside` beside `root`, by their real paths, and a check
    /// that allows paths under `root` only.
    #[cfg(unix)]
    fn checked_folders(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let d = std::fs::canonicalize(dir(name)).unwrap();
        let (root, outside) = (d.join("root"), d.join("outside"));
        std::fs::create_dir_all(root.join("inside")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        (d, root, outside)
    }

    /// Whether this system says where an open folder is now: macOS always, Linux and Android through
    /// `/proc/self/fd`, which a chroot may lack. Decided without `folder_now`.
    #[cfg(unix)]
    fn reports_open_folder_paths() -> bool {
        if cfg!(target_vendor = "apple") {
            return true;
        }
        cfg!(any(target_os = "linux", target_os = "android")) && Path::new("/proc/self/fd").is_dir()
    }

    #[cfg(unix)]
    fn under(root: &Path) -> impl Fn(&Path) -> io::Result<()> + '_ {
        move |p: &Path| if p.starts_with(root) { Ok(()) } else { Err(io::Error::other(format!("{} is outside", p.display()))) }
    }

    #[cfg(unix)]
    #[test]
    fn checked_exclusive_creation_validates_the_opened_folder_before_filling() {
        let (d, root, outside) = checked_folders("checked-exclusive-before");
        std::fs::remove_dir(root.join("inside")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("inside")).unwrap();
        let filled = std::cell::Cell::new(false);
        let result = write_new_checked(
            &root.join("inside/doc.txt"),
            |_| {
                filled.set(true);
                Ok(())
            },
            under(&root),
        );
        assert!(result.is_err());
        assert!(!filled.get(), "the opened folder is validated before staging");
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn checked_exclusive_creation_keeps_collisions_and_cleans_failed_writes() {
        for fallback in [false, true] {
            let (d, root, outside) = checked_folders("checked-exclusive-collisions");
            let path = root.join("inside/doc.txt");
            LINK_REFUSED.with(|v| v.set(fallback));
            write_new_checked(&path, |f| f.write_all(b"new"), under(&root)).unwrap();
            let collision = write_new_checked(&path, |f| f.write_all(b"other"), under(&root));
            assert_eq!(collision.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
            std::fs::remove_file(&path).unwrap();
            let failed = write_new_checked(
                &path,
                |f| {
                    f.write_all(b"partial")?;
                    Err(io::Error::other("encoding failed"))
                },
                under(&root),
            );
            assert!(failed.is_err());
            assert!(!path.exists());
            let late = write_new_checked(
                &path,
                |f| {
                    std::fs::write(&path, b"arrived meanwhile")?;
                    f.write_all(b"other")
                },
                under(&root),
            );
            assert_eq!(late.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(&path).unwrap(), b"arrived meanwhile");
            std::fs::remove_file(&path).unwrap();
            if fallback {
                // Where the rename is refused too, the content is copied in.
                RENAME_REFUSED.with(|v| v.set(true));
                write_new_checked(&path, |f| f.write_all(b"copied"), under(&root)).unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), b"copied");
                std::fs::remove_file(&path).unwrap();
                FLUSHES_LEFT.with(|v| v.set(Some(1)));
                let failed_copy = write_new_checked(&path, |f| f.write_all(b"new"), under(&root));
                FLUSHES_LEFT.with(|v| v.set(None));
                RENAME_REFUSED.with(|v| v.set(false));
                assert!(failed_copy.is_err());
                assert!(!path.exists(), "a failed exclusive copy is removed");
                let flushes = flushes_without_links(&root.join("inside"));
                FLUSHES_LEFT.with(|v| v.set(Some(flushes)));
                let written = write_new_checked(&path, |f| f.write_all(b"new"), under(&root));
                FLUSHES_LEFT.with(|v| v.set(None));
                written.unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), b"new");
                std::fs::remove_file(&path).unwrap();
            }
            // A link appearing after validation is a collision too, including a dangling link.
            let collision = write_new_checked(
                &path,
                |f| {
                    std::os::unix::fs::symlink(outside.join("absent"), &path)?;
                    f.write_all(b"other")
                },
                under(&root),
            );
            LINK_REFUSED.with(|v| v.set(false));
            assert_eq!(collision.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
            assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
            assert!(leftovers(&root.join("inside"), "doc.txt").is_empty());
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn checked_exclusive_creation_refuses_moved_folders_and_uses_the_open_folder() {
        for fallback in [false, true] {
            for leave_root in [false, true] {
                let (d, root, outside) = checked_folders("checked-exclusive-move");
                let moved = if leave_root { outside.join("moved") } else { root.join("moved") };
                LINK_REFUSED.with(|v| v.set(fallback));
                let result = write_new_checked(
                    &root.join("inside/doc.txt"),
                    |f| {
                        f.write_all(b"new")?;
                        std::fs::rename(root.join("inside"), &moved)?;
                        std::os::unix::fs::symlink(&outside, root.join("inside"))
                    },
                    under(&root),
                );
                LINK_REFUSED.with(|v| v.set(false));
                if leave_root || !reports_open_folder_paths() {
                    assert!(result.is_err(), "{result:?}");
                    assert!(std::fs::read_dir(&moved).unwrap().next().is_none());
                } else {
                    result.unwrap();
                    assert_eq!(std::fs::read(moved.join("doc.txt")).unwrap(), b"new");
                }
                assert!(!outside.join("doc.txt").exists());
                std::fs::remove_dir_all(d).unwrap();
            }
        }
    }

    /// A folder on the path that is a link to a folder outside when the write starts fails the check
    /// made on the folder that is opened, and nothing is written outside.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_refuses_a_folder_replaced_before_it_is_opened() {
        let (d, root, outside) = checked_folders("checked-before");
        std::fs::remove_dir(root.join("inside")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("inside")).unwrap();
        let r = write_atomic_checked(&root.join("inside/doc.txt"), |f| f.write_all(b"new"), under(&root));
        assert!(r.as_ref().is_err_and(|e| e.to_string().contains("is outside")), "{r:?}");
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none(), "nothing is left outside");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A folder on the path replaced by a link to a folder outside after it is checked and opened
    /// does not redirect the write: the file goes into the folder that was opened.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_stays_in_the_folder_it_opened() {
        let (d, root, outside) = checked_folders("checked-after");
        let r = write_atomic_checked(
            &root.join("inside/doc.txt"),
            |f| {
                std::fs::rename(root.join("inside"), root.join("moved"))?;
                std::os::unix::fs::symlink(&outside, root.join("inside"))?;
                f.write_all(b"new")
            },
            under(&root),
        );
        if !reports_open_folder_paths() {
            assert!(r.as_ref().is_err_and(|e| e.to_string().contains("the folder moved")), "{r:?}");
            assert!(!outside.join("doc.txt").exists() && !root.join("moved/doc.txt").exists());
            assert!(std::fs::read_dir(root.join("moved")).unwrap().next().is_none());
            let _ = std::fs::remove_dir_all(d);
            return;
        }
        r.unwrap();
        assert!(!outside.join("doc.txt").exists(), "the write followed the replaced folder");
        assert_eq!(std::fs::read(root.join("moved/doc.txt")).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A folder moved out of the allowed root while the file is written receives nothing: the move is
    /// caught before the file is put in place, and the temporary file is removed.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_refuses_a_folder_moved_outside_while_it_fills() {
        let (d, root, outside) = checked_folders("checked-moved-out");
        let r = write_atomic_checked(
            &root.join("inside/doc.txt"),
            |f| {
                f.write_all(b"new")?;
                std::fs::rename(root.join("inside"), outside.join("inside"))
            },
            under(&root),
        );
        assert!(r.as_ref().is_err_and(|e| !read_only_location(e)), "{r:?}");
        let message = r.unwrap_err().to_string();
        assert!(message.contains(&root.join("inside/doc.txt").display().to_string()), "{message}");
        assert!(message.contains("the folder moved"), "{message}");
        assert!(!message.contains(&outside.display().to_string()), "{message}");
        assert!(std::fs::read_dir(outside.join("inside")).unwrap().next().is_none(), "nothing is left outside");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A link put at the file's name after the check is replaced by the file, not followed.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_replaces_a_link_put_at_its_name() {
        let (d, root, outside) = checked_folders("checked-link");
        std::fs::write(outside.join("other.txt"), b"keep").unwrap();
        let path = root.join("inside/doc.txt");
        let check = under(&root);
        write_atomic_checked(
            &path,
            |f| f.write_all(b"new"),
            |p| {
                check(p)?;
                std::os::unix::fs::symlink(outside.join("other.txt"), &path)
            },
        )
        .unwrap();
        assert_eq!(std::fs::read(outside.join("other.txt")).unwrap(), b"keep");
        assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A link, or a link it leads through, that comes to lead to another file or to none while the new
    /// content is written fails the write, and every file stays as it was. A file removed meanwhile that
    /// the link still names is made again.
    #[cfg(unix)]
    #[test]
    fn a_link_changed_while_its_file_is_written_replaces_no_file() {
        use std::os::unix::fs::symlink;

        for (checked, moved, to) in [("link.txt", "second.txt"), ("middle.txt", "second.txt"), ("middle.txt", "absent.txt")]
            .into_iter()
            .flat_map(|(moved, to)| [(false, moved, to), (true, moved, to)])
        {
            let case = format!("checked: {checked}, {moved} to {to}");
            let (d, root, _) = checked_folders("changed-link");
            let (link, first, second) = (root.join("link.txt"), root.join("first.txt"), root.join("second.txt"));
            let write = |fill: &dyn Fn(&mut File) -> io::Result<()>| {
                if checked { write_atomic_checked(&link, fill, under(&root)) } else { write_atomic_with(&link, fill) }
            };
            std::fs::write(&first, b"first").unwrap();
            std::fs::write(&second, b"second").unwrap();
            symlink("middle.txt", &link).unwrap();
            symlink("first.txt", root.join("middle.txt")).unwrap();
            write(&|f| {
                f.write_all(b"new")?;
                std::fs::remove_file(&first)
            })
            .unwrap();
            assert_eq!(std::fs::read(&first).unwrap(), b"new", "{case}");
            assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink(), "{case}");

            let r = write(&|f| {
                f.write_all(b"newer")?;
                std::fs::remove_file(root.join(moved))?;
                symlink(to, root.join(moved))
            });
            assert!(r.as_ref().is_err_and(|e| e.to_string().contains("the link changed")), "{case}: {r:?}");
            assert_eq!(std::fs::read(&first).unwrap(), b"new", "{case}");
            assert_eq!(std::fs::read(&second).unwrap(), b"second", "{case}");
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 5, "{case}: no other file is left");
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// A link that comes to lead to another file after the write looked at the file it replaces, and
    /// before the temporary file is made, fails the write and leaves both files as they were.
    #[cfg(unix)]
    #[test]
    fn a_link_changed_before_the_temporary_file_is_made_replaces_no_file() {
        use std::os::unix::fs::symlink;

        let (d, root, _) = checked_folders("changed-early-link");
        let (link, first, second) = (root.join("link.txt"), root.join("first.txt"), root.join("second.txt"));
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        symlink("first.txt", &link).unwrap();
        let moved = link.clone();
        BEFORE_STAGING.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                std::fs::remove_file(&moved).unwrap();
                symlink("second.txt", &moved).unwrap();
            }));
        });
        let r = write_atomic(&link, b"new");
        assert!(r.as_ref().is_err_and(|e| e.to_string().contains("the link changed")), "{r:?}");
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
        assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("second.txt"));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 4, "no other file is left");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A link whose file is removed, and which comes to name another missing file while the new content
    /// is written, fails the write and creates neither file. The link, a link it leads through and a
    /// link to the folder count alike, on every way the content reaches its place.
    #[cfg(unix)]
    #[test]
    fn a_link_changed_to_another_missing_file_creates_no_file() {
        use std::os::unix::fs::symlink;

        for way in ["plain", "checked", "staged in the system's folder", "refused rename"] {
            for (moved, to) in [("link.txt", "absent.txt"), ("middle.txt", "absent.txt"), ("shelf", "other")] {
                let case = format!("{way}, {moved} to {to}");
                let (d, root, _) = checked_folders("changed-missing-link");
                let (link, first) = (root.join("link.txt"), root.join("inside/first.txt"));
                std::fs::create_dir(root.join("other")).unwrap();
                std::fs::write(&first, b"first").unwrap();
                symlink("middle.txt", &link).unwrap();
                symlink("shelf/first.txt", root.join("middle.txt")).unwrap();
                symlink("inside", root.join("shelf")).unwrap();
                let redirect = || {
                    std::fs::remove_file(&first)?;
                    std::fs::remove_file(root.join(moved))?;
                    symlink(to, root.join(moved))
                };
                let fill = |f: &mut File| f.write_all(b"new").and_then(|()| redirect());
                let r = match way {
                    "plain" => write_atomic_with(&link, fill),
                    "checked" => write_atomic_checked(&link, fill, under(&root)),
                    "refused rename" => write_atomic_stepping(&link, |f| f.write_all(b"new"), create_new, |_, _| redirect().and_then(|()| denied())),
                    _ => write_atomic_stepping(&link, fill, |_| denied(), |_, _| Ok(())),
                };
                assert!(r.as_ref().is_err_and(|e| e.to_string().contains("the link changed")), "{case}: {r:?}");
                assert_eq!(std::fs::read_dir(root.join("inside")).unwrap().count(), 0, "{case}: the removed file stays removed");
                assert_eq!(std::fs::read_dir(root.join("other")).unwrap().count(), 0, "{case}: no file is made in the other folder");
                assert_eq!(std::fs::read_dir(&root).unwrap().count(), 5, "{case}: no other file is left");
                std::fs::remove_dir_all(d).unwrap();
            }
        }
    }

    /// Permissions taken away from the file while the new content is written stay taken away.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_keeps_permissions_changed_while_it_fills() {
        use std::os::unix::fs::PermissionsExt;
        let (d, root, _) = checked_folders("checked-mode");
        let path = root.join("inside/doc.txt");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let fill = |f: &mut File| {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            f.write_all(b"new")
        };
        write_atomic_checked(&path, fill, under(&root)).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A folder that changed between being opened and being looked up by its path is not reported
    /// as a read-only location.
    #[cfg(unix)]
    #[test]
    fn a_changed_folder_is_not_a_read_only_location() {
        let (d, root, outside) = checked_folders("checked-identity");
        let opened = open_folder(&root.join("inside")).unwrap();
        let e = opened_folder_path(&opened, &outside).unwrap_err();
        assert!(e.to_string().contains("the folder changed while it was opened"), "{e}");
        assert!(!read_only_location(&e), "{e:?}");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A caller learns of the destination itself when the content is copied into it, and not after a rename.
    #[test]
    fn a_copy_into_the_destination_gives_that_file_to_the_caller() {
        struct Notes<'a>(&'a std::cell::RefCell<Vec<std::fs::Metadata>>);

        impl Replacing for Notes<'_> {
            fn check(&self) -> io::Result<()> {
                Ok(())
            }

            fn copied(&self, destination: &File) {
                self.0.borrow_mut().push(destination.metadata().unwrap());
            }
        }

        let d = vectorcraft_testkit::TempDir::new("atomic-copied");
        let path = d.join("doc.txt");
        std::fs::write(&path, b"original").unwrap();
        for copies in [false, true] {
            if copies {
                refuse_next_rename();
            }
            let noted = std::cell::RefCell::default();
            write_atomic_with_check(&path, |f| f.write_all(b"ours"), Notes(&noted)).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"ours");
            let noted = noted.into_inner();
            assert_eq!(noted.iter().map(std::fs::Metadata::len).collect::<Vec<_>>(), if copies { vec![4] } else { vec![] });
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let there = std::fs::metadata(&path).unwrap().ino();
                assert_eq!(noted.first().map(MetadataExt::ino), copies.then_some(there));
            }
        }
    }

    /// Each writer that copies the content into the destination shows that open file to the caller after the last check,
    /// before anything in it changes. A refusal leaves the file that was there as it was.
    #[cfg(unix)]
    #[test]
    fn a_caller_gets_the_open_file_before_a_copy_into_it() {
        use std::os::unix::fs::MetadataExt as _;

        struct Asked<'a> {
            path: &'a Path,
            refuses: bool,
            calls: &'a std::cell::RefCell<Vec<String>>,
        }

        impl Asked<'_> {
            fn note(&self, call: &str, destination: &File) {
                assert_eq!(destination.metadata().unwrap().ino(), std::fs::metadata(self.path).unwrap().ino());
                self.calls.borrow_mut().push(format!("{call} “{}”", std::fs::read_to_string(self.path).unwrap()));
            }
        }

        impl Replacing for Asked<'_> {
            fn check(&self) -> io::Result<()> {
                self.calls.borrow_mut().push("check".into());
                Ok(())
            }

            fn writes_into(&self, destination: &File) -> io::Result<()> {
                self.note("into", destination);
                if self.refuses { Err(io::Error::other("refused")) } else { Ok(()) }
            }

            fn created(&self, destination: &File) {
                self.note("created", destination);
            }
        }

        type Writer = fn(&Path, &Path, Asked<'_>) -> io::Result<()>;
        let replace: Writer = |path, _, asked| {
            refuse_next_rename();
            write_atomic_with_check(path, |f| f.write_all(b"ours"), asked)
        };
        let replace_checked: Writer = |path, root, asked| write_atomic_checked_with(path, |f| f.write_all(b"ours"), under(root), asked);
        // Whether a file is there that the writer replaces.
        let writers: [(&str, bool, Writer); 6] = [
            ("a replacement", true, replace),
            ("a replacement of no file", false, replace),
            ("a checked replacement", true, replace_checked),
            ("a checked replacement of no file", false, replace_checked),
            ("a new file", false, |path, _, asked| {
                write_new_staged(path, |f| f.write_all(b"ours"), create_new, asked, |_, _| Err(io::ErrorKind::Unsupported.into()))
            }),
            ("a checked new file", false, |path, root, asked| write_new_checked_with(path, |f| f.write_all(b"ours"), under(root), asked)),
        ];
        for ((name, replaces, write), refuses) in writers.into_iter().flat_map(|writer| [(writer, false), (writer, true)]) {
            // A new file is not refused.
            if refuses && !replaces {
                continue;
            }
            let case = format!("{name}, refused: {refuses}");
            let (d, root, _) = checked_folders("copy-asked");
            let folder = root.join("inside");
            let path = folder.join("doc.txt");
            if replaces {
                std::fs::write(&path, b"original").unwrap();
            }
            LINK_REFUSED.set(true);
            RENAME_REFUSED.set(true);
            let calls = std::cell::RefCell::default();
            let written = write(&path, &root, Asked { path: &path, refuses, calls: &calls });
            LINK_REFUSED.set(false);
            RENAME_REFUSED.set(false);
            assert_eq!(written.map_err(|e| e.to_string()), if refuses { Err("refused".to_owned()) } else { Ok(()) }, "{case}");
            let calls = calls.into_inner();
            let opened = if replaces { "into “original”" } else { "created “”" };
            assert_eq!(calls[calls.len() - 2..], ["check", opened], "{case}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), if refuses { "original" } else { "ours" }, "{case}");
            assert_eq!(leftovers(&folder, "doc.txt"), [""; 0], "{case}");
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_replacement_check_runs_after_the_fallback_backup() {
        let (d, root, _) = checked_folders("checked-after-backup");
        let folder = root.join("inside");
        let path = folder.join("doc.txt");
        std::fs::write(&path, b"original").unwrap();
        let newer = path.clone();
        BEFORE_TARGET_OPEN.set(Some(Box::new(move || std::fs::write(newer, b"newer").unwrap())));
        RENAME_REFUSED.set(true);
        let result = write_atomic_checked_with(
            &path,
            |f| f.write_all(b"ours"),
            under(&root),
            || {
                if std::fs::read(&path)? == b"original" {
                    return Ok(());
                }
                assert!(leftovers(&folder, "doc.txt").iter().any(|name| name.ends_with(".old")));
                Err(io::Error::other("destination changed"))
            },
        );
        RENAME_REFUSED.set(false);
        assert_eq!(result.unwrap_err().to_string(), "destination changed");
        assert_eq!(std::fs::read(&path).unwrap(), b"newer");
        assert!(leftovers(&folder, "doc.txt").is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    /// Every writer marks its temporary file as unfinished while it is filled. Neither the mark nor the
    /// temporary file is there afterwards, also when the content can't be written.
    #[test]
    fn a_temporary_file_has_an_unfinished_mark_only_while_it_is_filled() {
        let d = dir("unfinished-mark");
        let seen = std::cell::RefCell::new(Vec::new());
        let fill = |f: &mut File| {
            for entry in std::fs::read_dir(&d)? {
                let mark = entry?.path();
                if mark.extension().is_some_and(|ext| ext == UNFINISHED_MARK) {
                    seen.borrow_mut().push((mark.with_extension("tmp").exists(), std::fs::read(&mark)?));
                }
            }
            f.write_all(b"new")
        };
        let fail = |f: &mut File| fill(f).and_then(|()| Err(io::Error::other("no more")));
        let (path, checked) = (d.join("doc.txt"), d.join("checked.txt"));
        write_new_with(&path, fill).unwrap();
        write_atomic_with(&path, fill).unwrap();
        write_new_checked(&checked, fill, |_| Ok(())).unwrap();
        write_atomic_checked(&checked, fill, |_| Ok(())).unwrap();
        let failed = [
            write_new_with(&d.join("none.txt"), fail),
            write_atomic_with(&path, fail),
            write_new_checked(&d.join("none.txt"), fail, |_| Ok(())),
            write_atomic_checked(&checked, fail, |_| Ok(())),
        ];
        assert_eq!(failed.map(|r| r.unwrap_err().to_string()), ["no more"; 4]);
        assert_eq!(seen.into_inner(), vec![(true, b"unfinished".to_vec()); 8]);
        let mut names: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["checked.txt", "doc.txt"]);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A mark that can't be removed is emptied through its open file, also when its name leads to another
    /// file by then. The mark of partial content stays while that content does.
    #[test]
    fn a_mark_that_cannot_be_removed_says_whether_the_content_is_whole() {
        let d = dir("unfinished-mark-emptied");
        let (tmp, moved) = (d.join("a.tmp"), d.join("moved"));
        let mark = tmp.with_extension(UNFINISHED_MARK);
        let denied = |_: &Path| -> io::Result<()> { Err(io::ErrorKind::PermissionDenied.into()) };
        let marked = mark_unfinished(&tmp, create_private);
        std::fs::rename(&mark, &moved).unwrap();
        std::fs::write(&mark, b"another file").unwrap();
        unmark_filled(Ok(()), Some(marked), &tmp, denied).unwrap();
        assert_eq!([&moved, &mark].map(|file| std::fs::read(file).unwrap()), [b"".to_vec(), b"another file".to_vec()]);
        // A mark that is not of this write is not emptied, so its content may not be used.
        let stays = unmark_filled(Ok(()), Some(mark_unfinished(&tmp, create_private)), &tmp, denied);
        assert_eq!(stays.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(&mark).unwrap(), b"another file");
        std::fs::remove_file(&mark).unwrap();

        let (marked, asked) = (mark_unfinished(&tmp, create_private), std::cell::RefCell::new(Vec::new()));
        let failed = unmark_filled(Err(io::Error::other("no more")), Some(marked), &tmp, |file| {
            asked.borrow_mut().push(file.to_path_buf());
            denied(file)
        });
        assert_eq!((failed.unwrap_err().to_string(), asked.into_inner()), ("no more".to_string(), vec![tmp]));
        assert_eq!(std::fs::read(&mark).unwrap(), b"unfinished");
        let _ = std::fs::remove_dir_all(d);
    }

    /// Where an earlier mark of the same name stays, a later save could take the whole content for an
    /// unfinished one, so nothing is put in place and no temporary file stays.
    #[cfg(unix)]
    #[test]
    fn a_write_whose_unfinished_mark_stays_puts_nothing_in_place() {
        let d = dir("unfinished-mark-stays");
        // A folder in the mark's place can't be removed as a file. Windows reports it as denied and not
        // as a name that is taken, so the test is for Unix.
        let create = |tmp: &Path| {
            std::fs::create_dir(tmp.with_extension(UNFINISHED_MARK))?;
            create_new(tmp)
        };
        let path = d.join("doc.txt");
        write_new_staged(&path, |f| f.write_all(b"new"), create, || Ok(()), |tmp, path| std::fs::hard_link(tmp, path)).unwrap_err();
        assert!(!path.exists());
        std::fs::write(&path, b"old").unwrap();
        write_atomic_stepping(&path, |f| f.write_all(b"new"), create, |tmp, path| std::fs::rename(tmp, path)).unwrap_err();
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        let files: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_file()).collect();
        assert_eq!(files, [path]);
        let _ = std::fs::remove_dir_all(d);
    }

    /// The folder of a write is gone from its path once the file is in place. The error tells that the file was
    /// written, and the write counts as one whose folder was not flushed.
    #[cfg(unix)]
    #[test]
    fn a_write_whose_folder_goes_before_the_flush_is_noted() {
        let d = dir("folder-goes-before-flush");
        let (folder, moved) = (d.join("folder"), d.join("moved"));
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("doc.txt");
        let rename = |tmp: &Path, path: &Path| std::fs::rename(tmp, path).and_then(|()| std::fs::rename(&folder, &moved));
        let (written, writes) = crate::noting_unflushed(|| write_atomic_stepping(&path, |f| f.write_all(b"new"), create_new, rename));
        assert!(put_in_place(&written.unwrap_err()));
        assert_eq!(std::fs::read(moved.join("doc.txt")).unwrap(), b"new");
        assert_eq!(writes.iter().map(crate::Unflushed::flushed).collect::<Vec<_>>(), [false]);
        let _ = std::fs::remove_dir_all(d);
    }

    /// The new content that a checked write can't rename to `.new` stays under its first name, which the
    /// error gives, and has a mark beside it that tells later saves to keep it.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_marks_the_kept_file_it_cannot_rename() {
        let (d, root, _) = checked_folders("checked-marked");
        let inside = root.join("inside");
        std::fs::write(inside.join("doc.txt"), b"original").unwrap();
        let mut tmp = PathBuf::new();
        let r = write_atomic_checked(
            &inside.join("doc.txt"),
            |f| {
                let files = std::fs::read_dir(&inside)?.map(|e| e.unwrap().path());
                tmp = files.into_iter().find(|p| p.extension().is_some_and(|x| x == "tmp")).unwrap();
                std::fs::write(tmp.with_extension("new"), b"another file")?;
                RENAME_REFUSED.with(|c| c.set(true));
                // The temporary file's flush and the copy of the old content work, the next doesn't.
                FLUSHES_LEFT.with(|c| c.set(Some(2)));
                f.write_all(b"new")
            },
            under(&root),
        );
        RENAME_REFUSED.with(|c| c.set(false));
        FLUSHES_LEFT.with(|c| c.set(None));
        let message = r.unwrap_err().to_string();
        assert!(message.contains(tmp.file_name().unwrap().to_str().unwrap()), "{message}");
        assert_eq!(std::fs::read(&tmp).unwrap(), b"new");
        assert_eq!(std::fs::read(tmp.with_extension("new")).unwrap(), b"another file");
        assert_eq!(std::fs::read(tmp.with_extension(KEPT_MARK)).unwrap(), b"");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A failed fallback names the recovery files in the folder's current location when available.
    /// A move is refused when the system cannot resolve the open folder's current path.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_names_the_kept_file_where_its_folder_moved() {
        let (d, root, _) = checked_folders("checked-moved");
        std::fs::write(root.join("inside/doc.txt"), b"original").unwrap();
        let r = write_atomic_checked(
            &root.join("inside/doc.txt"),
            |f| {
                std::fs::rename(root.join("inside"), root.join("moved"))?;
                RENAME_REFUSED.with(|c| c.set(true));
                // The temporary file's flush and the copy of the old content work, the next doesn't.
                FLUSHES_LEFT.with(|c| c.set(Some(2)));
                f.write_all(b"new")
            },
            under(&root),
        );
        RENAME_REFUSED.with(|c| c.set(false));
        FLUSHES_LEFT.with(|c| c.set(None));
        let message = r.unwrap_err().to_string();
        if !reports_open_folder_paths() {
            assert!(message.contains("the folder moved"), "{message}");
            assert_eq!(std::fs::read(root.join("moved/doc.txt")).unwrap(), b"original");
            assert_eq!(std::fs::read_dir(root.join("moved")).unwrap().count(), 1);
            let _ = std::fs::remove_dir_all(d);
            return;
        }
        let kept = |ext: &str| -> PathBuf {
            let found: Vec<_> = std::fs::read_dir(root.join("moved"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|x| x == ext))
                .collect();
            let [kept] = found.as_slice() else { panic!("one .{ext} file: {found:?}") };
            std::fs::canonicalize(kept).unwrap()
        };
        let (tmp, old) = (kept("new"), kept("old"));
        assert_eq!((std::fs::read(&tmp).unwrap(), std::fs::read(&old).unwrap()), (b"new".to_vec(), b"original".to_vec()));
        for file in [&tmp, &old] {
            let named = root.join("moved").join(file.file_name().unwrap());
            assert!(message.contains(&named.display().to_string()), "{} in {message}", named.display());
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// A refused rename onto a missing file that is no longer allowed at the final check does not
    /// create the file.
    #[test]
    fn a_refused_rename_does_not_create_a_missing_file_once_no_longer_allowed() {
        let d = dir("no-rename-missing-disallowed");
        let (path, tmp) = (d.join("doc.txt"), d.join("doc.tmp"));
        std::fs::write(&tmp, b"new").unwrap();
        let checks = std::cell::Cell::new(0);
        let check = || {
            checks.set(checks.get() + 1);
            if checks.get() == 1 { Ok(()) } else { Err(io::Error::other("moved outside")) }
        };
        let e = write_over(&tmp, &path, denied::<()>().unwrap_err(), &check, &|| Ok(())).unwrap_err();
        assert_eq!(checks.get(), 2);
        assert!(e.to_string().contains("moved outside"), "{e}");
        assert!(!path.exists(), "the refused write created {}", path.display());
        assert!(!tmp.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// A refused rename whose folder is no longer allowed by the time the file would be overwritten
    /// leaves the file as it was, and neither copy stays behind.
    #[test]
    fn a_refused_rename_does_not_overwrite_once_no_longer_allowed() {
        let d = dir("no-rename-disallowed");
        let (path, tmp, old) = (d.join("doc.txt"), d.join("doc.tmp"), d.join("doc.old"));
        std::fs::write(&path, b"original").unwrap();
        std::fs::write(&tmp, b"new").unwrap();
        let checks = std::cell::Cell::new(0);
        let over = Over {
            keep_tmp: &|| tmp.clone(),
            create_old: &|| create_private(&old),
            old: &|| old.clone(),
            remove_old: &|| {
                let _ = std::fs::remove_file(&old);
            },
            open_tmp: &|| File::open(&tmp),
            remove_tmp: &|| {
                let _ = std::fs::remove_file(&tmp);
            },
            open_target: &|write| if write { OpenOptions::new().write(true).open(&path) } else { File::open(&path) },
            create_target: &|| create_new(&path),
            synced: &|| Ok(()),
            still_allowed: &|| {
                checks.set(checks.get() + 1);
                if checks.get() == 1 {
                    Ok(())
                } else {
                    assert_eq!(std::fs::read(&old).unwrap(), b"original");
                    Err(io::Error::other("moved outside"))
                }
            },
        };
        let e = write_over_in(&over, denied::<()>().unwrap_err(), &|| Ok(())).unwrap_err();
        assert_eq!(checks.get(), 2);
        assert!(e.to_string().contains("moved outside"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert!(!tmp.exists() && !old.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// A backup failure after a folder moves outside removes the new content and reports the refusal.
    #[cfg(unix)]
    #[test]
    fn a_refused_rename_rechecks_authorization_after_a_backup_error() {
        let (d, root, outside) = checked_folders("no-rename-backup-moved");
        let inside = root.join("inside");
        let moved = outside.join("inside");
        let path = inside.join("doc.txt");
        std::fs::write(&path, b"original").unwrap();
        std::fs::write(inside.join("doc.tmp"), b"new").unwrap();
        let checks = std::cell::Cell::new(0);
        let over = Over {
            keep_tmp: &|| moved.join("doc.tmp"),
            create_old: &|| {
                std::fs::rename(&inside, &moved)?;
                Err(io::Error::other("backup failed"))
            },
            old: &|| moved.join("doc.old"),
            remove_old: &|| {},
            open_tmp: &|| File::open(inside.join("doc.tmp")),
            remove_tmp: &|| {
                let _ = std::fs::remove_file(moved.join("doc.tmp"));
            },
            open_target: &|write| if write { OpenOptions::new().write(true).open(&path) } else { File::open(&path) },
            create_target: &|| create_new(&path),
            synced: &|| Ok(()),
            still_allowed: &|| {
                checks.set(checks.get() + 1);
                if inside.exists() { Ok(()) } else { Err(io::Error::other("moved outside")) }
            },
        };
        let e = write_over_in(&over, denied::<()>().unwrap_err(), &|| Ok(())).unwrap_err();
        assert_eq!(checks.get(), 2);
        assert!(e.to_string().contains("moved outside"), "{e}");
        assert!(!e.to_string().contains(&outside.display().to_string()), "{e}");
        assert!(!e.get_ref().is_some_and(|e| e.is::<RecoveryError>()));
        assert_eq!(std::fs::read(moved.join("doc.txt")).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(&moved).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A refused fallback leaves a missing target absent when the final check fails.
    #[cfg(unix)]
    #[test]
    fn a_refused_rename_leaves_a_missing_target_absent_once_no_longer_allowed() {
        let d = dir("no-rename-disallowed-new");
        let (path, tmp, old) = (d.join("doc.txt"), d.join("doc.tmp"), d.join("doc.old"));
        std::fs::write(&tmp, b"new").unwrap();
        let checks = std::cell::Cell::new(0);
        let created = std::cell::Cell::new(false);
        let over = Over {
            keep_tmp: &|| tmp.clone(),
            create_old: &|| create_private(&old),
            old: &|| old.clone(),
            remove_old: &|| {
                let _ = std::fs::remove_file(&old);
            },
            open_tmp: &|| File::open(&tmp),
            remove_tmp: &|| {
                let _ = std::fs::remove_file(&tmp);
            },
            open_target: &|write| {
                if write { OpenOptions::new().write(true).open(&path) } else { File::open(&path) }
            },
            create_target: &|| {
                created.set(true);
                create_new(&path)
            },
            synced: &|| Ok(()),
            still_allowed: &|| {
                checks.set(checks.get() + 1);
                if checks.get() == 1 {
                    assert!(!path.exists());
                    Ok(())
                } else {
                    assert!(!created.get() && !path.exists());
                    Err(io::Error::other("moved outside"))
                }
            },
        };
        let e = write_over_in(&over, denied::<()>().unwrap_err(), &|| Ok(())).unwrap_err();
        assert_eq!(checks.get(), 2);
        assert!(e.to_string().contains("moved outside"), "{e}");
        assert!(!created.get());
        assert!(!path.exists());
        assert!(!tmp.exists() && !old.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// A checked fallback creates a missing target after authorization succeeds.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_creates_a_missing_target_when_the_rename_is_refused() {
        let (d, root, _) = checked_folders("checked-new-no-rename");
        let path = root.join("inside/doc.txt");
        RENAME_REFUSED.with(|c| c.set(true));
        let r = write_atomic_checked(&path, |f| f.write_all(b"new"), under(&root));
        RENAME_REFUSED.with(|c| c.set(false));
        r.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(root.join("inside")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A target removed after the write starts is not created again before the last check: when its
    /// folder has moved outside by then, nothing is left there.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_creates_no_target_removed_while_it_is_opened() {
        let (d, root, outside) = checked_folders("checked-removed-target");
        let path = root.join("inside/doc.txt");
        std::fs::write(&path, b"old").unwrap();
        let (inside, moved) = (root.join("inside"), outside.join("inside"));
        let (from, to) = (inside.clone(), moved.clone());
        BEFORE_TARGET_OPEN.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                std::fs::remove_file(from.join("doc.txt")).unwrap();
                std::fs::rename(&from, &to).unwrap();
            }))
        });
        RENAME_REFUSED.with(|c| c.set(true));
        let r = write_atomic_checked(&path, |f| f.write_all(b"new"), under(&root));
        RENAME_REFUSED.with(|c| c.set(false));
        BEFORE_TARGET_OPEN.with(|h| h.borrow_mut().take());
        assert!(r.is_err(), "{r:?}");
        assert!(!moved.join("doc.txt").exists(), "the removed target was created again");
        assert!(!inside.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// An existing regular file this process owns passes the check.
    #[cfg(unix)]
    #[test]
    fn protected_regular_allows_a_file_this_process_owns() {
        let d = std::fs::canonicalize(dir("protected-regular")).unwrap();
        std::fs::write(d.join("doc.txt"), b"old").unwrap();
        let folder: std::os::fd::OwnedFd = File::open(&d).unwrap().into();
        let file = OpenOptions::new().write(true).open(d.join("doc.txt")).unwrap();
        protected_regular(&folder, &file).unwrap();
        let _ = std::fs::remove_dir_all(d);
    }

    /// A FIFO at the name is not written into when the rename is refused: without a reader the
    /// write fails at once instead of waiting for one (without `O_NONBLOCK` this test does not
    /// return), and with a reader nothing reaches it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_checked_write_does_not_write_into_a_fifo_at_its_name() {
        use rustix::fs::{Mode, OFlags};
        use std::io::Read as _;
        let (d, root, _) = checked_folders("checked-fifo");
        let path = root.join("inside/doc.txt");
        rustix::fs::mknodat(rustix::fs::CWD, &path, rustix::fs::FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
        RENAME_REFUSED.with(|c| c.set(true));
        let alone = write_atomic_checked(&path, |f| f.write_all(b"new"), under(&root));
        let reader = File::from(rustix::fs::open(&path, OFlags::RDONLY | OFlags::NONBLOCK, Mode::empty()).unwrap());
        let read = write_atomic_checked(&path, |f| f.write_all(b"new"), under(&root));
        RENAME_REFUSED.with(|c| c.set(false));
        assert!(alone.is_err() && read.is_err(), "{alone:?} {read:?}");
        let mut got = [0u8; 8];
        assert!((&reader).read(&mut got).map_or(true, |n| n == 0), "nothing is written into the FIFO");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A file in a sticky folder that others or the group can write to is refused when neither this
    /// user nor the folder's owner owns it.
    #[cfg(unix)]
    #[test]
    fn a_file_owned_by_someone_else_in_a_shared_sticky_folder_is_refused() {
        let (me, folder_owner, other) = (1000, 0, 2000);
        let mode = rustix::fs::Mode::from_raw_mode;
        assert!(refused_in_sticky_folder(mode(0o1777), folder_owner, other, me));
        assert!(refused_in_sticky_folder(mode(0o1770), folder_owner, other, me));
        assert!(!refused_in_sticky_folder(mode(0o1755), folder_owner, other, me));
        assert!(!refused_in_sticky_folder(mode(0o0777), folder_owner, other, me));
        assert!(!refused_in_sticky_folder(mode(0o1777), folder_owner, me, me));
        assert!(!refused_in_sticky_folder(mode(0o1777), folder_owner, folder_owner, me));
    }

    /// A file created by another writer at the final check is preserved whether that check succeeds or fails.
    #[cfg(unix)]
    #[test]
    fn a_refused_rename_preserves_a_target_created_at_the_final_check() {
        for allowed in [false, true] {
            let d = dir("no-rename-new-target-taken");
            let (path, tmp) = (d.join("doc.txt"), d.join("doc.tmp"));
            std::fs::write(&tmp, b"new").unwrap();
            let checks = std::cell::Cell::new(0);
            let over = Over {
                keep_tmp: &|| tmp.clone(),
                create_old: &|| Err(io::Error::other("no backup expected")),
                old: &|| d.join("doc.old"),
                remove_old: &|| {},
                open_tmp: &|| File::open(&tmp),
                remove_tmp: &|| {
                    let _ = std::fs::remove_file(&tmp);
                },
                open_target: &|write| if write { OpenOptions::new().write(true).open(&path) } else { File::open(&path) },
                create_target: &|| create_new(&path),
                synced: &|| Ok(()),
                still_allowed: &|| {
                    checks.set(checks.get() + 1);
                    if checks.get() == 1 {
                        return Ok(());
                    }
                    std::fs::write(&path, b"someone else's")?;
                    if allowed { Ok(()) } else { Err(io::Error::other("moved outside")) }
                },
            };
            let e = write_over_in(&over, denied::<()>().unwrap_err(), &|| Ok(())).unwrap_err();
            assert_eq!(checks.get(), 2);
            if !allowed {
                assert!(e.to_string().contains("moved outside"), "{e}");
            }
            assert_eq!(std::fs::read(&path).unwrap(), b"someone else's");
            assert!(!tmp.exists() && !d.join("doc.old").exists());
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// A refused rename copies the old content through the file handle it then overwrites: when a
    /// different file is at the name by the time it is opened for reading, nothing is overwritten and
    /// the new content stays in the temporary file.
    #[cfg(unix)]
    #[test]
    fn a_refused_rename_copies_aside_the_file_it_overwrites() {
        let d = dir("no-rename-swapped");
        let (path, other, tmp) = (d.join("doc.txt"), d.join("other.txt"), d.join("doc.tmp"));
        std::fs::write(&path, b"original").unwrap();
        std::fs::write(&other, b"someone else's").unwrap();
        std::fs::write(&tmp, b"new").unwrap();
        let old = d.join("doc.old");
        let over = Over {
            keep_tmp: &|| tmp.clone(),
            create_old: &|| create_private(&old),
            old: &|| old.clone(),
            remove_old: &|| {
                let _ = std::fs::remove_file(&old);
            },
            open_tmp: &|| File::open(&tmp),
            remove_tmp: &|| {
                let _ = std::fs::remove_file(&tmp);
            },
            open_target: &|write| if write { OpenOptions::new().write(true).open(&path) } else { File::open(&other) },
            create_target: &|| create_new(&path),
            synced: &|| Ok(()),
            still_allowed: &|| Ok(()),
        };
        let e = write_over_in(&over, denied::<()>().unwrap_err(), &|| Ok(())).unwrap_err();
        assert!(e.to_string().contains("the file was replaced while it was opened"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::read(&tmp).unwrap(), b"new");
        assert!(!old.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// A path written as a folder is refused, and no file is made under the name before the slash.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_refuses_a_path_written_as_a_folder() {
        let (d, root, _) = checked_folders("checked-slash");
        for spelled in ["inside/draft.svg/", "inside/draft.svg/."] {
            let r = write_atomic_checked(&root.join(spelled), |f| f.write_all(b"new"), under(&root));
            assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::InvalidInput), "{spelled}");
        }
        assert!(!root.join("inside/draft.svg").exists());
        write_atomic_checked(&root.join("inside/draft.svg"), |f| f.write_all(b"new"), under(&root)).unwrap();
        assert_eq!(std::fs::read(root.join("inside/draft.svg")).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(d);
    }

    /// On a volume that ignores letter case, a write to `report.txt` where `Report.txt` is stored
    /// is checked as `Report.txt`, the name a grant for the file has. (Skipped where the volume keeps
    /// letter case apart.)
    #[cfg(unix)]
    #[test]
    fn a_checked_write_checks_the_stored_name_of_the_file() {
        let (d, root, _) = checked_folders("checked-case");
        let stored = root.join("inside/Report.txt");
        std::fs::write(&stored, b"old").unwrap();
        if !root.join("inside/report.txt").exists() {
            let _ = std::fs::remove_dir_all(d);
            return;
        }
        let exact = |p: &Path| if p == stored { Ok(()) } else { Err(io::Error::other(format!("{} is not granted", p.display()))) };
        write_atomic_checked(&root.join("inside/report.txt"), |f| f.write_all(b"new"), exact).unwrap();
        assert_eq!(std::fs::read(&stored).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A replaced file that its owner may write but not read keeps the ACL that lets someone else
    /// read it. (Skipped on a file system without ACLs, and for root, which can read any file.)
    #[cfg(target_os = "linux")]
    #[test]
    fn a_checked_write_keeps_the_acl_of_a_file_its_owner_cannot_read() {
        use std::os::unix::fs::PermissionsExt;
        const ACL: &str = "system.posix_acl_access";
        let (d, root, _) = checked_folders("checked-acl-write-only");
        let path = root.join("inside/doc.txt");
        std::fs::write(&path, b"old").unwrap();
        // u::-w-, u:nobody:r--, g::---, m::r--, o::---
        let mut acl = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in [(0x01u16, 2u16, u32::MAX), (0x02, 4, 65534), (0x04, 0, u32::MAX), (0x10, 4, u32::MAX), (0x20, 0, u32::MAX)] {
            acl.extend(tag.to_le_bytes());
            acl.extend(perm.to_le_bytes());
            acl.extend(id.to_le_bytes());
        }
        match rustix::fs::setxattr(&path, ACL, &acl, rustix::fs::XattrFlags::empty()) {
            Ok(()) => {}
            Err(e) if e == rustix::io::Errno::NOTSUP => {
                let _ = std::fs::remove_dir_all(d);
                eprintln!("skipped: the file system has no ACLs");
                return;
            }
            Err(e) => panic!("setting the ACL: {e}"),
        }
        if File::open(&path).is_ok() {
            // Root reads any file.
            let _ = std::fs::remove_dir_all(d);
            return;
        }
        write_atomic_checked(&path, |f| f.write_all(b"new"), under(&root)).unwrap();
        let mut buf = vec![0u8; 4096];
        let n = rustix::fs::getxattr(&path, ACL, &mut buf[..]).unwrap();
        assert_eq!(buf.get(..n).unwrap(), acl.as_slice(), "the ACL is kept");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A folder that can be written and searched but not listed takes the file. (The permission
    /// does not hold for root, which can list any folder.)
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    #[test]
    fn a_checked_write_saves_into_a_folder_that_cannot_be_listed() {
        use std::os::unix::fs::PermissionsExt;
        let (d, root, _) = checked_folders("checked-search-only");
        let folder = root.join("inside");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o300)).unwrap();
        let r = write_atomic_checked(&folder.join("doc.txt"), |f| f.write_all(b"new"), under(&root));
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The folder flush needs it opened for reading: the file is written, and the error says so.
        assert!(r.as_ref().map_or_else(|e| e.get_ref().is_some_and(|e| e.is::<WrittenError>()), |()| true), "{r:?}");
        assert_eq!(std::fs::read(folder.join("doc.txt")).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A checked write whose fill fails puts nothing in place: the error is returned, the file
    /// keeps its old content, and the temporary file is removed.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_keeps_the_original_when_its_fill_fails() {
        let (d, root, _) = checked_folders("checked-fill-fails");
        let folder = root.join("inside");
        std::fs::write(folder.join("doc.txt"), b"original").unwrap();
        let r = write_atomic_checked(
            &folder.join("doc.txt"),
            |f| {
                f.write_all(b"half a fi")?;
                Err(io::Error::other("disk full"))
            },
            under(&root),
        );
        assert_eq!(r.map_err(|e| e.to_string()), Err("disk full".to_string()));
        assert_eq!(std::fs::read(folder.join("doc.txt")).unwrap(), b"original");
        assert!(leftovers(&folder, "doc.txt").is_empty(), "{:?}", leftovers(&folder, "doc.txt"));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A checked write canceled while it fills puts nothing in place: the error is the
    /// cancellation, the file keeps its old content, and the temporary file is removed.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_canceled_while_it_fills_keeps_the_original() {
        use vectorcraft_doc::cancel::{CancelToken, Cancelled, scope};
        let (d, root, _) = checked_folders("checked-cancel");
        let folder = root.join("inside");
        std::fs::write(folder.join("doc.txt"), b"original").unwrap();
        let token = CancelToken::new();
        let r = scope(&token, None, || {
            write_atomic_checked(
                &folder.join("doc.txt"),
                |f| {
                    f.write_all(b"new")?;
                    token.cancel();
                    Ok(())
                },
                under(&root),
            )
        });
        assert!(r.as_ref().is_err_and(|e| e.get_ref().is_some_and(|e| e.is::<Cancelled>())), "{r:?}");
        assert_eq!(std::fs::read(folder.join("doc.txt")).unwrap(), b"original");
        assert!(leftovers(&folder, "doc.txt").is_empty(), "{:?}", leftovers(&folder, "doc.txt"));
        let _ = std::fs::remove_dir_all(d);
    }

    /// Makes `folder` refuse new files (mode 0o555). `false`, with the folder writable again, when
    /// a new file can still be created there (root ignores the mode).
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    fn refuse_new_files(folder: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let probe = folder.join("probe");
        if std::fs::write(&probe, b"").is_ok() {
            let _ = std::fs::remove_file(&probe);
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).unwrap();
            return false;
        }
        true
    }

    /// Files in the system's temporary folder whose names start with the temporary names a write
    /// to a file named `name` uses.
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    fn system_temp_files(name: &str) -> Vec<String> {
        let prefix = format!(".{name}.{}-", std::process::id());
        std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().to_string()))
            .filter(|n| n.starts_with(&prefix))
            .collect()
    }

    /// A checked write over a file whose folder refuses the rename and then any new file: the copy
    /// of the file as it was goes to the system's temporary folder, the new content is copied into
    /// the file, and that copy is removed afterwards. (Skipped for root.)
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    #[test]
    fn a_checked_write_keeps_the_old_copy_outside_a_folder_that_takes_no_new_file() {
        use std::os::unix::fs::PermissionsExt;
        let name = "checked-old-elsewhere.txt";
        let (d, root, _) = checked_folders("checked-old-elsewhere");
        let folder = root.join("inside");
        std::fs::write(folder.join(name), b"original, and longer").unwrap();
        let refused = std::cell::Cell::new(true);
        let r = write_atomic_checked(
            &folder.join(name),
            |f| {
                f.write_all(b"new")?;
                RENAME_REFUSED.with(|c| c.set(true));
                refused.set(refuse_new_files(&folder));
                Ok(())
            },
            under(&root),
        );
        RENAME_REFUSED.with(|c| c.set(false));
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !refused.get() {
            let _ = std::fs::remove_dir_all(d);
            eprintln!("skipped: the folder takes new files whatever its mode (running as root)");
            return;
        }
        r.unwrap();
        assert_eq!(std::fs::read(folder.join(name)).unwrap(), b"new");
        assert!(!leftovers(&folder, name).iter().any(|n| n.ends_with(".old")), "{:?}", leftovers(&folder, name));
        assert!(system_temp_files(name).is_empty(), "{:?}", system_temp_files(name));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A folder that refuses the temporary file of a checked write but lets the file itself be
    /// written: the content is written in the system's temporary folder and copied in, and nothing
    /// is left behind. A failed fill there leaves the file as it was. (Skipped for root.)
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    #[test]
    fn a_checked_write_saves_through_the_system_folder_when_its_folder_takes_no_temporary_file() {
        use std::os::unix::fs::PermissionsExt;
        let name = "checked-no-temp.txt";
        let (d, root, _) = checked_folders("checked-no-temp");
        let folder = root.join("inside");
        std::fs::write(folder.join(name), b"original, and longer").unwrap();
        if !refuse_new_files(&folder) {
            let _ = std::fs::remove_dir_all(d);
            eprintln!("skipped: the folder takes new files whatever its mode (running as root)");
            return;
        }
        let saved = write_atomic_checked(&folder.join(name), |f| f.write_all(b"new"), under(&root));
        let saved_content = std::fs::read(folder.join(name)).unwrap();
        let saved_temp = system_temp_files(name);
        let failed = write_atomic_checked(
            &folder.join(name),
            |f| {
                f.write_all(b"half a fi")?;
                Err(io::Error::other("disk full"))
            },
            under(&root),
        );
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        saved.unwrap();
        assert_eq!(saved_content, b"new");
        assert!(saved_temp.is_empty(), "{saved_temp:?}");
        assert_eq!(failed.map_err(|e| e.to_string()), Err("disk full".to_string()));
        assert_eq!(std::fs::read(folder.join(name)).unwrap(), b"new");
        assert!(leftovers(&folder, name).is_empty(), "{:?}", leftovers(&folder, name));
        assert!(system_temp_files(name).is_empty(), "{:?}", system_temp_files(name));
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    #[test]
    fn a_checked_create_given_up_on_while_opening_the_system_temporary_file_creates_nothing() {
        use std::os::unix::fs::PermissionsExt;
        use vectorcraft_doc::cancel::Cancelled;

        let name = "checked-new-no-temp.txt";
        let (d, root, _) = checked_folders("checked-new-no-temp");
        let folder = root.join("inside");
        if !refuse_new_files(&folder) {
            std::fs::remove_dir_all(d).unwrap();
            eprintln!("skipped: the folder takes new files whatever its mode (running as root)");
            return;
        }
        let given_up = std::rc::Rc::new(std::cell::Cell::new(false));
        let mark = given_up.clone();
        AFTER_SYSTEM_TEMP_OPEN.set(Some(Box::new(move || mark.set(true))));
        let r = write_new_checked_with(
            &folder.join(name),
            |f| {
                std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755))?;
                f.write_all(b"new")
            },
            under(&root),
            || if given_up.get() { Err(io::Error::other(Cancelled)) } else { Ok(()) },
        );
        AFTER_SYSTEM_TEMP_OPEN.set(None);
        assert!(r.unwrap_err().get_ref().is_some_and(|e| e.is::<Cancelled>()));
        assert!(leftovers(&folder, "").is_empty());
        assert!(system_temp_files(name).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The other files in `d` besides `keep`.
    fn leftovers(d: &Path, keep: &str) -> Vec<String> {
        std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).filter(|n| n != keep).collect()
    }

    /// Replacing a private file (#1712): the staging file is owner-only while it is written, whatever
    /// the umask, and the saved file keeps the old permissions.
    #[cfg(unix)]
    #[test]
    fn staging_of_a_private_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = dir("private-staging");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"secret").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut staging_mode = 0;
        write_atomic_with(&path, |f| {
            staging_mode = f.metadata()?.permissions().mode() & 0o777;
            f.write_all(b"new")
        })
        .unwrap();
        assert_eq!(staging_mode, 0o600, "the staging file must not be group or world readable");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Work canceled by the time the temporary file is written and flushed puts nothing in place:
    /// the old file stays as it was, also where the folder refuses the rename (no copy over it), a
    /// new file is not created, and no temporary file is left.
    #[test]
    fn canceled_work_puts_nothing_in_place() {
        use vectorcraft_doc::cancel::{CancelToken, Cancelled, scope};
        fn cancelled(e: &io::Error) -> bool {
            e.get_ref().is_some_and(|e| e.is::<Cancelled>())
        }
        let d = dir("cancel");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"original").unwrap();
        let token = CancelToken::new();
        let r = scope(&token, None, || {
            write_atomic_with(&path, |f| {
                f.write_all(b"new")?;
                token.cancel();
                Ok(())
            })
        });
        assert!(r.as_ref().is_err_and(cancelled), "{r:?}");
        let refused = |_: &Path, _: &Path| -> io::Result<()> { Err(io::Error::from(io::ErrorKind::PermissionDenied)) };
        let r = scope(&token, None, || write_atomic_stepping(&path, |f| f.write_all(b"new"), create_new, refused));
        assert!(r.as_ref().is_err_and(cancelled), "{r:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        let new = d.join("new.vectorcraft");
        let r = scope(&token, None, || write_new_with(&new, |f| f.write_all(b"new")));
        assert!(r.as_ref().is_err_and(cancelled), "{r:?}");
        assert!(!new.exists());
        assert!(leftovers(&d, "doc.vectorcraft").is_empty(), "{:?}", leftovers(&d, "doc.vectorcraft"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_original_file_survives_a_failed_write() {
        let d = dir("fail");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"original").unwrap();
        let r = write_atomic_with(&path, |f| {
            f.write_all(b"half a fi")?;
            Err(io::Error::other("disk full"))
        });
        assert!(r.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert!(leftovers(&d, "doc.vectorcraft").is_empty(), "the temporary file is removed");
        write_atomic(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(leftovers(&d, "doc.vectorcraft").is_empty());
        // A folder that doesn't exist: an error, nothing written.
        assert!(write_atomic(&d.join("missing").join("x.vectorcraft"), b"x").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_sync_failure_reports_the_completed_replacement() {
        let directory = vectorcraft_testkit::TempDir::new("atomic-directory-sync-replace");
        let path = directory.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        DIRECTORY_SYNC_FAILS.with(|flag| flag.set(true));
        let result = write_atomic(&path, b"new");
        DIRECTORY_SYNC_FAILS.with(|flag| flag.set(false));
        assert!(result.is_err(), "a failed directory flush was reported as success");
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("The file was written to"), "{error}");
        assert!(!read_only_location(&error), "the file was already replaced: {error}");
        assert!(put_in_place(&error) && !overwrite_cut_short(&error), "{error:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(leftovers(&directory, "doc.vectorcraft").is_empty());
        write_atomic(&path, b"retried").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"retried");
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_sync_failure_preserves_the_completed_new_file() {
        let directory = vectorcraft_testkit::TempDir::new("atomic-directory-sync-create");
        let path = directory.join("doc.vectorcraft");
        DIRECTORY_SYNC_FAILS.with(|flag| flag.set(true));
        let result = write_new_with(&path, |file| file.write_all(b"created"));
        DIRECTORY_SYNC_FAILS.with(|flag| flag.set(false));
        assert!(result.is_err(), "a failed directory flush was reported as success");
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("The file was written to"), "{error}");
        assert!(!read_only_location(&error), "the file was already created: {error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"created");
        assert!(leftovers(&directory, "doc.vectorcraft").is_empty());
        let result = write_new_with(&path, |file| file.write_all(b"replacement"));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"created");
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_sync_failure_is_reported_after_copy_fallbacks() {
        let directory = vectorcraft_testkit::TempDir::new("atomic-directory-sync-copy");
        let path = directory.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        DIRECTORY_SYNC_FAILS.with(|flag| flag.set(true));
        let replaced = write_atomic_stepping(&path, |file| file.write_all(b"new"), create_new, |_, _| denied());
        DIRECTORY_SYNC_FAILS.with(|flag| flag.set(false));
        let error = replaced.unwrap_err();
        assert!(!read_only_location(&error), "the file was already replaced: {error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let new_path = directory.join("new.vectorcraft");
        DIRECTORY_SYNC_FAILS.with(|flag| flag.set(true));
        let created = write_new_linking(&new_path, |file| file.write_all(b"created"), |_, _| denied());
        DIRECTORY_SYNC_FAILS.with(|flag| flag.set(false));
        let error = created.unwrap_err();
        assert!(!read_only_location(&error), "the file was already created: {error}");
        assert_eq!(std::fs::read(&new_path).unwrap(), b"created");
        assert_eq!(std::fs::read_dir(&*directory).unwrap().count(), 2);
    }

    /// A save to an SMB share (#1620): macOS refuses the full flush there with `ENOTSUP`, so the
    /// file is flushed with a plain `fsync` and saved. When that fails too the save fails as before,
    /// the old file stays and no temporary file is left. Elsewhere `sync_all` is already a plain
    /// `fsync`: a refusal is an error like any other.
    #[test]
    fn a_volume_that_refuses_the_full_flush_still_saves() {
        let d = dir("no-full-sync");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"original").unwrap();
        let apple = cfg!(target_vendor = "apple");
        REFUSE_FULL_SYNC.with(|c| c.set(true));
        let before = PLAIN_FSYNCS.with(std::cell::Cell::get);
        let saved = write_atomic(&path, b"new");
        let created = write_new_with(&d.join("new.otf"), |f| f.write_all(b"created"));
        let fsyncs = PLAIN_FSYNCS.with(std::cell::Cell::get) - before;
        PLAIN_FSYNC_FAILS.with(|c| c.set(Some(5)));
        let failed = write_atomic(&path, b"lost");
        PLAIN_FSYNC_FAILS.with(|c| c.set(None));
        REFUSE_FULL_SYNC.with(|c| c.set(false));
        assert_eq!(saved.is_ok(), apple, "{saved:?}");
        assert_eq!(created.is_ok(), apple, "{created:?}");
        assert_eq!(fsyncs, if apple { 2 } else { 0 }, "each refused full flush falls back to fsync");
        assert!(failed.is_err(), "a failed fsync still fails the save");
        assert_eq!(std::fs::read(&path).unwrap(), if apple { &b"new"[..] } else { b"original" });
        let mut left = leftovers(&d, "doc.vectorcraft");
        left.retain(|n| n != "new.otf");
        assert!(left.is_empty(), "no temporary file is left: {left:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A save to a virtiofs share (#1620: a folder shared into a macOS VM): macOS refuses the full
    /// flush there with `ENOTTY` (os error 25), which falls back to a plain `fsync` as `ENOTSUP` does.
    /// Elsewhere neither is a refused full flush, and other errors never are.
    #[test]
    fn a_full_flush_refused_with_enotty_falls_back_like_enotsup() {
        let apple = cfg!(target_vendor = "apple");
        assert_eq!(full_flush_unsupported(&io::Error::from_raw_os_error(25)), apple, "ENOTTY");
        assert_eq!(full_flush_unsupported(&io::Error::from_raw_os_error(ENOTSUP)), apple, "ENOTSUP");
        assert!(!full_flush_unsupported(&io::Error::other("the connection was lost")));
    }

    fn denied<T>() -> io::Result<T> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "refused by the share"))
    }

    /// A folder that refuses the rename over the file (#1620: some network shares): the new content,
    /// whole in the temporary file, is copied into the file itself. A new file is created.
    #[test]
    fn a_refused_rename_copies_the_content_into_the_file() {
        let d = dir("no-rename");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"original, and longer").unwrap();
        write_atomic_stepping(&path, |f| f.write_all(b"new"), create_new, |_, _| denied()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        write_atomic_stepping(&d.join("other.vectorcraft"), |f| f.write_all(b"other"), create_new, |_, _| denied()).unwrap();
        assert_eq!(std::fs::read(d.join("other.vectorcraft")).unwrap(), b"other");
        assert_eq!(leftovers(&d, "doc.vectorcraft"), ["other.vectorcraft"], "the temporary files are removed");
        // A failed write never gets as far as the file.
        let r = write_atomic_stepping(&path, |f| f.write_all(b"half").and(Err(io::Error::other("disk full"))), create_new, |_, _| denied());
        assert_eq!(r.unwrap_err().to_string(), "disk full");
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A refused rename where the file can't be written either (here: a folder of that name): the
    /// rename's error, nothing changed and no temporary file left.
    #[test]
    fn a_refused_rename_over_a_file_that_cannot_be_written_changes_nothing() {
        let d = dir("no-rename-no-write");
        let path = d.join("doc.vectorcraft");
        std::fs::create_dir(&path).unwrap();
        let r = write_atomic_stepping(&path, |f| f.write_all(b"new"), create_new, |_, _| denied());
        assert_eq!(r.unwrap_err().to_string(), "refused by the share");
        assert!(path.is_dir() && leftovers(&d, "doc.vectorcraft").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1695: a refused rename and a copy into the file that fails (here: its flush, after the copy
    /// of the old content was flushed): the file is damaged, so the temporary file with the whole
    /// new content and the copy of the old one stay, and the error names both.
    #[test]
    fn a_failed_copy_into_the_file_keeps_the_old_content_and_the_new() {
        let d = dir("no-rename-copy-fails-late");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"original").unwrap();
        let r = write_atomic_stepping(
            &path,
            |f| f.write_all(b"new"),
            create_new,
            |_, _| {
                // One more flush works (the copy of the old content), the next doesn't.
                FLUSHES_LEFT.with(|c| c.set(Some(1)));
                denied()
            },
        );
        FLUSHES_LEFT.with(|c| c.set(None));
        let e = r.unwrap_err();
        assert!(overwrite_cut_short(&e) && !put_in_place(&e), "{e:?}");
        let message = e.to_string();
        let mut left = leftovers(&d, "doc.vectorcraft");
        left.sort();
        let [tmp, old] = left.as_slice() else { panic!("the new content and the old: {left:?}") };
        assert!(old.ends_with(".old") && tmp.ends_with(".new"), "{left:?}");
        assert!(message.contains(tmp.as_str()) && message.contains(old.as_str()), "{message}");
        assert_eq!((std::fs::read(d.join(old)).unwrap(), std::fs::read(d.join(tmp)).unwrap()), (b"original".to_vec(), b"new".to_vec()));
        // A new file has nothing to keep, and a save that works leaves neither copy.
        std::fs::remove_file(d.join(old)).unwrap();
        std::fs::remove_file(d.join(tmp)).unwrap();
        let fresh = d.join("fresh.vectorcraft");
        write_atomic_stepping(&fresh, |f| f.write_all(b"new"), create_new, |_, _| denied()).unwrap();
        write_atomic_stepping(&fresh, |f| f.write_all(b"newer"), create_new, |_, _| denied()).unwrap();
        assert_eq!(std::fs::read(&fresh).unwrap(), b"newer");
        assert_eq!(leftovers(&d, "doc.vectorcraft"), ["fresh.vectorcraft"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A refused rename where the file can't be emptied for the copy (here: it is opened for reading
    /// only): the file is as it was, so the write is not one that was cut short. The new content and
    /// the copy of the old one stay, and the error names both. A missing file that was created and
    /// then can't be written is there now, so that write was cut short.
    #[test]
    fn a_file_that_cannot_be_emptied_is_as_it_was() {
        let d = dir("no-rename-no-truncate");
        let (path, tmp, old) = (d.join("doc.txt"), d.join("doc.tmp"), d.join("doc.old"));
        for before in [Some(b"original".as_slice()), Some(b"".as_slice()), None] {
            for file in [&path, &tmp, &old] {
                let _ = std::fs::remove_file(file);
            }
            if let Some(bytes) = before {
                std::fs::write(&path, bytes).unwrap();
            }
            std::fs::write(&tmp, b"new").unwrap();
            let over = Over {
                keep_tmp: &|| tmp.clone(),
                create_old: &|| create_private(&old),
                old: &|| old.clone(),
                remove_old: &|| {
                    let _ = std::fs::remove_file(&old);
                },
                open_tmp: &|| File::open(&tmp),
                remove_tmp: &|| {
                    let _ = std::fs::remove_file(&tmp);
                },
                open_target: &|_| File::open(&path),
                create_target: &|| create_new(&path).and_then(|_| File::open(&path)),
                synced: &|| Ok(()),
                still_allowed: &|| Ok(()),
            };
            let e = write_over_in(&over, denied::<()>().unwrap_err(), &|| Ok(())).unwrap_err();
            assert_eq!(overwrite_cut_short(&e), before.is_none(), "{before:?}: {e:?}");
            assert!(!put_in_place(&e) && !read_only_location(&e), "{before:?}: {e:?}");
            assert_eq!(std::fs::read(&path).unwrap(), before.unwrap_or_default(), "{before:?}");
            assert_eq!(std::fs::read(&tmp).unwrap(), b"new", "{before:?}");
            let message = e.to_string();
            assert!(message.contains(&tmp.display().to_string()), "{message}");
            let copied_aside = before.is_some_and(|bytes| !bytes.is_empty());
            assert_eq!(std::fs::read(&old).ok().as_deref(), before.filter(|_| copied_aside), "{before:?}");
            assert_eq!(message.contains(&old.display().to_string()), copied_aside, "{message}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A file that another program holds open without sharing it is left as it was, and the error is the
    /// system's for that. It isn't one of a location that denies writing.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[cfg(windows)]
    #[test]
    fn a_file_held_by_another_program_is_not_a_read_only_location() {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_READ: u32 = 1;
        let d = dir("held-open");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"original").unwrap();
        let held = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path).unwrap();
        let e = write_atomic(&path, b"new").unwrap_err();
        assert!(held_by_other(&e) && !read_only_location(&e), "{e:?}");
        drop(held);
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(leftovers(&d, "doc.vectorcraft"), Vec::<String>::new());
        write_atomic(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A refused rename where a file is already at the name the old content would be copied to:
    /// that file is left as it is, and the temporary file with the new content stays.
    #[test]
    fn a_refused_rename_leaves_a_file_already_at_the_backup_name() {
        let d = dir("no-rename-backup-taken");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"original").unwrap();
        let r = write_atomic_stepping(
            &path,
            |f| f.write_all(b"new"),
            create_new,
            |tmp, _| {
                std::fs::write(tmp.with_extension("old"), b"an earlier copy")?;
                denied()
            },
        );
        let message = r.unwrap_err().to_string();
        let mut left = leftovers(&d, "doc.vectorcraft");
        left.sort();
        let [tmp, old] = left.as_slice() else { panic!("the new content and the earlier copy: {left:?}") };
        assert!(message.contains(tmp.as_str()), "{message}");
        assert_eq!(std::fs::read(d.join(old)).unwrap(), b"an earlier copy");
        assert_eq!(std::fs::read(d.join(tmp)).unwrap(), b"new");
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A refused rename where the old content can't be copied aside (here: no flush works): the
    /// file is left as it was, the temporary file with the whole new content stays and the error
    /// names it.
    #[test]
    fn a_failed_copy_into_the_file_keeps_the_temporary_file() {
        let d = dir("no-rename-copy-fails");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"original").unwrap();
        let r = write_atomic_stepping(
            &path,
            |f| f.write_all(b"new"),
            create_new,
            |_, _| {
                // From here on flushing fails (also the plain `fsync` macOS falls back to).
                REFUSE_FULL_SYNC.with(|c| c.set(true));
                PLAIN_FSYNC_FAILS.with(|c| c.set(Some(5)));
                denied()
            },
        );
        REFUSE_FULL_SYNC.with(|c| c.set(false));
        PLAIN_FSYNC_FAILS.with(|c| c.set(None));
        let e = r.unwrap_err();
        assert!(!overwrite_cut_short(&e) && !put_in_place(&e), "{e:?}");
        let message = e.to_string();
        let left = leftovers(&d, "doc.vectorcraft");
        let [tmp] = left.as_slice() else { panic!("one temporary file: {left:?}") };
        assert!(message.contains(tmp.as_str()), "{message}");
        assert_eq!(std::fs::read(d.join(tmp)).unwrap(), b"new");
        assert_eq!(std::fs::read(&path).unwrap(), b"original", "not overwritten without a copy of it");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A folder that takes no temporary file (#1620: a share that refuses hidden or new names) but
    /// lets the file be written: the content goes through the system's temporary folder, and no
    /// rename is tried. A folder that isn't there is still an error.
    #[test]
    fn a_folder_that_refuses_the_temporary_file_still_saves() {
        let d = dir("no-temp");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"original, and longer").unwrap();
        let renamed = std::cell::Cell::new(false);
        let rename = |_: &Path, _: &Path| {
            renamed.set(true);
            Ok(())
        };
        write_atomic_stepping(&path, |f| f.write_all(b"new"), |_| denied(), rename).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(!renamed.get() && leftovers(&d, "doc.vectorcraft").is_empty());
        // The file can't be written either (a folder of that name): the folder's error.
        let folder = d.join("folder");
        std::fs::create_dir(&folder).unwrap();
        let r = write_atomic_stepping(&folder, |f| f.write_all(b"new"), |_| denied(), |_, _| Ok(()));
        assert_eq!(r.unwrap_err().to_string(), "refused by the share");
        let r = write_atomic_stepping(&path, |f| f.write_all(b"lost"), |_| Err(io::Error::from(io::ErrorKind::NotFound)), |_, _| Ok(()));
        assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::NotFound));
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A check that refuses after the file is filled keeps the old file, removes the temporary file
    /// and tries no rename, whether the folder takes the temporary file or not.
    #[test]
    fn a_check_refused_after_the_fill_keeps_the_file() {
        let d = dir("staged-check");
        let path = d.join("staged-check.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        let renamed = std::cell::Cell::new(false);
        let rename = |_: &Path, _: &Path, _: &dyn Fn() -> io::Result<()>| {
            renamed.set(true);
            Ok(())
        };
        let resolved = resolve_link(&path).unwrap();
        let gone = || Err(io::Error::other("moved away"));
        let r = write_atomic_staged(&path, &resolved, |f| f.write_all(b"new"), create_new, gone, || Ok(()), rename);
        assert_eq!(r.unwrap_err().to_string(), "moved away");
        let r = write_atomic_staged(&path, &resolved, |f| f.write_all(b"new"), |_| denied(), gone, || Ok(()), rename);
        assert_eq!(r.unwrap_err().to_string(), "moved away");
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert!(!renamed.get() && leftovers(&d, "staged-check.vectorcraft").is_empty());
        // A folder that refuses the rename: the check runs again before the file is written over.
        let calls = std::cell::Cell::new(0);
        let check = || {
            calls.set(calls.get() + 1);
            if calls.get() > 1 { Err(io::Error::other("moved away")) } else { Ok(()) }
        };
        let r = write_atomic_staged(&path, &resolved, |f| f.write_all(b"new"), create_new, check, || Ok(()), |_, _, _| denied());
        assert!(r.is_err_and(|e| e.to_string().contains("moved away")));
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert!(leftovers(&d, "staged-check.vectorcraft").is_empty());
        let staged = format!(".staged-check.vectorcraft.{}-", std::process::id());
        let in_system = std::fs::read_dir(std::env::temp_dir()).unwrap().filter_map(Result::ok);
        assert!(!in_system.into_iter().any(|e| e.file_name().to_string_lossy().starts_with(&staged)), "the system's folder keeps no staging file");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A link that leads to another file once the temporary file is ready to take its place replaces
    /// neither file.
    #[cfg(unix)]
    #[test]
    fn a_link_changed_right_before_the_replacement_replaces_nothing() {
        use std::os::unix::fs::symlink;

        let d = vectorcraft_testkit::TempDir::new("atomic-late-link");
        let (link, first, other) = (d.join("link.txt"), d.join("first.txt"), d.join("other.txt"));
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&other, b"other").unwrap();
        symlink(&first, &link).unwrap();
        let rename = |tmp: &Path, target: &Path, check: &dyn Fn() -> io::Result<()>| {
            std::fs::remove_file(&link)?;
            symlink(&other, &link)?;
            check()?;
            std::fs::rename(tmp, target)
        };
        let resolved = resolve_link(&link).unwrap();
        let r = write_atomic_staged(&link, &resolved, |f| f.write_all(b"new"), create_new, || Ok(()), || Ok(()), rename);
        assert!(r.as_ref().is_err_and(|e| e.to_string().contains("the link changed")), "{r:?}");
        assert_eq!((std::fs::read(&first).unwrap(), std::fs::read(&other).unwrap()), (b"first".to_vec(), b"other".to_vec()));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3, "no temporary file is left");
    }

    /// Off Unix the check runs again after the file is filled: a refusal at that point keeps the
    /// old file and leaves no temporary file.
    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[cfg(not(unix))]
    #[test]
    fn a_checked_write_checks_again_before_the_file_is_put_in_place() {
        let d = dir("checked-twice");
        let path = d.join("doc.vectorcraft");
        std::fs::write(&path, b"old").unwrap();
        let calls = std::cell::Cell::new(0);
        let r = write_atomic_checked(
            &path,
            |f| f.write_all(b"new"),
            |_| {
                calls.set(calls.get() + 1);
                if calls.get() > 1 { Err(io::Error::other("no longer allowed")) } else { Ok(()) }
            },
        );
        assert_eq!(r.unwrap_err().to_string(), "no longer allowed");
        assert_eq!(calls.get(), 2);
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert!(leftovers(&d, "doc.vectorcraft").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn write_new_never_replaces_what_is_there() {
        let d = dir("new");
        let path = d.join("a.otf");
        write_new_with(&path, |f| f.write_all(b"first")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert!(leftovers(&d, "a.otf").is_empty(), "the temporary file is removed");
        let error = write_new_with(&path, |f| f.write_all(b"second")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(name_taken(&error));
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert!(leftovers(&d, "a.otf").is_empty());
        // A failed write leaves nothing.
        let failed = d.join("b.otf");
        assert!(write_new_with(&failed, |f| f.write_all(b"half").and(Err(io::Error::other("disk full")))).is_err());
        assert!(!failed.exists() && leftovers(&d, "a.otf").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// When hard links fail, the writer renames the temporary file if the volume allows it and
    /// copies the content otherwise. Only the copy needs a second flush. A taken name stays intact.
    #[test]
    fn write_new_renames_where_hard_links_fail() {
        let d = dir("new-copy");
        let unsupported = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::Unsupported));
        let path = d.join("c.otf");
        let flushes = flushes_without_links(&d);
        FLUSHES_LEFT.with(|c| c.set(Some(flushes)));
        let r = write_new_linking(&path, |f| f.write_all(b"renamed"), unsupported);
        FLUSHES_LEFT.with(|c| c.set(None));
        r.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"renamed");
        assert!(leftovers(&d, "c.otf").is_empty(), "the temporary file is removed");
        let r = write_new_linking(&path, |f| f.write_all(b"second"), unsupported);
        assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read(&path).unwrap(), b"renamed");
        let taken = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::AlreadyExists));
        let other = d.join("d.otf");
        let r = write_new_linking(&other, |f| f.write_all(b"other"), taken);
        assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::AlreadyExists));
        assert!(!other.exists() && leftovers(&d, "c.otf").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A long Windows path uses the no-replace rename when hard links are unavailable.
    // test-lint: allow never-run Windows only
    #[cfg(windows)]
    #[test]
    fn write_new_renames_at_a_long_windows_path() {
        use std::os::windows::ffi::OsStrExt as _;

        let d = dir("new-long-path");
        let folder = d.join("a".repeat(140)).join("b".repeat(140));
        assert!(std::path::absolute(&folder).unwrap().as_os_str().encode_wide().count() > 260);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("new.otf");
        let unsupported = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::Unsupported));
        let mut trailing_separator = path.clone();
        trailing_separator.as_mut_os_string().push("\\");
        assert!(write_new_linking(&trailing_separator, |f| f.write_all(b"renamed"), unsupported).is_err());
        assert!(!path.exists());

        FLUSHES_LEFT.with(|c| c.set(Some(1)));
        let r = write_new_linking(&path, |f| f.write_all(b"renamed"), unsupported);
        FLUSHES_LEFT.with(|c| c.set(None));
        r.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"renamed");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Without hard links, a file that another program puts at the name right before the temporary
    /// file is renamed keeps its bytes, and the write reports it as there. The same holds where the
    /// volume has no rename that replaces nothing, and a name that stays free gets the content there.
    /// No temporary file is left.
    #[test]
    fn write_new_keeps_a_file_created_right_before_its_rename() {
        for refused in [false, true] {
            let d = dir("new-late");
            let unsupported = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::Unsupported));
            let (path, name) = (d.join("e.otf"), d.join("e.otf"));
            RENAME_REFUSED.with(|c| c.set(refused));
            BEFORE_RENAME.with(|h| *h.borrow_mut() = Some(Box::new(move || std::fs::write(&name, b"theirs").unwrap())));
            let late = write_new_linking(&path, |f| f.write_all(b"ours"), unsupported);
            let free = write_new_linking(&d.join("f.otf"), |f| f.write_all(b"free"), unsupported);
            RENAME_REFUSED.with(|c| c.set(false));
            assert!(BEFORE_RENAME.with(|h| h.borrow_mut().take()).is_none(), "the other program's file came before the rename");
            let error = late.unwrap_err();
            assert!(name_taken(&error), "refused: {refused}: {error}");
            assert_eq!(std::fs::read(&path).unwrap(), b"theirs", "refused: {refused}");
            free.unwrap();
            assert_eq!(std::fs::read(d.join("f.otf")).unwrap(), b"free", "refused: {refused}");
            assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "no temporary file is left");
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    /// A name with a NUL in it creates no file, also where the system would take the name to end there.
    #[test]
    fn write_new_refuses_a_nul_in_the_name() {
        let d = dir("new-nul");
        let unsupported = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::Unsupported));
        // A name this long is left out of the temporary file's name.
        let path = d.join(format!("cut\0{}", "a".repeat(190)));
        let r = write_new_linking(&path, |f| f.write_all(b"ours"), unsupported);
        assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::InvalidInput));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// [`write_new_keeps_a_file_created_right_before_its_rename`] through the open folder.
    #[cfg(unix)]
    #[test]
    fn a_checked_new_file_keeps_a_file_created_right_before_its_rename() {
        for refused in [false, true] {
            let (d, root, _) = checked_folders("checked-new-late");
            let (path, name) = (root.join("inside/doc.txt"), root.join("inside/doc.txt"));
            LINK_REFUSED.with(|c| c.set(true));
            RENAME_REFUSED.with(|c| c.set(refused));
            BEFORE_RENAME.with(|h| *h.borrow_mut() = Some(Box::new(move || std::fs::write(&name, b"theirs").unwrap())));
            let r = write_new_checked(&path, |f| f.write_all(b"ours"), under(&root));
            RENAME_REFUSED.with(|c| c.set(false));
            LINK_REFUSED.with(|c| c.set(false));
            assert!(BEFORE_RENAME.with(|h| h.borrow_mut().take()).is_none(), "the other program's file came before the rename");
            let error = r.unwrap_err();
            assert!(name_taken(&error), "refused: {refused}: {error}");
            assert_eq!(std::fs::read(&path).unwrap(), b"theirs", "refused: {refused}");
            assert_eq!(std::fs::read_dir(root.join("inside")).unwrap().count(), 1, "no temporary file is left");
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// A folder that refuses the temporary file still gets the new file, and a taken name stays as it
    /// was. A folder that is not there gets nothing.
    #[test]
    fn write_new_goes_through_the_system_folder_when_its_folder_takes_no_temporary_file() {
        let d = dir("new-no-temp");
        let denied = |_: &Path| Err(io::Error::from(io::ErrorKind::PermissionDenied));
        let link = |tmp: &Path, path: &Path| std::fs::hard_link(tmp, path);
        let path = d.join("new-no-temp.otf");
        write_new_staged(&path, |f| f.write_all(b"copied"), denied, || Ok(()), link).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"copied");
        let r = write_new_staged(&path, |f| f.write_all(b"second"), denied, || Ok(()), link);
        assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read(&path).unwrap(), b"copied");
        let missing = |_: &Path| Err(io::Error::from(io::ErrorKind::NotFound));
        let r = write_new_staged(&d.join("none.otf"), |f| f.write_all(b"none"), missing, || Ok(()), link);
        assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::NotFound));
        assert!(!d.join("none.otf").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The check before a new file is created runs once the content is written, again before the rename where the folder
    /// takes no hard link, and again before the copy where it has no such rename either. Each refusal creates nothing, also
    /// in a folder that takes no temporary file.
    #[test]
    fn a_refusal_just_before_a_new_file_is_created_creates_nothing() {
        type Create = fn(&Path) -> io::Result<File>;
        type Link = fn(&Path, &Path) -> io::Result<()>;
        let link: Link = |tmp, path| std::fs::hard_link(tmp, path);
        let no_link: Link = |_, _| Err(io::ErrorKind::Unsupported.into());
        let no_file: Create = |_| Err(io::ErrorKind::PermissionDenied.into());
        let d = dir("new-refused");
        // The number of the check that refuses.
        let rows: [(&str, Create, Link, usize); _] = [
            ("linked", create_new, link, 1),
            ("renamed", create_new, no_link, 2),
            ("copied", create_new, no_link, 3),
            ("copied from elsewhere", no_file, link, 1),
        ];
        for (way, create, link, refused) in rows {
            let (filled, checks) = (std::cell::Cell::new(false), std::cell::Cell::new(0));
            let fill = |f: &mut File| f.write_all(b"new").map(|()| filled.set(true));
            let check = || {
                assert!(filled.get(), "{way}: the content is written first");
                checks.set(checks.get() + 1);
                if checks.get() == refused { Err(io::Error::other("too late")) } else { Ok(()) }
            };
            RENAME_REFUSED.set(way == "copied");
            let r = write_new_staged(&d.join("new-refused.otf"), fill, create, check, link);
            RENAME_REFUSED.set(false);
            assert_eq!(r.unwrap_err().to_string(), "too late", "{way}");
            assert_eq!(leftovers(&d, ""), [""; 0], "{way}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A writer names the file that it replaces before it writes anything: the one that a link at the path leads to.
    #[cfg(unix)]
    #[test]
    fn a_caller_learns_which_file_is_replaced() {
        struct Named<'a>(&'a std::cell::RefCell<Vec<PathBuf>>);
        impl Replacing for Named<'_> {
            fn resolved(&self, target: &Path) {
                self.0.borrow_mut().push(target.to_path_buf());
            }
            fn check(&self) -> io::Result<()> {
                Ok(())
            }
        }
        for (scoped, name) in [(false, "doc.txt"), (false, "link.txt"), (true, "doc.txt"), (true, "link.txt")] {
            let (d, root, _) = checked_folders("replaced-file");
            let file = root.join("inside/doc.txt");
            std::fs::write(&file, b"old").unwrap();
            std::os::unix::fs::symlink(&file, root.join("inside/link.txt")).unwrap();
            let path = root.join("inside").join(name);
            let named = std::cell::RefCell::default();
            let fill = |f: &mut File| {
                assert_eq!(*named.borrow(), std::slice::from_ref(&file), "{name}, scoped: {scoped}");
                f.write_all(b"new")
            };
            let replacing = Named(&named);
            let r = if scoped {
                write_atomic_checked_with(&path, fill, under(&root), replacing)
            } else {
                write_atomic_with_check(&path, fill, replacing)
            };
            r.unwrap_or_else(|e| panic!("{name}, scoped: {scoped}: {e}"));
            assert_eq!(std::fs::read(&file).unwrap(), b"new");
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// A new file is checked once its content is closed, just before it is created.
    #[cfg(unix)]
    #[test]
    fn a_new_file_is_checked_after_its_content_is_closed() {
        for scoped in [false, true] {
            let (d, root, _) = checked_folders("checked-new-closed");
            let folder = root.join("inside");
            let path = folder.join("doc.txt");
            // The lock goes with the close.
            let fill = |f: &mut File| f.lock().and_then(|()| f.write_all(b"new"));
            let check = || {
                let written = leftovers(&folder, "");
                assert_eq!(written.len(), 1, "{written:?}");
                Ok(File::open(folder.join(&written[0]))?.try_lock()?)
            };
            let r = if scoped { write_new_checked_with(&path, fill, under(&root), check) } else { write_new_with_check(&path, fill, check) };
            r.unwrap_or_else(|e| panic!("scoped: {scoped}: {e}"));
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// A checked new file gets the same check.
    #[cfg(unix)]
    #[test]
    fn a_refusal_just_before_a_checked_new_file_is_created_creates_nothing() {
        // Whether the folder takes no hard link and has no rename that replaces nothing, and the number of the check that
        // refuses.
        for (no_links, no_rename, refused) in [(false, false, 1), (true, false, 2), (true, true, 3)] {
            let (d, root, _) = checked_folders("checked-new-refused");
            let (filled, checks) = (std::cell::Cell::new(false), std::cell::Cell::new(0));
            let fill = |f: &mut File| f.write_all(b"new").map(|()| filled.set(true));
            let check = || {
                assert!(filled.get(), "the content is written first");
                checks.set(checks.get() + 1);
                if checks.get() == refused { Err(io::Error::other("too late")) } else { Ok(()) }
            };
            LINK_REFUSED.set(no_links);
            RENAME_REFUSED.set(no_rename);
            let r = write_new_checked_with(&root.join("inside/doc.txt"), fill, under(&root), check);
            LINK_REFUSED.set(false);
            RENAME_REFUSED.set(false);
            assert_eq!(r.unwrap_err().to_string(), "too late", "check {refused}");
            assert_eq!(leftovers(&root.join("inside"), ""), [""; 0], "check {refused}");
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// Another program's file that takes the name while the content is copied in stays, whether or not
    /// the copy fails, and so does what it wrote into the empty file.
    #[test]
    fn a_copy_into_a_new_file_keeps_what_another_program_put_there() {
        let d = dir("new-copy-taken");
        let (from, path) = (d.join("from"), d.join("new.otf"));
        std::fs::write(&from, b"ours").unwrap();
        #[cfg(unix)]
        for fails in [false, true] {
            let (to, theirs, name) = (create_held(&path).unwrap(), d.join("theirs"), path.clone());
            std::fs::write(&theirs, b"theirs").unwrap();
            BEFORE_COPY.with(|h| *h.borrow_mut() = Some(Box::new(move || std::fs::rename(&theirs, &name).unwrap())));
            FLUSHES_LEFT.with(|c| c.set(fails.then_some(0)));
            let r = copy_to_new(&from, &path, to, &|| Ok(()));
            FLUSHES_LEFT.with(|c| c.set(None));
            assert!(BEFORE_COPY.with(|h| h.borrow_mut().take()).is_none(), "the other program's file came before the copy");
            assert_eq!(r.is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists), !fails, "a failed copy reports its own error");
            assert_eq!(std::fs::read(&path).unwrap(), b"theirs", "fails: {fails}");
            std::fs::remove_file(&path).unwrap();
        }
        // The new file moved aside before the copy starts gets no content.
        #[cfg(unix)]
        {
            let (to, aside) = (create_held(&path).unwrap(), d.join("aside"));
            std::fs::rename(&path, &aside).unwrap();
            std::fs::write(&path, b"theirs").unwrap();
            let r = copy_to_new(&from, &path, to, &|| Ok(()));
            assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::AlreadyExists));
            assert_eq!(std::fs::read(&aside).unwrap(), b"");
        }
        std::fs::write(&path, b"theirs").unwrap();
        let r = copy_to_new(&from, &path, OpenOptions::new().write(true).open(&path).unwrap(), &|| Ok(()));
        assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read(&path).unwrap(), b"theirs");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The same through the open folder.
    #[cfg(unix)]
    #[test]
    fn a_checked_copy_into_a_new_file_keeps_a_file_put_there_meanwhile() {
        for fails in [false, true] {
            let (d, root, _) = checked_folders("checked-copy-taken");
            let path = root.join("inside/doc.txt");
            let (theirs, name) = (d.join("theirs"), path.clone());
            std::fs::write(&theirs, b"theirs").unwrap();
            LINK_REFUSED.with(|c| c.set(true));
            RENAME_REFUSED.with(|c| c.set(true));
            // The temporary file is flushed first, and the copy after it.
            FLUSHES_LEFT.with(|c| c.set(fails.then_some(1)));
            BEFORE_COPY.with(|h| *h.borrow_mut() = Some(Box::new(move || std::fs::rename(&theirs, &name).unwrap())));
            let r = write_new_checked(&path, |f| f.write_all(b"ours"), under(&root));
            FLUSHES_LEFT.with(|c| c.set(None));
            RENAME_REFUSED.with(|c| c.set(false));
            LINK_REFUSED.with(|c| c.set(false));
            assert!(BEFORE_COPY.with(|h| h.borrow_mut().take()).is_none(), "the other program's file came before the copy");
            assert_eq!(r.is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists), !fails, "a failed copy reports its own error");
            assert_eq!(std::fs::read(&path).unwrap(), b"theirs", "fails: {fails}");
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// Another program's file that takes the name right before the incomplete file of a failed copy is
    /// removed is kept: at its name where the volume can move it back without replacing anything, else
    /// under the name that the error gives. The same through the open folder.
    #[cfg(unix)]
    #[test]
    fn a_failed_copy_keeps_a_file_put_there_right_before_the_cleanup() {
        for (checked, refused) in [(false, false), (false, true), (true, true)] {
            let (d, root, _) = checked_folders("copy-taken-late");
            let (folder, from, theirs) = (root.join("inside"), d.join("from"), d.join("theirs"));
            let (path, name) = (folder.join("doc.txt"), folder.join("doc.txt"));
            let moves_back = !refused && flushes_without_links(&folder) == 1;
            std::fs::write(&from, b"ours").unwrap();
            std::fs::write(&theirs, b"theirs").unwrap();
            BEFORE_REMOVE.with(|h| *h.borrow_mut() = Some(Box::new(move || std::fs::rename(&theirs, &name).unwrap())));
            RENAME_REFUSED.with(|c| c.set(refused));
            LINK_REFUSED.with(|c| c.set(checked));
            // The checked write flushes its temporary file first, and the copy after it.
            FLUSHES_LEFT.with(|c| c.set(Some(u32::from(checked))));
            let r = if checked {
                write_new_checked(&path, |f| f.write_all(b"ours"), under(&root))
            } else {
                copy_to_new(&from, &path, create_held(&path).unwrap(), &|| Ok(()))
            };
            FLUSHES_LEFT.with(|c| c.set(None));
            LINK_REFUSED.with(|c| c.set(false));
            RENAME_REFUSED.with(|c| c.set(false));
            let what = format!("checked {checked}, refused {refused}");
            assert!(BEFORE_REMOVE.with(|h| h.borrow_mut().take()).is_none(), "{what}: the other program's file came before the cleanup");
            let error = r.unwrap_err();
            let left = leftovers(&folder, "");
            assert_eq!(left.len(), 1, "{what}: only the other program's file: {left:?}");
            assert_eq!(left[0] == "doc.txt", moves_back, "{what}: {left:?}");
            let kept = if moves_back { path.clone() } else { folder.join(&left[0]).join("doc.txt") };
            assert_eq!(std::fs::read(&kept).unwrap(), b"theirs", "{what}");
            assert_eq!(error.to_string().contains(&left[0]), !moves_back, "{what}: {error}");
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// Another program's file that takes the other name once the cleanup holds it, right before the
    /// incomplete file is moved there, is not replaced, and the incomplete file is removed.
    #[cfg(unix)]
    #[test]
    fn the_cleanup_of_a_failed_copy_keeps_a_file_that_takes_its_other_name() {
        let d = dir("copy-cleanup-name-raced");
        let (path, aside, theirs) = (d.join("new.otf"), d.join("aside"), d.join("theirs"));
        let mut to = create_held(&path).unwrap();
        to.write_all(b"part").unwrap();
        std::fs::write(&theirs, b"theirs").unwrap();
        let (from, taken) = (theirs.clone(), aside.clone());
        BEFORE_MOVE_ASIDE.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                // Refused where the cleanup holds the name with something no file replaces.
                let _ = std::fs::rename(&from, &taken);
            }));
        });
        let error = remove_incomplete(io::ErrorKind::StorageFull.into(), rustix::fs::CWD, (&path, &aside), &to, &Path::to_path_buf);
        assert!(BEFORE_MOVE_ASIDE.with(|h| h.borrow_mut().take()).is_none(), "the other program's file came before the move");
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        let kept = [&theirs, &aside].into_iter().filter(|p| std::fs::read(p).is_ok_and(|bytes| bytes == b"theirs")).count();
        assert_eq!(kept, 1, "the other program's file: {:?}", leftovers(&d, ""));
        assert!(!path.exists(), "the incomplete file is removed");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A folder that another program puts at the name of the incomplete file stays there, also where a
    /// rename that replaces nothing is refused, so that it could not be moved back.
    #[cfg(unix)]
    #[test]
    fn the_cleanup_of_a_failed_copy_moves_no_folder() {
        let d = dir("copy-cleanup-folder");
        let (path, aside) = (d.join("new.otf"), d.join("aside"));
        let to = create_held(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("inside"), b"theirs").unwrap();
        RENAME_REFUSED.with(|c| c.set(true));
        let error = remove_incomplete(io::ErrorKind::StorageFull.into(), rustix::fs::CWD, (&path, &aside), &to, &Path::to_path_buf);
        RENAME_REFUSED.with(|c| c.set(false));
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(std::fs::read(path.join("inside")).unwrap(), b"theirs", "{error}");
        assert!(!aside.exists(), "nothing is left at the other name");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A file moved aside that can't be looked at is not moved back to its name as if it were another
    /// program's: it stays, and the error says where.
    #[cfg(unix)]
    #[test]
    fn a_file_moved_aside_that_cant_be_looked_at_is_reported() {
        let d = dir("copy-cleanup-unknown");
        let (path, aside) = (d.join("new.otf"), d.join("aside"));
        let mut to = create_held(&path).unwrap();
        to.write_all(b"part").unwrap();
        STAT_REFUSED.with(|c| c.set(true));
        let error = remove_incomplete(io::ErrorKind::StorageFull.into(), rustix::fs::CWD, (&path, &aside), &to, &Path::to_path_buf);
        STAT_REFUSED.with(|c| c.set(false));
        let held = aside.join("new.otf");
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert!(error.to_string().contains(&held.display().to_string()), "{error}");
        assert!(!path.exists(), "the name is free");
        assert_eq!(std::fs::read(&held).unwrap(), b"part");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The cleanup never moves the incomplete file over a file that is at the other name already: it
    /// leaves both and says where the incomplete one is.
    #[cfg(unix)]
    #[test]
    fn the_cleanup_of_a_failed_copy_replaces_no_file() {
        let d = dir("copy-cleanup-name-taken");
        let (path, aside) = (d.join("new.otf"), d.join("aside"));
        let mut to = create_held(&path).unwrap();
        to.write_all(b"part").unwrap();
        std::fs::write(&aside, b"theirs").unwrap();
        let failed = io::Error::from(io::ErrorKind::StorageFull);
        let error = remove_incomplete(failed, rustix::fs::CWD, (&path, &aside), &to, &Path::to_path_buf);
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert!(error.to_string().contains("new.otf"), "{error}");
        assert_eq!(std::fs::read(&aside).unwrap(), b"theirs");
        assert_eq!(std::fs::read(&path).unwrap(), b"part");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A link of that name, even one to nothing, is never replaced or written through.
    #[cfg(unix)]
    #[test]
    fn write_new_leaves_links_alone() {
        let d = dir("new-links");
        let target = d.join("target.otf");
        std::fs::write(&target, b"target").unwrap();
        std::os::unix::fs::symlink(&target, d.join("link.otf")).unwrap();
        std::os::unix::fs::symlink(d.join("nothing.otf"), d.join("dangling.otf")).unwrap();
        for name in ["link.otf", "dangling.otf"] {
            let r = write_new_with(&d.join(name), |f| f.write_all(b"new"));
            assert_eq!(r.map_err(|e| e.kind()), Err(io::ErrorKind::AlreadyExists), "{name}");
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"target");
        assert!(!d.join("nothing.otf").exists());
        let mut names: Vec<String> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        names.sort();
        assert_eq!(names, ["dangling.otf", "link.otf", "target.otf"], "no temporary file is left");
        let _ = std::fs::remove_dir_all(&d);
    }
}
