//! The version of a document's own file that the app last read or wrote. A save or an export that
//! nobody can answer a question about refuses to replace a file that another program changed since.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use serde_json::Value;

use super::access::{file_sha256, source_stamp};
use super::load::{entry_identity, links_in};
use super::reader::Source;
use super::save::Hashed;
use super::{folder_of, same_file};
use crate::{DocState, EngineError, Result, Session, SourceStamp};

/// The largest file whose contents are read again as it opens, in bytes.
const MAX_COMPARED: u64 = 64 << 20;

/// A version of a document's own file ([`DocState::own_file_at`]).
#[derive(Clone, Debug)]
pub struct OwnFile {
    path: String,
    /// The stamp of the version read or written. `None` when the file changed during the read.
    stamp: Option<SourceStamp>,
    /// The SHA-256 of its contents; `None` when it isn't known.
    digest: Option<[u8; 32]>,
    /// The file with `stamp` can hold other contents than those of `digest`, which decides when the file
    /// can be read.
    unverified: bool,
    /// Without a `digest`, a file with another change time counts as changed ([`Self::by_change_time`]).
    by_change_time: bool,
}

/// The stamp of the file at `path` now, also where automation may not read. `None` when no file is there.
fn current(path: &(impl AsRef<std::path::Path> + ?Sized)) -> Option<SourceStamp> {
    crate::file_access::unconfined(|| source_stamp(path))
}

/// The SHA-256 of what `bytes` gives; `None` when it fails. The open reports its own reads, so these report none.
fn sha256_of(mut bytes: impl std::io::Read) -> Option<[u8; 32]> {
    let mut hash = <sha2::Sha256 as sha2::Digest>::new();
    let mut hashed = Hashed { inner: &mut std::io::sink(), hash: &mut hash };
    vectorcraft_doc::cancel::quiet(|| std::io::copy(&mut bytes, &mut hashed)).ok()?;
    Some(sha2::Digest::finalize(hash).into())
}

/// The contents of a file on disk before a document is decoded from it ([`OwnFile::before_decoding`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Before {
    /// Their SHA-256.
    Read([u8; 32]),
    /// They could not be read.
    Unread,
    /// Nobody read them: the file is in memory, too large to compare, or of a format that no document keeps as
    /// its own file.
    NotTaken,
}

impl OwnFile {
    /// The version at `path` with `stamp` and contents with the SHA-256 `digest`.
    fn version(path: &str, stamp: Option<SourceStamp>, digest: Option<[u8; 32]>) -> Self {
        Self { path: path.to_string(), stamp, digest, unverified: false, by_change_time: false }
    }

    /// The version at `path` now, whose contents aren't read. `None` when no file is there.
    pub fn now(path: &str) -> Option<Self> {
        Some(Self::version(path, Some(current(path)?), None))
    }

    /// This version for a save that reads the file again when it finds another one there. While the contents of
    /// this version aren't known, a file with another change time counts as changed, also when it has the same
    /// size and time. On Unix every write and every change of the metadata sets that time.
    #[must_use]
    pub fn by_change_time(self) -> Self {
        Self { by_change_time: true, ..self }
    }

    /// [`Self::now`] with the contents, when they may be read: a later version with the same size and time is
    /// another one. A file that changes meanwhile counts as changed.
    pub fn now_with_contents(path: &str) -> Option<Self> {
        Self::read(path, current(path))
    }

    /// Records that the file at `path` changed during the read.
    pub(crate) fn changed_during_read(path: &str) -> Self {
        Self::version(path, None, None)
    }

    /// The version at `path` that was read when it had `stamp`.
    pub(crate) fn read(path: &str, stamp: Option<SourceStamp>) -> Option<Self> {
        let stamp = stamp?;
        let digest = (stamp.size <= MAX_COMPARED).then(|| file_sha256(path)).flatten();
        Some(Self::read_as(path, stamp, digest))
    }

    /// [`Self::read`] of contents with the SHA-256 `digest`.
    fn read_as(path: &str, stamp: SourceStamp, digest: Option<[u8; 32]>) -> Self {
        if current(path).is_none_or(|now| now != stamp || now.id != stamp.id) {
            return Self::changed_during_read(path);
        }
        Self::version(path, Some(stamp), digest)
    }

    /// The SHA-256 of the file on disk `input`, which [`Self::given`] takes. It is taken before a document is
    /// decoded from the file: a version that another program writes meanwhile, also with the same size and time,
    /// is another one.
    pub(crate) fn before_decoding(stamp: Option<SourceStamp>, input: Source<'_>) -> Before {
        use std::io::Read as _;

        let Source::File(file) = input else { return Before::NotTaken };
        if stamp.is_some() && file.len() > MAX_COMPARED {
            return Before::NotTaken;
        }
        // The reader takes the bytes held from an earlier read, and the first ones as they were at the open.
        let digest = if file.is_held_whole() {
            input.whole().ok().and_then(|held| sha256_of(held.reader(0)))
        } else {
            let head = file.head();
            // The rest comes from the open file: another one can be at its path by now.
            let rest = file.again_without_path();
            sha256_of(head.chain(Source::File(&rest).reader(head.len() as u64)))
        };
        digest.map_or(Before::Unread, Before::Read)
    }

    /// The version at `path` that `input` holds, the bytes a document was read from. They tell the version:
    /// the file can be a newer one by the time `stamp` was taken, or now when there is no `stamp`. `before` is
    /// what [`Self::before_decoding`] gave.
    pub(crate) fn given(path: &str, stamp: Option<SourceStamp>, input: Source<'_>, before: Before) -> Option<Self> {
        if matches!(input, Source::File(_)) {
            return Some(match (before, stamp) {
                (Before::Read(digest), Some(stamp)) => Self::read_as(path, stamp, Some(digest)),
                // The stamp of now can be that of a newer version, so only the contents tell.
                (Before::Read(digest), None) => {
                    let read = current(path).map(|now| Self { unverified: true, ..Self::read_as(path, now, Some(digest)) });
                    read.unwrap_or_else(|| Self::changed_during_read(path))
                }
                (Before::NotTaken, Some(stamp)) => Self::read_as(path, stamp, None),
                (Before::NotTaken, None) | (Before::Unread, _) => Self::changed_during_read(path),
            });
        }
        let file = Self::read(path, Some(stamp.or_else(|| current(path))?))?;
        if file.stamp.is_none() {
            return Some(file);
        }
        let Some(digest) = sha256_of(input.reader(0)).filter(|digest| file.digest.is_none_or(|there| there == *digest)) else {
            return Some(Self::changed_during_read(path));
        };
        Some(Self { unverified: file.digest.is_none(), digest: Some(digest), ..file })
    }

    /// The version at `path` that a write left, with the `size` and time (`modified`) of the file
    /// written and the SHA-256 of the bytes written, when it is known.
    pub fn written(path: &str, size: u64, modified: Option<SystemTime>, digest: Option<[u8; 32]>) -> Self {
        Self::version(path, Some(SourceStamp::new(size, modified)), digest)
    }

    /// The version at `path` that a write of bytes with the SHA-256 `digest` just left. `None` when no
    /// file is there.
    pub fn just_written(path: &str, digest: [u8; 32]) -> Option<Self> {
        // Another program may have replaced the file already: only the contents tell.
        let stamp = SourceStamp { id: None, ..current(path)? };
        Some(Self::version(path, Some(stamp), Some(digest)))
    }

    /// The path of the file, as the document names it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Whether `target` names this file, also through `..` or a link.
    pub fn is_at(&self, target: &str) -> bool {
        self.path == target || same_file(&self.path, target)
    }

    /// The hard links and symbolic links to this file in the folders of `paths`, spelled as an export spells
    /// the files that it writes beside those paths. A folder where automation may not write is not searched.
    pub fn links_beside<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut folders: BTreeSet<&str> = paths.into_iter().map(folder_of).collect();
        folders.retain(|folder| crate::file_access::check_write_unguarded(if folder.is_empty() { "." } else { folder }).is_ok());
        folders.into_iter().flat_map(|folder| links_in(folder, &self.path)).collect()
    }

    /// Refuses a write over the file when another program changed it since this version
    /// ([`Self::changed`]).
    pub fn check(&self) -> Result<()> {
        self.check_at(&self.path)
    }

    /// [`Self::check`] for a write to `path`, which led to this file before: another program may have put
    /// another file there since, for example in the place of a hard link.
    pub fn check_at(&self, path: &(impl AsRef<std::path::Path> + ?Sized)) -> Result<()> {
        if self.changed_at(path.as_ref()) { Err(EngineError::ChangedOnDisk) } else { Ok(()) }
    }

    /// Whether another program changed the file since this version. A file that is gone, or that has
    /// the same contents under another time, has not changed. Neither has one that automation may not
    /// write: the writer refuses it, and no answer tells the state of the file.
    pub fn changed(&self) -> bool {
        self.changed_at(self.path.as_ref())
    }

    /// [`Self::changed`] for the file at `path`.
    fn changed_at(&self, path: &std::path::Path) -> bool {
        // Automation may write to a folder that it may not read: only the comparison leaves this function.
        self.changed_from(path, || crate::file_access::unconfined(|| file_sha256(path)))
    }

    /// [`Self::changed_at`] with the SHA-256 that `contents` takes of the file now; `None` when it can't, or
    /// when the file changes meanwhile.
    fn changed_from(&self, path: &std::path::Path, contents: impl FnOnce() -> Option<[u8; 32]>) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if crate::file_access::check_write_unrecorded(path).is_err() {
            return false;
        }
        let Some(now) = current(path) else { return false };
        let Some(stamp) = self.stamp else { return true };
        if !self.unverified && now == stamp && now.id.is_some() && now.id == stamp.id {
            return false;
        }
        if now.size != stamp.size {
            return true;
        }
        if let Some(digest) = self.digest {
            if let Some(contents) = contents() {
                return digest != contents;
            }
            // Another program can have written the file while it was read.
            if current(path).is_none_or(|later| later != now || later.id != now.id) {
                return true;
            }
        }
        // The contents are not known: another file has another device or inode, the first two numbers of its id.
        let other_id = |(now, was): ([u64; 4], [u64; 4])| if self.by_change_time { now != was } else { now[..2] != was[..2] };
        now != stamp || now.id.zip(stamp.id).is_some_and(other_id)
    }
}

/// Whether the paths have the same text or their entries have the same identity.
/// A symbolic link at either path is compared as an entry itself.
pub fn one_file(a: &str, b: &str) -> bool {
    a == b || matches!((entry_identity(a.as_ref()), entry_identity(b.as_ref())), (Some(a), Some(b)) if a == b)
}

/// The version of a document's own file: the one the document was read from, or the one written since.
/// The document shares what was written with its copies and with its writes in the background: a write
/// behind another one compares the file with what that one wrote. What was read belongs to the art, so
/// each copy keeps its own, and a rollback brings back the version its art came from.
#[derive(Clone, Debug, Default)]
pub struct OwnFileCell {
    /// The version read, with its place in the order of the versions.
    read: (u64, Option<OwnFile>),
    /// The version written last, with its place in that order. The count goes on when a version is read.
    written: Arc<Mutex<Written>>,
}

/// What the copies of an [`OwnFileCell`] share.
#[derive(Debug, Default)]
struct Written {
    /// The place of the newest version, read or written.
    newest: u64,
    at: u64,
    file: Option<OwnFile>,
}

impl OwnFileCell {
    /// The version it holds: the one read or the one written, whichever came later.
    pub fn get(&self) -> Option<OwnFile> {
        let written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if written.at > self.read.0 { written.file.clone() } else { self.read.1.clone() }
    }

    /// Records the version that was written, for the document and for each copy and write that shares it.
    pub fn set(&self, file: OwnFile) {
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        written.newest += 1;
        written.at = written.newest;
        written.file = Some(file);
    }

    /// Records the version that the document's art was read from, for this document alone.
    pub(crate) fn note_read(&mut self, file: Option<OwnFile>) {
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        written.newest += 1;
        self.read = (written.newest, file);
    }
}

impl DocState {
    /// The version of the document's own file that the app last read or wrote; `None` when it isn't known.
    pub fn own_file(&self) -> Option<OwnFile> {
        self.own_file.get().filter(|file| self.path.as_deref() == Some(file.path()))
    }

    /// [`Self::own_file`] when `target` names that file ([`OwnFile::is_at`]).
    pub fn own_file_at(&self, target: &str) -> Option<OwnFile> {
        self.own_file().filter(|file| file.is_at(target))
    }

    /// The cell that holds [`Self::own_file`], for a write in the background.
    pub fn own_file_cell(&self) -> OwnFileCell {
        self.own_file.clone()
    }
}

impl Session {
    /// Records that the app wrote the version `written` of `target` for document `uid`, when that is the
    /// document's own file.
    pub fn note_own_file(&mut self, uid: u64, target: &str, written: OwnFile) {
        let Some(st) = self.document_mut(uid) else { return };
        let Some(own) = st.path.clone().filter(|own| own == target || same_file(own, target)) else { return };
        // The writes that wait for the file the document had before go on comparing that one.
        if st.own_file.get().is_some_and(|file| file.path != own) {
            st.own_file = OwnFileCell::default();
        }
        st.own_file.set(OwnFile { path: own, ..written });
    }
}

/// The document's own file while a command writes the front document ([`over_own_file_at`]) or an app
/// writes over it ([`comparing_own_file`]).
struct Writing {
    /// The version the app last read or wrote, also one that the command wrote.
    file: OwnFile,
    /// The command wrote it.
    written: bool,
    /// The content was copied into the file itself, which another program can write at the same time.
    #[cfg(not(target_arch = "wasm32"))]
    copied: bool,
    /// The paths that led to it and that were not written yet, each with the version known then.
    #[cfg(not(target_arch = "wasm32"))]
    reached: Vec<(String, OwnFile)>,
}

impl Writing {
    fn over(file: OwnFile) -> Self {
        Self {
            file,
            written: false,
            #[cfg(not(target_arch = "wasm32"))]
            copied: false,
            #[cfg(not(target_arch = "wasm32"))]
            reached: Vec::new(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Writing {
    /// The version that a write to `path` may replace: the one known now when `path` leads to the file, else
    /// the one that was known when it did earlier in the command. `None` when it never led there.
    fn replaceable(&mut self, path: &str) -> Option<OwnFile> {
        let file = if self.file.is_at(path) {
            self.file.clone()
        } else {
            let named = self.reached.iter().find(|(reached, _)| reached == path);
            // The folder can spell the name another way than the export does.
            named.or_else(|| self.reached.iter().find(|(reached, _)| one_file(reached, path)))?.1.clone()
        };
        self.reached.retain(|(reached, _)| reached != path);
        self.reached.push((path.to_string(), file.clone()));
        Some(file)
    }

    /// Stops comparing the file at `path`, unless it leads to the document's file again.
    fn forget(&mut self, path: &str) {
        self.reached.retain(|(reached, _)| !one_file(reached, path));
    }
}

thread_local! {
    static WRITING: RefCell<Option<Writing>> = const { RefCell::new(None) };
}

/// Ends the comparison when the write ends, also by a panic, and goes on with the one around it.
struct EndWriting(Option<Writing>);

impl Drop for EndWriting {
    fn drop(&mut self) {
        WRITING.set(self.0.take());
    }
}

/// Runs `write`, an app's own write to `path` over `file`, a document's own file that nobody can be asked
/// about. The writers here ([`super::write_file_with`], [`super::write_save_file`], [`write_atomic`])
/// compare the file again just before they replace it, and refuse when another program changed it, or put
/// another file at `path`, which led to `file` before. The version comes back that they put in place, also
/// when they failed after that.
#[cfg_attr(target_arch = "wasm32", expect(unused_variables, unused_mut, reason = "the web replaces no files"))]
pub fn comparing_own_file<T>(file: Option<OwnFile>, path: &str, write: impl FnOnce() -> T) -> (T, Option<OwnFile>) {
    let Some(file) = file else { return (write(), None) };
    #[cfg(not(target_arch = "wasm32"))]
    let reached = (path.to_string(), file.clone());
    let mut writing = Writing::over(file);
    #[cfg(not(target_arch = "wasm32"))]
    writing.reached.push(reached);
    let _end = EndWriting(WRITING.replace(Some(writing)));
    let out = write();
    (out, WRITING.take().filter(|writing| writing.written).map(|writing| writing.file))
}

/// Writes and flushes `bytes` to a temporary file before renaming it over `path`. A failure while writing
/// or flushing the temporary file leaves the original file unchanged. Where a rename is unavailable, the
/// writer copies the content into the destination itself. A failed copy can leave the destination cut short.
/// The writer keeps both versions on disk, beside the destination when possible, and names them in the error.
/// This also applies to the apps' own writers. The writer leaves a read-only file as it is
/// ([`super::refuse_read_only`]). Under [`comparing_own_file`] it keeps a version that another program wrote.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    // A path without Unicode text can lead to the document's own file through a symbolic link in either path.
    // When both paths resolve to the same target, the writer uses the document's path and follows its links.
    let followed = if path.to_str().is_none() { path.canonicalize().ok() } else { None };
    let file = followed.as_ref().and_then(|_| WRITING.with_borrow(|writing| writing.as_ref().map(|writing| writing.file.clone())));
    let target = file.as_ref().and_then(|file| std::path::Path::new(file.path()).canonicalize().ok());
    let own = file.as_ref().filter(|_| target == followed).map(OwnFile::path);
    // Another hard link to the document's own file gets the bytes itself, after the same comparison.
    let identity = |path: &Option<std::path::PathBuf>| entry_identity(path.as_deref()?);
    let linked = file.as_ref().filter(|_| own.is_none() && identity(&followed).is_some_and(|id| identity(&target) == Some(id)));
    let name = own.or_else(|| followed.as_deref().unwrap_or(path).to_str());
    if let Some(name) = name
        && may_replace(name).map_err(std::io::Error::other)?
    {
        return super::write_file_with(name, &mut |w| w.write_all(bytes)).map_err(std::io::Error::other);
    }
    let name = path.to_string_lossy();
    let same = || linked.map_or(Ok(()), |file| file.check_at(path));
    let writable = || super::access::refuse_read_only_file(&name, path).and_then(|()| same()).map_err(std::io::Error::other);
    writable()?;
    let copied = std::cell::Cell::new(None);
    let before_replace = BeforeReplace { check: writable, own: linked.is_some(), copied: &copied };
    let written = vectorcraft_format::write_atomic_with_check(path, |f| std::io::Write::write_all(f, bytes), before_replace);
    // Content that is copied into a hard link is also the content of the document's own file, unless another
    // file is there by now.
    if written.as_ref().map_or_else(vectorcraft_format::put_in_place, |()| true)
        && let (Some(file), Some(metadata)) = (linked, copied.take())
    {
        let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(bytes).into();
        if crate::file_access::unconfined(|| file_sha256(file.path())) == Some(digest) {
            replaced(file.path(), &metadata, digest);
        }
    }
    written
}

/// The last `check` of a write, whose path leads or led to the document's own file when `own`
/// ([`may_replace`]), and the metadata of that file once the content is `copied` into it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct BeforeReplace<'a, C> {
    pub(super) check: C,
    pub(super) own: bool,
    pub(super) copied: &'a std::cell::Cell<Option<std::fs::Metadata>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<C: Fn() -> std::io::Result<()>> vectorcraft_format::Replacing for BeforeReplace<'_, C> {
    fn check(&self) -> std::io::Result<()> {
        (self.check)()
    }

    fn copied(&self, destination: &std::fs::File) {
        self.copied.set(destination.metadata().ok());
        if self.own {
            WRITING.with_borrow_mut(|writing| {
                if let Some(writing) = writing {
                    writing.copied = true;
                }
            });
        }
    }
}

/// Runs `write`, a command that writes the front document to files. The engine's writers refuse to
/// replace the document's own file there when another program changed it, whichever name the command
/// gives the file. The version it writes is the document's. A `path` in the command's `params` that leads
/// to the file is compared as that file also when it leads to another one once the document is encoded.
pub(crate) fn over_own_file_at(s: &mut Session, params: &Value, write: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
    over_own_file(s, |s| {
        if let Some(path) = params.get("path").and_then(Value::as_str) {
            will_write(path);
        }
        write(s)
    })
}

/// Notes, before the document is encoded, that the command writes the file at `path`: when it is the one
/// of [`over_own_file_at`], [`may_replace`] compares the file at `path` also once another one is there.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn will_write(path: &str) {
    WRITING.with_borrow_mut(|writing| writing.as_mut().and_then(|writing| writing.replaceable(path)));
}

/// The web replaces no files.
#[cfg(target_arch = "wasm32")]
pub(super) fn will_write(_: &str) {}

/// [`will_write`] for the files that the command writes into the folders of `paths` under names that are known
/// only once the document is encoded: each link there to the file of [`over_own_file_at`] is noted.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn will_write_beside<'a>(paths: impl IntoIterator<Item = &'a str>) {
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut() {
            let links = writing.file.links_beside(paths);
            writing.reached.retain(|(reached, _)| !links.contains(reached));
            writing.reached.extend(links.into_iter().map(|link| (link, writing.file.clone())));
        }
    });
}

/// The web replaces no files.
#[cfg(target_arch = "wasm32")]
pub(crate) fn will_write_beside<'a>(_: impl IntoIterator<Item = &'a str>) {}

/// Refuses to write the files at `paths`, before the first of them is written, when one of them is read-only
/// ([`super::refuse_read_only`]), or leads to the file of [`over_own_file_at`] and another program changed it
/// ([`may_replace`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check_replaceable<'a>(paths: impl IntoIterator<Item = &'a str>) -> Result<()> {
    paths.into_iter().try_for_each(|path| {
        super::refuse_read_only(path)?;
        may_replace(path).map(drop)
    })
}

/// The web replaces no files.
#[cfg(target_arch = "wasm32")]
pub(crate) fn check_replaceable<'a>(_: impl IntoIterator<Item = &'a str>) -> Result<()> {
    Ok(())
}

/// [`over_own_file_at`] without the command's path.
fn over_own_file(s: &mut Session, write: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
    let own = s.active().and_then(|st| Some((st.uid, st.own_file()?)));
    let Some((uid, file)) = own.filter(|_| WRITING.with_borrow(Option::is_none)) else { return write(s) };
    let _end = EndWriting(None);
    WRITING.set(Some(Writing::over(file)));
    let out = write(s);
    if let Some(Writing { file, written: true, .. }) = WRITING.take() {
        // Also when the command failed at a later file.
        let path = file.path.clone();
        s.note_own_file(uid, &path, file);
    }
    out
}

/// Whether `path` leads to the file of [`over_own_file_at`], or did earlier in the command; an error when
/// another program changed the file at `path`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn may_replace(path: &str) -> Result<bool> {
    let file = WRITING.with_borrow_mut(|writing| writing.as_mut().and_then(|writing| writing.replaceable(path)));
    let Some(file) = file else { return Ok(false) };
    file.check_at(path)?;
    Ok(true)
}

/// An error when the file at `now` is another version than the one that [`may_replace`] allowed to replace at
/// `path`. `now` is that path, or where the file is since its folder moved.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn unchanged_at(path: &str, now: &str) -> Result<()> {
    let file = WRITING.with_borrow(|writing| {
        let writing = writing.as_ref()?;
        Some(writing.reached.iter().find(|(reached, _)| reached == path).map_or(&writing.file, |(_, file)| file).clone())
    });
    file.map_or(Ok(()), |file| file.check_at(now))
}

/// Records that the file at `path` was written, when it is the one of [`over_own_file_at`]: `metadata` is
/// that of the file written and `digest` the SHA-256 of its bytes.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn replaced(path: &str, metadata: &std::fs::Metadata, digest: [u8; 32]) {
    WRITING.with_borrow_mut(|writing| {
        let Some(writing) = writing.as_mut() else { return };
        // The file written in the place of a hard link is another one than the document's own.
        writing.forget(path);
        let copied = std::mem::take(&mut writing.copied);
        if writing.file.is_at(path) {
            writing.file = OwnFile { unverified: copied, ..OwnFile::version(&writing.file.path, Some(SourceStamp::of(metadata)), Some(digest)) };
            writing.written = true;
        }
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use serde_json::json;

    use super::super::access::{write_file, write_file_with};
    use super::*;

    /// A document with an own file that the app wrote, and that file's path.
    fn saved(folder: &vectorcraft_testkit::TempDir) -> Result<(Session, String)> {
        let path = folder.join("own.svg").to_string_lossy().to_string();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 50, "height": 50}))?;
        s.execute("document.save", &json!({"path": path}))?;
        Ok((s, path))
    }

    #[test]
    fn one_file_matches_paths_without_following_symbolic_links() {
        let folder = vectorcraft_testkit::TempDir::new("one-file");
        let a = folder.join("a");
        let b = folder.join("b");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let a = a.to_str().unwrap();
        assert!(one_file(a, a));
        assert!(!one_file(a, b.to_str().unwrap()));

        #[cfg(any(unix, windows))]
        {
            let hard_link = folder.join("hard-link");
            std::fs::hard_link(a, &hard_link).unwrap();
            assert!(one_file(a, hard_link.to_str().unwrap()));

            let link = folder.join("link");
            #[cfg(unix)]
            std::os::unix::fs::symlink(a, &link).unwrap();
            #[cfg(windows)]
            if let Err(error) = std::os::windows::fs::symlink_file(a, &link) {
                const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
                assert_eq!(error.raw_os_error(), Some(ERROR_PRIVILEGE_NOT_HELD), "{error}");
                return;
            }
            let link = link.to_str().unwrap();
            assert!(one_file(link, link));
            assert!(!one_file(link, a));
            assert!(!one_file(a, link));
            if std::fs::File::open(folder.join("A")).is_ok() {
                assert!(one_file(link, folder.join("LINK").to_str().unwrap()));
            }
        }
    }

    #[test]
    fn a_file_changed_during_read_stays_changed_with_its_original_stamp() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-read");
        let path = folder.join("own.svg").to_string_lossy().into_owned();
        let original = b"original";
        std::fs::write(&path, original).unwrap();
        let stamp = source_stamp(&path).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, b"another version").unwrap();
        let read = OwnFile::read(&path, Some(stamp)).unwrap();
        std::fs::write(&path, original).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        assert_eq!(source_stamp(&path), Some(stamp));
        assert!(matches!(read.check(), Err(EngineError::ChangedOnDisk)));
    }

    /// Another program puts a version with the same size and time in the place of the file that a document
    /// is read from: the document's version is the one that was read.
    #[test]
    fn a_file_read_in_parts_is_known_by_the_bytes_that_were_read() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-open-file");
        let path = folder.join("own.svg").to_string_lossy().into_owned();
        std::fs::write(&path, b"older").unwrap();
        let digest = file_sha256(&path);
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        let file = super::super::reader::OpenFile::open(std::path::Path::new(&path)).unwrap();
        let newer = folder.join("newer.svg");
        std::fs::write(&newer, b"newer").unwrap();
        std::fs::File::options().write(true).open(&newer).unwrap().set_modified(modified).unwrap();
        std::fs::rename(&newer, &path).unwrap();
        // Where a file has no id, the stamp of the newer version is the one of the version read.
        let stamp = current(&path);
        let before = OwnFile::before_decoding(stamp, Source::File(&file));
        let read = OwnFile::given(&path, stamp, Source::File(&file), before).unwrap();
        assert!(digest.is_some());
        assert_eq!(read.digest, digest);
    }

    /// Writes `bytes` into the file at `path`, which keeps its modification time.
    fn edit_in_place(path: &str, bytes: &[u8]) -> std::io::Result<()> {
        let modified = std::fs::metadata(path)?.modified()?;
        std::fs::write(path, bytes)?;
        std::fs::File::options().write(true).open(path)?.set_modified(modified)
    }

    /// An edit in place that keeps the size and the time counts as a change for a version whose contents are known,
    /// and by its change time for a save that compares the contents again. For that save another change of the
    /// metadata counts too.
    #[cfg(unix)]
    #[test]
    fn an_edit_that_keeps_the_time_is_told_by_the_change_time() {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = vectorcraft_testkit::TempDir::new("own-file-change-time");
        let path = folder.join("own.svg").to_string_lossy().into_owned();
        std::fs::write(&path, b"older").unwrap();
        let file = OwnFile::now(&path).unwrap();
        let versions = [file.clone(), file.by_change_time(), OwnFile::now_with_contents(&path).unwrap().by_change_time()];
        let changed = || versions.each_ref().map(OwnFile::changed);
        let until_change_time_moves = |change: &dyn Fn()| vectorcraft_testkit::edit_until_change_time_moves(std::path::Path::new(&path), change);
        assert_eq!(changed(), [false, false, false]);
        assert!(
            until_change_time_moves(&|| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap()),
            "the file system gives a changed file another change time"
        );
        assert_eq!(changed(), [false, true, false], "only the metadata changed");
        assert!(until_change_time_moves(&|| edit_in_place(&path, b"newer").unwrap()), "the file system gives a changed file another change time");
        assert_eq!(changed(), [false, true, true], "the contents changed");
    }

    /// Another program edits a file in place while it is decoded, past the first bytes that the open holds, and
    /// keeps its size and time: the document's version is the one before the edit.
    #[test]
    fn an_edit_in_place_during_the_decoding_is_another_version() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-edited");
        let path = folder.join("own.svg").to_string_lossy().into_owned();
        let older = vec![b'a'; vectorcraft_doc::source::HEAD + 9];
        let newer = [&older[..older.len() - 1], b"b"].concat();
        for stamped in [true, false] {
            std::fs::write(&path, &older).unwrap();
            let stamp = current(&path).filter(|_| stamped);
            let file = super::super::reader::OpenFile::open(std::path::Path::new(&path)).unwrap();
            let before = OwnFile::before_decoding(stamp, Source::File(&file));
            assert_eq!(before, Before::Read(file_sha256(&path).unwrap()), "the whole file counts");
            let given = |before| OwnFile::given(&path, stamp, Source::File(&file), before).unwrap();
            assert!(!given(before).changed(), "stamped: {stamped}");
            assert!(given(Before::Unread).changed(), "stamped: {stamped}");
            assert_eq!(given(Before::NotTaken).changed(), !stamped, "the stamp tells, when there is one");
            edit_in_place(&path, &newer).unwrap();
            assert!(given(before).changed(), "stamped: {stamped}");
        }
    }

    /// Another program edits an SVG in place once File › Open has read it, and keeps its size and time: the
    /// document that opens does not take the newer contents for its own.
    #[test]
    fn a_file_edited_while_it_opens_is_changed() {
        use super::super::{ReadFrom, open_read, read_open_file_for_open};

        let folder = vectorcraft_testkit::TempDir::new("own-file-opening");
        let path = folder.join("own.svg").to_string_lossy().into_owned();
        let older = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="20" height="10"/></svg>"#;
        let newer = older.replace("width=\"20\"", "width=\"30\"");
        for stamped in [true, false] {
            std::fs::write(&path, older).unwrap();
            let stamp = current(&path).filter(|_| stamped);
            let file = super::super::reader::OpenFile::open(std::path::Path::new(&path)).unwrap();
            let edited = std::rc::Rc::new(std::cell::Cell::new(false));
            let (seen, edits, to) = (edited.clone(), path.clone(), newer.clone());
            let sink: crate::cancel::ProgressSink = std::rc::Rc::new(move |_, _, what| {
                if what == vectorcraft_doc::source::READ_STEP && !seen.replace(true) {
                    edit_in_place(&edits, to.as_bytes()).unwrap();
                }
            });
            let from = ReadFrom { path: Some(path.clone()), stamp };
            let read = crate::cancel::scope(&crate::cancel::CancelToken::new(), Some(sink), || {
                read_open_file_for_open("own.svg", &file, from, &json!({}), false, false, false)
            });
            let mut session = Session::new();
            open_read(&mut session, read.unwrap()).unwrap();
            assert!(edited.get(), "the file is edited as it is read");
            assert!(session.active().unwrap().own_file().unwrap().changed(), "stamped: {stamped}");
        }
    }

    /// Another program writes the file while its contents are read for the comparison, which stops the read:
    /// the file has changed. A file that can't be read is compared by its size and time.
    #[test]
    fn a_file_written_while_it_is_compared_has_changed() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-compared");
        let path = folder.join("own.svg").to_string_lossy().into_owned();
        std::fs::write(&path, b"ours").unwrap();
        let written = OwnFile::just_written(&path, file_sha256(&path).unwrap()).unwrap();
        assert!(!written.changed_from(path.as_ref(), || None));
        assert!(written.changed_from(path.as_ref(), || {
            std::fs::write(&path, "another program's version").unwrap();
            None
        }));
    }

    /// Another program writes the file while the export is encoded: its version stays.
    #[test]
    fn a_version_written_during_the_encoding_is_kept() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-late");
        let (mut s, path) = saved(&folder).unwrap();
        let r = over_own_file(&mut s, |_| {
            write_file_with(&path, &mut |w| {
                w.write_all(b"export")?;
                std::fs::write(&path, "another program's version")
            })?;
            Ok(Value::Null)
        });
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "another program's version");
    }

    /// Another program moves the folder within the write folder and changes the file while the export is
    /// encoded: its version stays.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_version_written_in_a_moved_folder_is_kept() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-moved");
        let (inside, moved) = (folder.join("inside"), folder.join("moved"));
        std::fs::create_dir(&inside).unwrap();
        let path = inside.join("own.svg").to_string_lossy().into_owned();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        s.execute("document.save", &json!({"path": path})).unwrap();
        let root: &std::path::Path = &folder;
        let roots = crate::file_access::AutomationRoots::new(&[root], &[root]).unwrap();
        let r = crate::file_access::confine(roots.as_ref(), || {
            over_own_file(&mut s, |_| {
                write_file_with(&path, &mut |w| {
                    w.write_all(b"export")?;
                    std::fs::rename(&inside, &moved)?;
                    std::fs::write(moved.join("own.svg"), "another program's version")
                })?;
                Ok(Value::Null)
            })
        });
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
        assert_eq!(std::fs::read_to_string(moved.join("own.svg")).unwrap(), "another program's version");
    }

    /// Another program puts its file in the place of a hard link to the document's file, before or while the
    /// writer of an export through that link runs: its file stays.
    #[test]
    fn a_file_put_in_the_place_of_a_hard_link_is_kept() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-hard-link");
        let (mut s, own) = saved(&folder).unwrap();
        let link = folder.join("link.svg").to_string_lossy().to_string();
        let replace_link = || std::fs::remove_file(&link).and_then(|()| std::fs::write(&link, "another program's version"));
        for staged in [false, true] {
            let _ = std::fs::remove_file(&link);
            std::fs::hard_link(&own, &link).unwrap();
            let r = over_own_file_at(&mut s, &json!({"path": link}), |_| {
                if staged {
                    write_file_with(&link, &mut |w| {
                        w.write_all(b"export")?;
                        replace_link()
                    })?;
                } else {
                    replace_link().unwrap();
                    write_file(&link, b"export")?;
                }
                Ok(Value::Null)
            });
            assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "staged: {staged}, {r:?}");
            assert_eq!(std::fs::read_to_string(&link).unwrap(), "another program's version", "staged: {staged}");
        }
    }

    /// The names that an export gives its files after the encoding can be hard links to the document's file:
    /// another program's file in the place of one stays, and none of the export's files is written. An export
    /// in another format over the link is refused, and the document's file stays.
    #[test]
    fn a_file_put_in_the_place_of_an_artboards_hard_link_is_kept() {
        const OTHER: &str = "another program's version";
        let folder = vectorcraft_testkit::TempDir::new("own-file-artboard-link");
        let (mut s, own) = saved(&folder).unwrap();
        s.execute("artboard.new", &json!({"x": 100, "y": 0, "width": 50, "height": 50})).unwrap();
        let export = json!({"path": folder.join("sheet.png").to_string_lossy(), "format": "png", "useArtboards": true, "range": "all"});
        let files = s.execute("document.export", &export).unwrap()["files"].clone();
        let [first, link] = [0, 1].map(|i| files[i].as_str().expect("a file per artboard").to_string());
        for path in [&first, &link] {
            std::fs::remove_file(path).unwrap();
        }
        std::fs::hard_link(&own, &link).unwrap();
        let late = link.clone();
        let encoding = std::rc::Rc::new(move |_, _, _: &str| {
            std::fs::remove_file(&late).and_then(|()| std::fs::write(&late, OTHER)).unwrap();
        });
        let r = crate::cancel::scope(&crate::cancel::CancelToken::new(), Some(encoding), || s.execute("document.export", &export));
        assert_eq!(std::fs::read_to_string(&link).unwrap(), OTHER, "{r:?}");
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
        assert!(!std::fs::exists(&first).unwrap(), "the first file is not written");
        std::fs::remove_file(&link).unwrap();
        std::fs::hard_link(&own, &link).unwrap();
        let before = std::fs::read(&own).unwrap();
        let refused = s.execute("document.export", &export).unwrap_err().to_string();
        assert!(refused.contains("would replace the drawing with another format"), "{refused}");
        assert_eq!([&own, &link].map(|path| std::fs::read(path).unwrap()), [before.clone(), before], "the document's file stays");
        s.execute("document.save", &json!({})).unwrap();
    }

    /// Save for Web leaves a version of the document's file that another program wrote, also one that it puts in
    /// the place of a hard link with the name of a page's image while the image is encoded.
    #[test]
    fn a_web_export_keeps_another_programs_version() {
        const OTHER: &str = "another program's version";
        let folder = vectorcraft_testkit::TempDir::new("own-file-web");
        let (mut s, own) = saved(&folder).unwrap();
        std::fs::create_dir(folder.join("images")).unwrap();
        let (page, link) = (folder.join("page.html"), folder.join("images/page.gif"));
        std::fs::hard_link(&own, &link).unwrap();
        let late = link.clone();
        // Called for each file once all of them are encoded.
        s.replace_check = Some(Arc::new(move |path| {
            if std::path::Path::new(path) == late {
                std::fs::remove_file(&late).and_then(|()| std::fs::write(&late, OTHER)).unwrap();
            }
            false
        }));
        let r = s.execute("document.exportForWeb", &json!({"path": page.to_string_lossy(), "output": "html"}));
        assert_eq!(std::fs::read_to_string(&link).unwrap(), OTHER, "{r:?}");
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
        assert!(!std::fs::exists(&page).unwrap(), "the page is not written");
        s.replace_check = None;
        std::fs::write(&own, OTHER).unwrap();
        for id in ["document.exportForWeb", "document.exportForWeb.saveColorTable"] {
            let r = s.execute(id, &json!({"path": own, "format": "gif"}));
            assert_eq!(std::fs::read_to_string(&own).unwrap(), OTHER, "{id}: {r:?}");
            assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{id}: {r:?}");
        }
        // The refusal comes before the question whether to replace the file.
        s.replace_check = Some(Arc::new(|_| true));
        let r = s.execute("document.exportForWeb", &json!({"path": own, "format": "gif"}));
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
    }

    /// Hard links and symbolic links to the file are found in the folders of the paths, other files are not.
    #[cfg(unix)]
    #[test]
    fn links_beside_a_path_are_found_where_writing_is_allowed() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-links-beside");
        let own = folder.join("own.svg");
        for name in ["out", "in"] {
            std::fs::create_dir(folder.join(name)).unwrap();
        }
        std::fs::write(&own, "own").unwrap();
        std::fs::write(folder.join("out/other.svg"), "other").unwrap();
        for link in ["out/symbolic.svg", "in/symbolic.svg"] {
            std::os::unix::fs::symlink(&own, folder.join(link)).unwrap();
        }
        let file = OwnFile::now(own.to_str().unwrap()).unwrap();
        let at = |name: &str| folder.join(name).to_string_lossy().to_string();
        let paths = [at("out/sheet.png"), at("in/sheet.png")];
        let links = || {
            let mut links = file.links_beside(paths.iter().map(String::as_str));
            links.sort();
            links
        };
        assert_eq!(links(), [at("in/symbolic.svg"), at("out/symbolic.svg")]);
        std::fs::hard_link(&own, folder.join("out/hard.svg")).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[&folder.join("in")], &[&folder.join("out")]).unwrap();
        assert_eq!(crate::file_access::confine(roots.as_ref(), links), [at("out/hard.svg"), at("out/symbolic.svg")]);
    }

    /// A hard link that is gone by the time it is written, and one that the command writes twice, are no
    /// other program's version.
    #[test]
    fn exports_through_a_hard_link_go_on_without_another_programs_file() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-hard-link-free");
        let (mut s, own) = saved(&folder).unwrap();
        let link = folder.join("link.svg").to_string_lossy().to_string();
        std::fs::hard_link(&own, &link).unwrap();
        over_own_file_at(&mut s, &json!({"path": link}), |_| {
            std::fs::remove_file(&link).unwrap();
            write_file(&link, b"first")?;
            write_file(&link, b"second")?;
            Ok(Value::Null)
        })
        .unwrap();
        assert_eq!(std::fs::read(&link).unwrap(), b"second");
        s.execute("document.save", &json!({})).unwrap();
    }

    /// A command writes the document's file before a hard link to it, which still leads to the version from before:
    /// that is no other program's version. A file that another program puts in the link's place is one.
    #[test]
    fn a_hard_link_written_after_the_file_is_compared_with_the_version_before() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-hard-link-later");
        let (mut s, own) = saved(&folder).unwrap();
        let link = folder.join("link.svg").to_string_lossy().to_string();
        for (theirs, kept) in [(false, "the link"), (true, "another program's version")] {
            let _ = std::fs::remove_file(&link);
            std::fs::hard_link(&own, &link).unwrap();
            let r = over_own_file(&mut s, |_| {
                will_write_beside([link.as_str()]);
                write_file(&own, b"the document's file")?;
                if theirs {
                    std::fs::remove_file(&link).and_then(|()| std::fs::write(&link, kept)).unwrap();
                }
                write_file(&link, b"the link")?;
                Ok(Value::Null)
            });
            assert_eq!(matches!(r, Err(EngineError::ChangedOnDisk)), theirs, "{r:?}");
            assert_eq!(std::fs::read_to_string(&link).unwrap(), kept);
            assert_eq!(std::fs::read_to_string(&own).unwrap(), "the document's file");
        }
    }

    /// Another program changed the document's file, which an export writes after another file: neither is written.
    #[test]
    fn an_export_of_several_files_compares_them_before_it_writes_the_first() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-several");
        let path = folder.join("Poster.svg").to_string_lossy().into_owned();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 40, "height": 40, "artboards": 2})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let enc = super::super::Encoded { files: vec![(None, b"main".to_vec()), (Some(1), b"board".to_vec())], ..Default::default() };
        let files: Vec<String> = enc.named(&doc, &path).into_iter().map(|(p, _)| p).collect();
        let [first, own] = files.as_slice() else { panic!("two files: {files:?}") };
        s.execute("document.save", &json!({"path": own})).unwrap();
        std::fs::write(own, "another program's version").unwrap();
        let r = over_own_file(&mut s, |_| super::super::write_encoded(Some(&path), "Poster.svg", &doc, &enc, json!({}), None));
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
        assert!(!std::path::Path::new(first).exists(), "no part of the export is written");
        assert_eq!(std::fs::read_to_string(own).unwrap(), "another program's version");
    }

    /// The document knows the version a command wrote before it failed at a later file.
    #[test]
    fn a_command_that_fails_after_the_file_leaves_no_other_version() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-partial");
        let (mut s, path) = saved(&folder).unwrap();
        let r = over_own_file(&mut s, |_| {
            write_file(&path, b"first file")?;
            Err(EngineError::Other("the second file".into()))
        });
        assert!(r.is_err(), "{r:?}");
        assert!(!s.active().unwrap().own_file().unwrap().changed());
        s.execute("document.save", &json!({})).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_flush_failure_keeps_the_version_written() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-flush");
        let (mut s, path) = saved(&folder).unwrap();
        for export in [false, true] {
            let before = std::fs::read(&path).unwrap();
            s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
            vectorcraft_format::fail_next_folder_flush();
            let result = if export {
                over_own_file(&mut s, |_| {
                    write_file_with(&path, &mut |w| w.write_all(b"export"))?;
                    Ok(Value::Null)
                })
            } else {
                s.execute("document.save", &json!({}))
            };
            assert!(result.unwrap_err().to_string().contains("injected folder flush failure"));
            assert_ne!(std::fs::read(&path).unwrap(), before);
            let own = s.active().unwrap().own_file().unwrap();
            assert!(!own.changed());
            assert_eq!(own.digest, Some(file_sha256(&path).unwrap()));
            s.execute("document.save", &json!({})).unwrap();
        }
    }

    /// An app's own writers keep a version written after the app compared the file. Without the comparison
    /// they replace it.
    #[test]
    fn an_apps_writers_compare_the_file_just_before_they_replace_it() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-app");
        let (s, path) = saved(&folder).unwrap();
        let file = s.active().unwrap().own_file();
        std::fs::write(&path, "another program's version").unwrap();
        let write = || write_atomic(std::path::Path::new(&path), b"ours").map_err(|e| e.to_string());
        let (refused, placed) = comparing_own_file(file.clone(), &path, write);
        assert_eq!(refused, Err(EngineError::ChangedOnDisk.to_string()));
        assert!(placed.is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "another program's version");
        let other = folder.join("other.svg");
        let (written, placed) = comparing_own_file(file, &path, || write_atomic(&other, b"ours"));
        written.unwrap();
        assert!(placed.is_none(), "another file is no version of the document's");
        assert_eq!(std::fs::read(&other).unwrap(), b"ours");
        write().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"ours");
        let (written, placed) = comparing_own_file(OwnFile::now(&path), &path, || write_atomic(std::path::Path::new(&path), b"later"));
        written.unwrap();
        assert_eq!(placed.unwrap().digest, file_sha256(&path));
    }

    /// The document's file can have the name that the text of another path shows for what is not Unicode.
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn a_path_that_is_not_unicode_does_not_stand_for_the_documents_file() {
        #[cfg(windows)]
        let name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
        #[cfg(not(windows))]
        let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0xff]);
        let folder = vectorcraft_testkit::TempDir::new("own-file-not-unicode");
        let (mut s, _) = saved(&folder).unwrap();
        let other = folder.join(&name);
        let own = other.to_string_lossy().into_owned();
        s.execute("document.save", &json!({"path": own})).unwrap();
        let before = std::fs::read(&own).unwrap();
        let (written, placed) = comparing_own_file(s.active().unwrap().own_file(), &own, || write_atomic(&other, b"ours"));
        written.unwrap();
        assert!(placed.is_none(), "the document's file was not written");
        assert_eq!(std::fs::read(&other).unwrap(), b"ours");
        assert_eq!(std::fs::read(&own).unwrap(), before);
    }

    /// A symbolic link whose name is not Unicode leads to the document's file: a version that another program
    /// wrote stays, and the app's own is replaced and noted.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_link_that_is_not_unicode_leads_to_the_documents_file() {
        use std::os::unix::ffi::OsStrExt as _;

        let folder = vectorcraft_testkit::TempDir::new("own-file-not-unicode-link");
        let (s, path) = saved(&folder).unwrap();
        let link = folder.join(std::ffi::OsStr::from_bytes(b"link\xff.svg"));
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let write = || write_atomic(&link, b"ours").map_err(|e| e.to_string());
        let (written, placed) = comparing_own_file(s.active().unwrap().own_file(), &path, write);
        assert_eq!(written, Ok(()));
        assert_eq!(placed.unwrap().digest, file_sha256(&path));
        assert_eq!(std::fs::read(&path).unwrap(), b"ours");
        let file = OwnFile::now(&path);
        std::fs::write(&path, "another program's version").unwrap();
        let (refused, placed) = comparing_own_file(file, &path, write);
        assert_eq!(refused, Err(EngineError::ChangedOnDisk.to_string()));
        assert!(placed.is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "another program's version");
    }

    /// A hard link to the document's file whose name is not Unicode: a version that another program wrote stays
    /// there. A write over a version that the document knows replaces the link and leaves the document's file.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_hard_link_that_is_not_unicode_keeps_another_programs_version() {
        use std::os::unix::ffi::OsStrExt as _;

        let folder = vectorcraft_testkit::TempDir::new("own-file-not-unicode-hard-link");
        let (s, path) = saved(&folder).unwrap();
        let link = folder.join(std::ffi::OsStr::from_bytes(b"link\xff.svg"));
        std::fs::hard_link(&path, &link).unwrap();
        let theirs = "another program's version";
        std::fs::write(&path, theirs).unwrap();
        let write = || write_atomic(&link, b"ours").map_err(|e| e.to_string());
        let (refused, placed) = comparing_own_file(s.active().unwrap().own_file(), &path, write);
        assert_eq!(refused, Err(EngineError::ChangedOnDisk.to_string()));
        assert!(placed.is_none());
        assert_eq!(std::fs::read_to_string(&link).unwrap(), theirs);

        let (written, placed) = comparing_own_file(OwnFile::now(&path), &path, write);
        assert_eq!(written, Ok(()));
        assert!(placed.is_none(), "the document's file was not written");
        assert_eq!(std::fs::read(&link).unwrap(), b"ours");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), theirs);
    }

    /// Where the folder refuses the rename, the content is copied into a hard link whose name is not Unicode,
    /// and so into the document's file. The next write through the link knows that version.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_into_a_hard_link_that_is_not_unicode_is_the_documents_version() {
        use std::os::unix::ffi::OsStrExt as _;

        let folder = vectorcraft_testkit::TempDir::new("own-file-not-unicode-copied");
        let (s, path) = saved(&folder).unwrap();
        let link = folder.join(std::ffi::OsStr::from_bytes(b"link\xff.svg"));
        std::fs::hard_link(&path, &link).unwrap();
        let (written, placed) = comparing_own_file(s.active().unwrap().own_file(), &path, || {
            vectorcraft_format::refuse_next_rename();
            write_atomic(&link, b"first").and_then(|()| write_atomic(&link, b"second"))
        });
        written.unwrap();
        let placed = placed.unwrap();
        assert_eq!(placed.path(), path);
        assert_eq!(placed.digest, file_sha256(&path));
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(std::fs::read(&link).unwrap(), b"second");
    }

    /// A document that was opened through a link is also compared when the write gets the path of the link's target.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_documents_link_leads_to_a_file_whose_name_is_not_unicode() {
        use std::os::unix::ffi::OsStrExt as _;

        let folder = vectorcraft_testkit::TempDir::new("own-file-not-unicode-target");
        let (_, path) = saved(&folder).unwrap();
        let target = folder.join(std::ffi::OsStr::from_bytes(b"target\xff.svg"));
        std::fs::rename(&path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": path})).unwrap();
        let write = || write_atomic(&target, b"ours");
        let (written, placed) = comparing_own_file(s.active().unwrap().own_file(), &path, write);
        written.unwrap();
        let placed = placed.unwrap();
        assert_eq!(placed.path(), path);
        assert_eq!(placed.digest, file_sha256(&path));
        assert_eq!(std::fs::read(&target).unwrap(), b"ours");
        assert_eq!(std::fs::read_link(&path).unwrap(), target);

        std::fs::write(&target, b"another program's version").unwrap();
        let (refused, placed) = comparing_own_file(Some(placed), &path, write);
        let error = refused.unwrap_err();
        assert!(matches!(error.get_ref().and_then(|e| e.downcast_ref::<EngineError>()), Some(EngineError::ChangedOnDisk)));
        assert!(placed.is_none());
        assert_eq!(std::fs::read(&target).unwrap(), b"another program's version");
    }

    /// An app's own write through a hard link to the file leaves the file that another program puts in the
    /// link's place, before the writer starts and while it writes.
    #[test]
    fn an_apps_writers_keep_a_file_put_in_the_place_of_a_hard_link() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-app-link");
        let (s, own) = saved(&folder).unwrap();
        let file = s.active().unwrap().own_file();
        let link = folder.join("link.svg");
        let path = link.to_string_lossy().into_owned();
        let replace_link = || std::fs::remove_file(&link).and_then(|()| std::fs::write(&link, "another program's version"));
        for late in [false, true] {
            let _ = std::fs::remove_file(&link);
            std::fs::hard_link(&own, &link).unwrap();
            let (refused, placed) = comparing_own_file(file.clone(), &path, || {
                if late {
                    return write_file_with(&path, &mut |w| w.write_all(b"ours").and_then(|()| replace_link())).map_err(|e| e.to_string());
                }
                replace_link().unwrap();
                write_atomic(&link, b"ours").map_err(|e| e.to_string())
            });
            assert_eq!(refused, Err(EngineError::ChangedOnDisk.to_string()), "late: {late}");
            assert!(placed.is_none(), "late: {late}");
            assert_eq!(std::fs::read_to_string(&link).unwrap(), "another program's version", "late: {late}");
        }
    }

    /// Where a folder takes no new file, the content is copied into the file itself. Automation that may
    /// write that file but not read it knows it as the session's own, and saves over it again.
    #[test]
    fn a_file_written_in_place_is_the_sessions_own_version() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-in-place");
        let (mut s, path) = saved(&folder).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[], &[&folder]).unwrap();
        for (id, refuse) in [("document.save", true), ("document.save", false), ("document.export", true), ("document.save", false)] {
            let before = std::fs::read(&path).unwrap();
            s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
            if refuse {
                vectorcraft_format::refuse_next_rename();
            }
            crate::file_access::confine(roots.as_ref(), || s.execute(id, &json!({"path": path}))).unwrap();
            assert_ne!(std::fs::read(&path).unwrap(), before);
        }
    }

    /// Another program can write the file while the content is copied into it: what the file holds then is
    /// not taken for what the session wrote.
    #[test]
    fn a_version_written_during_a_copy_into_the_file_is_kept() {
        use vectorcraft_format::Replacing as _;

        let folder = vectorcraft_testkit::TempDir::new("own-file-copied");
        let (_, path) = saved(&folder).unwrap();
        let (_, placed) = comparing_own_file(OwnFile::now(&path), &path, || {
            let copied = std::cell::Cell::new(None);
            std::fs::write(&path, b"theirs").unwrap();
            BeforeReplace { check: || Ok(()), own: true, copied: &copied }.copied(&std::fs::File::open(&path).unwrap());
            replaced(&path, &copied.take().unwrap(), <sha2::Sha256 as sha2::Digest>::digest(b"ours..").into());
        });
        assert!(placed.unwrap().changed());
    }

    /// A file that was not compared with the bytes of its document as it opened, here because of the read
    /// folders, is compared once it is written.
    #[test]
    fn bytes_that_were_not_compared_with_the_file_are_compared_later() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-unverified");
        let path = folder.join("own.svg").to_string_lossy().to_string();
        std::fs::write(&path, b"newer").unwrap();
        let given = |bytes: &[u8]| {
            let none = crate::file_access::AutomationRoots::none();
            crate::file_access::confine(Some(&none), || OwnFile::given(&path, current(&path), Source::Borrowed(bytes), Before::NotTaken)).unwrap()
        };
        assert!(given(b"older").changed());
        assert!(!given(b"newer").changed());
    }

    /// Automation that may not write the file learns nothing about its state from the comparison.
    #[test]
    fn a_file_outside_the_write_folders_is_not_compared() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-outside");
        let (s, path) = saved(&folder).unwrap();
        std::fs::write(&path, "another program's version").unwrap();
        let file = s.active().unwrap().own_file().unwrap();
        assert!(file.changed());
        crate::file_access::confine(Some(&crate::file_access::AutomationRoots::none()), || assert!(!file.changed()));
    }
}
