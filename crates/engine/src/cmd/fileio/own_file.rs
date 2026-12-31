//! The version of a document's own file that the app last read or wrote. A save or an export that
//! nobody can answer a question about refuses to replace a file that another program changed since.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use serde_json::Value;

use super::access::{file_sha256, source_stamp};
use super::reader::Source;
use super::same_file;
use super::save::Hashed;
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
}

/// The stamp of the file at `path` now, also where automation may not read. `None` when no file is there.
fn current(path: &str) -> Option<SourceStamp> {
    crate::file_access::unconfined(|| source_stamp(path))
}

impl OwnFile {
    /// The version at `path` now, whose contents aren't read. `None` when no file is there.
    pub fn now(path: &str) -> Option<Self> {
        Some(Self { path: path.to_string(), stamp: Some(current(path)?), digest: None, unverified: false })
    }

    /// Records that the file at `path` changed during the read.
    pub(crate) fn changed_during_read(path: &str) -> Self {
        Self { path: path.to_string(), stamp: None, digest: None, unverified: false }
    }

    /// The version at `path` that was read when it had `stamp`.
    pub(crate) fn read(path: &str, stamp: Option<SourceStamp>) -> Option<Self> {
        let stamp = stamp?;
        let digest = (stamp.size <= MAX_COMPARED).then(|| file_sha256(path)).flatten();
        if current(path).is_none_or(|now| now != stamp || now.id != stamp.id) {
            return Some(Self::changed_during_read(path));
        }
        Some(Self { path: path.to_string(), stamp: Some(stamp), digest, unverified: false })
    }

    /// The version at `path` that `input` holds, the bytes a document was read from. They tell the version:
    /// the file can be a newer one by the time `stamp` was taken, or now when there is no `stamp`.
    pub(crate) fn given(path: &str, stamp: Option<SourceStamp>, input: Source<'_>) -> Option<Self> {
        if matches!(input, Source::File(_)) && stamp.is_some() {
            // Its stamp is older than the bytes, which come from the file itself.
            return Self::read(path, stamp);
        }
        let file = Self::read(path, Some(stamp.or_else(|| current(path))?))?;
        if file.stamp.is_none() {
            return Some(file);
        }
        let mut hash = <sha2::Sha256 as sha2::Digest>::new();
        let read = std::io::copy(&mut input.reader(0), &mut Hashed { inner: &mut std::io::sink(), hash: &mut hash });
        let digest = <[u8; 32]>::from(sha2::Digest::finalize(hash));
        if read.is_err() || file.digest.is_some_and(|there| there != digest) {
            return Some(Self::changed_during_read(path));
        }
        Some(Self { unverified: file.digest.is_none(), digest: Some(digest), ..file })
    }

    /// The version at `path` that a write left, with the `size` and time (`modified`) of the file
    /// written and the SHA-256 of the bytes written, when it is known.
    pub fn written(path: &str, size: u64, modified: Option<SystemTime>, digest: Option<[u8; 32]>) -> Self {
        Self { path: path.to_string(), stamp: Some(SourceStamp::new(size, modified)), digest, unverified: false }
    }

    /// The version at `path` that a write of bytes with the SHA-256 `digest` just left. `None` when no
    /// file is there.
    pub fn just_written(path: &str, digest: [u8; 32]) -> Option<Self> {
        // Another program may have replaced the file already: only the contents tell.
        let stamp = SourceStamp { id: None, ..current(path)? };
        Some(Self { path: path.to_string(), stamp: Some(stamp), digest: Some(digest), unverified: false })
    }

    /// The path of the file, as the document names it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Whether `target` names this file, also through `..` or a link.
    pub fn is_at(&self, target: &str) -> bool {
        self.path == target || same_file(&self.path, target)
    }

    /// Refuses a write over the file when another program changed it since this version
    /// ([`Self::changed`]).
    pub fn check(&self) -> Result<()> {
        if self.changed() { Err(EngineError::ChangedOnDisk) } else { Ok(()) }
    }

    /// Whether another program changed the file since this version. A file that is gone, or that has
    /// the same contents under another time, has not changed. Neither has one that automation may not
    /// write: the writer refuses it, and no answer tells the state of the file.
    pub fn changed(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if crate::file_access::check_write_unrecorded(&self.path).is_err() {
            return false;
        }
        let Some(now) = current(&self.path) else { return false };
        let Some(stamp) = self.stamp else { return true };
        if !self.unverified && now == stamp && now.id.is_some() && now.id == stamp.id {
            return false;
        }
        if now.size != stamp.size {
            return true;
        }
        if let Some((digest, contents)) = self.digest.and_then(|digest| Some((digest, file_sha256(&self.path)?))) {
            return digest != contents;
        }
        // The contents are not known: another file has another device or inode.
        let other_file =
            now.id.zip(stamp.id).is_some_and(|([device, inode, ..], [was_device, was_inode, ..])| (device, inode) != (was_device, was_inode));
        now != stamp || other_file
    }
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
    pub fn set(&self, file: Option<OwnFile>) {
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        written.newest += 1;
        written.at = written.newest;
        written.file = file;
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
        st.own_file.set(Some(OwnFile { path: own, ..written }));
    }
}

/// The document's own file while a command writes the front document ([`over_own_file`]) or an app
/// writes over it ([`comparing_own_file`]).
struct Writing {
    /// The version the app last read or wrote, also one that the command wrote.
    file: OwnFile,
    /// The command wrote it.
    written: bool,
    /// The content was copied into the file itself, which another program can write at the same time.
    #[cfg(not(target_arch = "wasm32"))]
    copied: bool,
}

impl Writing {
    fn over(file: OwnFile) -> Self {
        Self {
            file,
            written: false,
            #[cfg(not(target_arch = "wasm32"))]
            copied: false,
        }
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

/// Runs `write`, an app's own write over `file`, a document's own file that nobody can be asked about.
/// The writers here ([`super::write_file_with`], [`super::write_save_file`], [`write_atomic`]) compare the
/// file again just before they replace it, and refuse when another program changed it. The version comes
/// back that they put in place, also when they failed after that.
pub fn comparing_own_file<T>(file: Option<OwnFile>, write: impl FnOnce() -> T) -> (T, Option<OwnFile>) {
    let Some(file) = file else { return (write(), None) };
    let _end = EndWriting(WRITING.replace(Some(Writing::over(file))));
    let out = write();
    (out, WRITING.take().filter(|writing| writing.written).map(|writing| writing.file))
}

/// Writes `bytes` to the file at `path` atomically (a temporary file renamed over it: a failed write never
/// damages the file it replaces), for the apps' own writers too. Under [`comparing_own_file`] it keeps a
/// version that another program wrote.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path.to_string_lossy();
    if !may_replace(&name).map_err(std::io::Error::other)? {
        return vectorcraft_format::write_atomic(path, bytes);
    }
    super::write_file_with(&name, &mut |w| w.write_all(bytes)).map_err(std::io::Error::other)
}

/// The last `check` of a write, whose file is the one of [`over_own_file`] when `own`, and the metadata of
/// that file once the content is `copied` into it.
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
/// gives the file. The version it writes is the document's.
pub(crate) fn over_own_file(s: &mut Session, write: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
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

/// Whether the file at `path` is the one of [`over_own_file`]; an error when another program changed it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn may_replace(path: &str) -> Result<bool> {
    let file = WRITING.with_borrow(|writing| writing.as_ref().map(|writing| writing.file.clone()));
    let Some(file) = file.filter(|file| file.is_at(path)) else { return Ok(false) };
    file.check()?;
    Ok(true)
}

/// An error when another program changed the file of [`over_own_file`], which is at `now`: its folder can
/// have moved since [`may_replace`] was asked.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn unchanged_at(now: &str) -> Result<()> {
    let file = WRITING.with_borrow(|writing| writing.as_ref().map(|writing| writing.file.clone()));
    file.map_or(Ok(()), |file| OwnFile { path: now.to_string(), ..file }.check())
}

/// Records that the file at `path` was written, when it is the one of [`over_own_file`]: `metadata` is
/// that of the file written and `digest` the SHA-256 of its bytes.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn replaced(path: &str, metadata: &std::fs::Metadata, digest: [u8; 32]) {
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut().filter(|writing| writing.file.is_at(path)) {
            writing.file.stamp = Some(SourceStamp::of(metadata));
            writing.file.digest = Some(digest);
            writing.file.unverified = std::mem::take(&mut writing.copied);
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
        let (refused, placed) = comparing_own_file(file.clone(), write);
        assert_eq!(refused, Err(EngineError::ChangedOnDisk.to_string()));
        assert!(placed.is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "another program's version");
        let other = folder.join("other.svg");
        let (written, placed) = comparing_own_file(file, || write_atomic(&other, b"ours"));
        written.unwrap();
        assert!(placed.is_none(), "another file is no version of the document's");
        assert_eq!(std::fs::read(&other).unwrap(), b"ours");
        write().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"ours");
        let (written, placed) = comparing_own_file(OwnFile::now(&path), || write_atomic(std::path::Path::new(&path), b"later"));
        written.unwrap();
        assert_eq!(placed.unwrap().digest, file_sha256(&path));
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
        let (_, placed) = comparing_own_file(OwnFile::now(&path), || {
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
            crate::file_access::confine(Some(&none), || OwnFile::given(&path, current(&path), Source::Borrowed(bytes))).unwrap()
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
