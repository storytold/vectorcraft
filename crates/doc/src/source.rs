//! A file as its reader takes it: in memory, or on disk and read in parts.
//!
//! A reader takes a [`Source`] and asks for the ranges it needs, so a large file is not held whole
//! beside what is read from it. The browser has no files on disk, so its sources are buffers in
//! memory, which answer the same calls.
//!
//! Every read of a file on disk checks for a cancel ([`crate::cancel::check`]) and reports the bytes
//! read ([`crate::cancel::progress`], as [`READ_STEP`]). A reader ends with [`Source::finish`], which
//! fails when the file was changed, replaced or removed since it was opened: what was read may then
//! mix two versions of it.
//!
//! Readers can use [`Chunks`] to scale selected limits by chunk count. Format-specific and
//! whole-file limits still apply. [`need_memory`] and [`need_disk`] check available room, and [`Room`]
//! checks it while what a file makes is counted.

use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use crate::cancel;

mod chunks;
mod detached;
mod file_id;

pub use chunks::{Chunks, Room, SPARE_MEMORY, follow_free_memory, free_memory, need_disk, need_memory};
#[cfg(any(test, feature = "image-room"))]
#[doc(hidden)]
pub use chunks::{with_art_chunk, with_free};
pub use detached::DetachedReader;
pub use file_id::{FileId, file_id, open_file_id};

/// The bytes at the start of a file on disk that [`Source::head`] gives, which tell its format.
pub const HEAD: usize = 64 << 10;

/// Most bytes read at a time, between two checks for a cancel.
const STEP: usize = 4 << 20;

/// Bytes read between two reports of the progress.
const REPORT: u64 = 1 << 20;

/// The name of the progress steps that count the bytes read of a file on disk.
pub const READ_STEP: &str = "reading the file";

/// Why a file can't be read any further.
#[derive(Debug)]
pub enum SourceError {
    /// The caller asked for the read to stop.
    Cancelled,
    /// The file is no longer the one that was opened.
    Changed,
    /// There is not enough memory for the bytes asked for.
    Memory,
    /// There is not enough free disk space for what the read keeps in a temporary file.
    Disk,
    /// The system can't read the file.
    Io(io::Error),
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => cancel::Cancelled.fmt(f),
            Self::Changed => f.write_str("the file was changed or removed while it was read: open it again"),
            Self::Memory => f.write_str("there isn't enough memory to read the file"),
            Self::Disk => f.write_str("there isn't enough free disk space to read the file"),
            Self::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SourceError {}

impl From<cancel::Cancelled> for SourceError {
    fn from(_: cancel::Cancelled) -> Self {
        Self::Cancelled
    }
}

impl From<io::Error> for SourceError {
    /// The error a [`SourceReader`] gave, taken back out of the `io::Error` that carried it. Any other error
    /// of the kind [`io::ErrorKind::OutOfMemory`] is [`Self::Memory`].
    fn from(e: io::Error) -> Self {
        match e.downcast::<Self>() {
            Ok(own) => own,
            Err(e) if e.kind() == io::ErrorKind::OutOfMemory => Self::Memory,
            Err(e) => Self::Io(e),
        }
    }
}

/// What tells one version of a file from another. The time its metadata changed is left out: a file
/// manager writes to that of a file it opens (its tags, when it was last used) and leaves the contents.
/// So an edit in place that keeps the length and puts the modification time back is not noticed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Version {
    len: u64,
    modified: Option<std::time::SystemTime>,
    created: Option<std::time::SystemTime>,
    /// The file itself. On Windows a file that takes the name of another can have all of its times too.
    id: Option<FileId>,
}

impl Version {
    /// The version of an open file.
    fn of(file: &File) -> io::Result<Self> {
        Ok(Self::new(&file.metadata()?, open_file_id(file)))
    }

    /// The version of the file that is at `path` now.
    fn at(path: &Path) -> io::Result<Self> {
        Ok(Self::new(&std::fs::metadata(path)?, file_id(path)))
    }

    fn new(meta: &Metadata, id: Option<FileId>) -> Self {
        Self { len: meta.len(), modified: meta.modified().ok(), created: meta.created().ok(), id }
    }
}

/// A regular file on disk, opened to be read in parts.
#[derive(Debug)]
pub struct OpenFile {
    /// The open file, shared with what [`Self::again`] and [`Self::detached`] give: reading it again takes no
    /// other handle of the system, so it can't fail for want of one.
    file: Arc<File>,
    /// Where it was opened.
    path: PathBuf,
    /// Whether it has to stay there while it is read ([`Self::again_without_path`]).
    in_place: bool,
    /// The file as it was when it was opened.
    version: Version,
    /// Its first [`HEAD`] bytes, or all of it when it is shorter.
    head: Vec<u8>,
    /// All of it, once a reader asked for that.
    whole: OnceLock<Arc<Vec<u8>>>,
    read: Arc<Reads>,
}

/// What the reads of an open file came to, those of its detached readers included.
#[derive(Debug, Default)]
struct Reads {
    /// The bytes read so far, for the progress.
    bytes: AtomicU64,
    /// The first error that the system gave for a read, which [`Source::finish`] gives again.
    failed: OnceLock<(io::ErrorKind, String)>,
}

impl OpenFile {
    /// Opens the file at `path` and reads its first bytes. A folder, a pipe or a device is an error.
    pub fn open(path: &Path) -> Result<Self, SourceError> {
        Self::open_as(path, None)
    }

    /// [`Self::open`], and nothing is read of a file that is not of `version`, when one is given.
    fn open_as(path: &Path, expected: Option<Version>) -> Result<Self, SourceError> {
        // Asked first: opening a pipe waits for its other end.
        if !std::fs::metadata(path)?.is_file() {
            return Err(if expected.is_some() { SourceError::Changed } else { io::Error::new(io::ErrorKind::InvalidInput, "not a file").into() });
        }
        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(SourceError::Changed);
        }
        let version = Version::of(&file)?;
        if expected.is_some_and(|expected| expected != version) {
            return Err(SourceError::Changed);
        }
        let (head, whole, read) = (Vec::new(), OnceLock::new(), Arc::default());
        let mut open = Self { file: Arc::new(file), path: path.to_owned(), in_place: true, version, head, whole, read };
        open.head = open.read_vec(0, version.len.min(HEAD as u64))?;
        // A caller may go by the first bytes alone and never finish the source.
        open.unchanged()?;
        Ok(open)
    }

    /// The open file, for what the system says of it.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// Its size when it was opened.
    pub fn len(&self) -> u64 {
        self.version.len
    }

    /// Whether it had no bytes when it was opened.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Its first [`HEAD`] bytes, or all of it when it is shorter.
    pub fn head(&self) -> &[u8] {
        &self.head
    }

    /// Whether a reader asked for all of it at once ([`Source::whole`]).
    pub fn is_held_whole(&self) -> bool {
        self.whole.get().is_some()
    }

    /// The same version of the file, to keep for another read. A change made since this one was opened
    /// is an error of that read.
    pub fn again(&self) -> Self {
        Self {
            file: Arc::clone(&self.file),
            path: self.path.clone(),
            in_place: self.in_place,
            version: self.version,
            head: self.head.clone(),
            whole: OnceLock::new(),
            read: Arc::default(),
        }
    }

    /// [`Self::again`] for a read that goes on when the file is removed from its path, or another one takes
    /// its place there: the bytes are still those of the open file. A change of those bytes is an error.
    pub fn again_without_path(&self) -> Self {
        Self { in_place: false, ..self.again() }
    }

    /// What it takes to open the same version of the file later, without keeping it open until then.
    pub fn to_reopen(&self) -> ClosedFile {
        ClosedFile { path: self.path.clone(), version: self.version }
    }

    /// Fills `out` with the bytes at `at`, all of which were there when the file was opened.
    fn fill(&self, mut at: u64, out: &mut [u8]) -> Result<(), SourceError> {
        for part in out.chunks_mut(STEP) {
            cancel::check()?;
            read_exact_at(&self.file, part, at).map_err(|e| match e.kind() {
                io::ErrorKind::UnexpectedEof => SourceError::Changed,
                kind => {
                    self.read.failed.get_or_init(|| (kind, e.to_string()));
                    SourceError::Io(e)
                }
            })?;
            let n = part.len() as u64;
            at += n;
            let before = self.read.bytes.fetch_add(n, Ordering::Relaxed);
            let read = before.saturating_add(n);
            if before / REPORT != read / REPORT || read >= self.len() {
                // Bytes read twice don't take the count past the file.
                cancel::progress(read.min(self.len()), self.len(), READ_STEP);
            }
        }
        Ok(())
    }

    /// The `len` bytes at `at`, all of which were there when the file was opened.
    fn read_vec(&self, at: u64, len: u64) -> Result<Vec<u8>, SourceError> {
        cancel::check()?;
        let len = usize::try_from(len).map_err(|_| SourceError::Memory)?;
        let mut out = Vec::new();
        out.try_reserve_exact(len).map_err(|_| SourceError::Memory)?;
        out.resize(len, 0);
        self.fill(at, &mut out)?;
        Ok(out)
    }

    /// All of it. A second call gives the same buffer, or an error when the file changed since.
    fn whole(&self) -> Result<&Arc<Vec<u8>>, SourceError> {
        if let Some(whole) = self.whole.get() {
            self.unchanged()?;
            return Ok(whole);
        }
        let read = Arc::new(self.read_vec(0, self.len())?);
        self.unchanged()?;
        Ok(self.whole.get_or_init(|| read))
    }

    /// Fails unless the open file and the one at its path, if it has to stay there, still are what was opened.
    fn unchanged(&self) -> Result<(), SourceError> {
        cancel::check()?;
        let same = |now: io::Result<Version>| now.is_ok_and(|now| now == self.version);
        let in_place = || !self.in_place || same(Version::at(&self.path));
        if same(Version::of(&self.file)) && in_place() { Ok(()) } else { Err(SourceError::Changed) }
    }
}

/// One version of a file on disk that is not open ([`OpenFile::to_reopen`]).
#[derive(Clone, Debug)]
pub struct ClosedFile {
    path: PathBuf,
    version: Version,
}

impl ClosedFile {
    /// Whether the open file has the same recorded version, regardless of its path.
    pub fn is_version_of(&self, file: &OpenFile) -> bool {
        self.version == file.version
    }

    /// Its size when it was first opened.
    pub fn len(&self) -> u64 {
        self.version.len
    }

    /// Whether it had no bytes when it was first opened.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Opens it again. A file that was changed, replaced or removed meanwhile is [`SourceError::Changed`],
    /// and nothing is read of it.
    pub fn open(&self) -> Result<OpenFile, SourceError> {
        match OpenFile::open_as(&self.path, Some(self.version)) {
            Err(SourceError::Io(e)) if e.kind() == io::ErrorKind::NotFound => Err(SourceError::Changed),
            opened => opened,
        }
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, out: &mut [u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, out, at)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut out: &mut [u8], mut at: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt as _;
    while !out.is_empty() {
        match file.seek_read(out, at) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                out = out.split_at_mut(n).1;
                at += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn read_exact_at(mut file: &File, out: &mut [u8], at: u64) -> io::Result<()> {
    io::Seek::seek(&mut file, io::SeekFrom::Start(at))?;
    file.read_exact(out)
}

/// A file a reader takes its bytes from.
#[derive(Clone, Copy, Debug)]
pub enum Source<'a> {
    /// In memory. What keeps the whole file copies it.
    Borrowed(&'a [u8]),
    /// In memory. What keeps the whole file shares this buffer.
    Shared(&'a Arc<Vec<u8>>),
    /// On disk.
    File(&'a OpenFile),
}

impl<'a> Source<'a> {
    /// The size of the file.
    pub fn len(self) -> u64 {
        match self {
            Self::Borrowed(bytes) => bytes.len() as u64,
            Self::Shared(bytes) => bytes.len() as u64,
            Self::File(file) => file.len(),
        }
    }

    /// Whether the file has no bytes.
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// All the bytes of a file in memory, the first [`HEAD`] bytes of one on disk.
    pub fn head(self) -> &'a [u8] {
        match self {
            Self::Borrowed(bytes) => bytes,
            Self::Shared(bytes) => bytes,
            Self::File(file) => file.head(),
        }
    }

    /// The file in memory: itself when it is there already, else read whole.
    pub fn whole(self) -> Result<Self, SourceError> {
        match self {
            Self::File(file) => file.whole().map(Self::Shared),
            memory => Ok(memory),
        }
    }

    /// The `len` bytes at `at`; `None` when the file ends before them.
    pub fn read_at(self, at: u64, len: u64) -> Result<Option<Vec<u8>>, SourceError> {
        let Some(end) = at.checked_add(len).filter(|end| *end <= self.len()) else { return Ok(None) };
        match self {
            Self::File(file) => file.read_vec(at, len).map(Some),
            memory => {
                cancel::check()?;
                let range = usize::try_from(at).ok().zip(usize::try_from(end).ok());
                let Some(bytes) = range.and_then(|(at, end)| memory.head().get(at..end)) else { return Ok(None) };
                let mut out = Vec::new();
                out.try_reserve_exact(bytes.len()).map_err(|_| SourceError::Memory)?;
                out.extend_from_slice(bytes);
                Ok(Some(out))
            }
        }
    }

    /// The bytes from `at` on, one after the other. Its errors turn back into a [`SourceError`] with
    /// `From<io::Error>`.
    pub fn reader(self, at: u64) -> SourceReader<'a> {
        SourceReader { source: self, at }
    }

    /// Checks whether the file changed or a read of it failed, reports final progress, and checks for a
    /// cancel that came with that report. Call this after decoding, even if decoding fails.
    pub fn finish(self) -> Result<(), SourceError> {
        match self {
            Self::File(file) => {
                file.unchanged()?;
                if let Some((kind, why)) = file.read.failed.get() {
                    return Err(SourceError::Io(io::Error::new(*kind, why.as_str())));
                }
                // The parts that the reader left out don't keep the progress short of the end.
                cancel::progress(file.len(), file.len(), READ_STEP);
                cancel::check()?;
                Ok(())
            }
            Self::Borrowed(_) | Self::Shared(_) => Ok(()),
        }
    }
}

/// The bytes of a [`Source`] in order.
#[derive(Clone, Debug)]
pub struct SourceReader<'a> {
    source: Source<'a>,
    at: u64,
}

impl Read for SourceReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let left = usize::try_from(self.source.len().saturating_sub(self.at)).unwrap_or(usize::MAX);
        let n = out.len().min(left).min(STEP);
        let Some(out) = out.get_mut(..n).filter(|out| !out.is_empty()) else { return Ok(0) };
        match self.source {
            Source::File(file) => file.fill(self.at, out).map_err(io::Error::other)?,
            memory => {
                let bytes = usize::try_from(self.at).ok().and_then(|at| memory.head().get(at..)?.get(..n));
                out.copy_from_slice(bytes.ok_or(io::ErrorKind::UnexpectedEof)?);
            }
        }
        self.at += n as u64;
        Ok(n)
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    /// A file of `len` bytes in a folder of its own, and its bytes.
    fn file_of(len: usize) -> (tempfile::TempDir, PathBuf, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.bin");
        let bytes: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        (dir, path, bytes)
    }

    /// Gives the file at `to` the times of the one at `from`, except for the time it was created on Unix, which can't
    /// be set.
    fn copy_times(from: &Path, to: &Path) {
        let meta = std::fs::metadata(from).unwrap();
        let times = std::fs::FileTimes::new().set_modified(meta.modified().unwrap());
        #[cfg(windows)]
        let times = std::os::windows::fs::FileTimesExt::set_created(times, meta.created().unwrap());
        File::options().write(true).open(to).unwrap().set_times(times).unwrap();
    }

    #[test]
    fn a_file_on_disk_and_one_in_memory_give_the_same_bytes() {
        let (_dir, path, bytes) = file_of(HEAD + 1000);
        let open = OpenFile::open(&path).unwrap();
        let (file, memory) = (Source::File(&open), Source::Borrowed(&bytes));
        let end = bytes.len() as u64;
        assert_eq!((file.len(), file.head()), (end, &bytes[..HEAD]));
        assert_eq!(memory.head(), bytes);
        for (at, len) in [(0, 10), (HEAD as u64 - 5, 10), (end - 1, 1), (end, 0), (end, 1), (end + 1, 0), (0, end + 1), (u64::MAX, 2)] {
            let read = file.read_at(at, len).unwrap();
            assert_eq!(read, memory.read_at(at, len).unwrap(), "{len} bytes at {at}");
            assert_eq!(read.is_some(), at.checked_add(len).is_some_and(|e| e <= end), "{len} bytes at {at}");
        }
        for source in [file, memory] {
            let mut rest = vec![];
            source.reader(HEAD as u64 - 1).read_to_end(&mut rest).unwrap();
            assert_eq!(rest, bytes[HEAD - 1..]);
            assert_eq!(source.reader(end + 9).read(&mut [0; 4]).unwrap(), 0, "past the end");
            source.finish().unwrap();
        }
        assert!(!open.is_held_whole(), "read in parts only");
        assert_eq!(file.whole().unwrap().head(), bytes);
        assert!(open.is_held_whole());
        let again = open.again();
        assert!(!again.is_held_whole(), "the file to read again holds its first bytes only");
        assert_eq!(Source::File(&again).read_at(0, end).unwrap().as_deref(), Some(bytes.as_slice()));
        Source::File(&again).finish().unwrap();
    }

    /// Reading goes on from the open file, whose bytes are those of the version it was opened as or
    /// not, so each way a file can stop being that version is an error.
    #[test]
    fn a_file_changed_replaced_or_removed_while_it_is_read_is_an_error() {
        type Change = fn(&Path);
        let changes: [(&str, Change); 5] = [
            ("cut short", |p| File::options().write(true).open(p).unwrap().set_len(HEAD as u64).unwrap()),
            ("longer", |p| File::options().write(true).open(p).unwrap().set_len(1 << 20).unwrap()),
            ("replaced", |p| {
                let new = p.with_extension("new");
                std::fs::write(&new, vec![7; HEAD * 2]).unwrap();
                copy_times(p, &new);
                std::fs::rename(&new, p).unwrap();
            }),
            ("removed", |p| std::fs::remove_file(p).unwrap()),
            ("replaced with a directory", |p| {
                std::fs::remove_file(p).unwrap();
                std::fs::create_dir(p).unwrap();
            }),
        ];
        for (what, change) in changes {
            let (_dir, path, _) = file_of(HEAD * 2);
            let open = OpenFile::open(&path).unwrap();
            Source::File(&open).finish().unwrap();
            let detached = open.again_without_path();
            let held = open.again();
            assert!([&detached, &held].iter().all(|again| std::ptr::eq(again.file(), open.file())), "{what}: no other handle is opened");
            assert_eq!(Source::File(&held).whole().unwrap().len(), open.len(), "{what}: held whole before");
            assert_eq!(open.to_reopen().open().unwrap().head(), open.head(), "{what}: opened again before");
            change(&path);
            // Without its path, only a change of its own bytes counts.
            let own = matches!(what, "cut short" | "longer");
            assert_eq!(matches!(Source::File(&detached).finish(), Err(SourceError::Changed)), own, "{what}: detached");
            assert_eq!(Source::File(&detached).whole().is_ok(), !own, "{what}: detached, read whole");
            assert!(matches!(Source::File(&open).finish(), Err(SourceError::Changed)), "{what}");
            assert!(matches!(Source::File(&open.again()).finish(), Err(SourceError::Changed)), "{what}: read again");
            assert!(matches!(Source::File(&open).whole(), Err(SourceError::Changed)), "{what}: read whole");
            assert!(matches!(Source::File(&held).whole(), Err(SourceError::Changed)), "{what}: what is held is of the old version");
            assert!(matches!(open.to_reopen().open(), Err(SourceError::Changed)), "{what}: opened again");
        }
        // Bytes that are gone are never made up.
        let (_dir, path, _) = file_of(HEAD * 2);
        let open = OpenFile::open(&path).unwrap();
        File::options().write(true).open(&path).unwrap().set_len(HEAD as u64).unwrap();
        assert!(matches!(Source::File(&open).read_at(HEAD as u64, 10), Err(SourceError::Changed)));
        let error = Source::File(&open).reader(HEAD as u64).read(&mut [0; 4]).unwrap_err();
        assert!(matches!(SourceError::from(error), SourceError::Changed), "the reader's error keeps its kind");
    }

    #[test]
    fn a_same_length_rewrite_with_a_new_modification_time_is_an_error() {
        use std::io::Write as _;
        use std::time::{Duration, UNIX_EPOCH};

        let (_dir, path, bytes) = file_of(HEAD);
        let mut writer = File::options().write(true).open(&path).unwrap();
        let before = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        writer.set_modified(before).unwrap();
        let open = OpenFile::open(&path).unwrap();
        writer.write_all(&vec![7; bytes.len()]).unwrap();
        writer.set_modified(before + Duration::from_secs(3600)).unwrap();
        assert!(matches!(Source::File(&open).finish(), Err(SourceError::Changed)));
    }

    #[test]
    fn a_change_or_a_cancel_during_the_first_read_ends_the_open() {
        let opened = |during: fn(&Path, &cancel::CancelToken)| {
            let (_dir, path, _) = file_of(100);
            let token = cancel::CancelToken::new();
            let (at, raised) = (path.clone(), token.clone());
            let sink: cancel::ProgressSink = Rc::new(move |_, _, _| during(&at, &raised));
            cancel::scope(&token, Some(sink), || OpenFile::open(&path))
        };
        assert!(opened(|_, _| ()).is_ok());
        let longer = opened(|path, _| File::options().write(true).open(path).unwrap().set_len(200).unwrap());
        assert!(matches!(longer, Err(SourceError::Changed)));
        assert!(matches!(opened(|_, token| token.cancel()), Err(SourceError::Cancelled)));
    }

    #[test]
    fn an_already_canceled_range_read_on_disk_returns_canceled() {
        let (_dir, path, _) = file_of(HEAD);
        let open = OpenFile::open(&path).unwrap();
        let token = cancel::CancelToken::new();
        token.cancel();
        for len in [0, 1] {
            let read = cancel::scope(&token, None, || Source::File(&open).read_at(0, len));
            assert!(matches!(read, Err(SourceError::Cancelled)));
        }
    }

    #[test]
    fn a_read_reports_its_bytes_and_stops_when_it_is_canceled() {
        let (_dir, path, bytes) = file_of(STEP * 2 + 5);
        let token = cancel::CancelToken::new();
        let seen = Rc::new(RefCell::new(vec![]));
        let (steps, raised) = (Rc::clone(&seen), token.clone());
        let end = bytes.len() as u64;
        let open = OpenFile::open(&path).unwrap();
        let sink: cancel::ProgressSink = Rc::new(move |done, total, what| {
            steps.borrow_mut().push((done, total, what.to_string()));
            raised.cancel();
        });
        let read = cancel::scope(&token, Some(sink), || Source::File(&open).read_at(0, end));
        assert!(matches!(read, Err(SourceError::Cancelled)));
        assert_eq!(*seen.borrow(), [((HEAD + STEP) as u64, end, READ_STEP.to_string())], "stopped after its first part");
        // The next read is not canceled, and the bytes read again don't count past the file.
        assert_eq!(Source::File(&open).read_at(0, end).unwrap(), Some(bytes));
    }

    /// A reader that leaves parts of the file out ends its progress at the end of the file all the same.
    #[test]
    fn a_finished_read_reports_the_end_of_the_file() {
        let (_dir, path, bytes) = file_of(HEAD * 2);
        let open = OpenFile::open(&path).unwrap();
        let last = Rc::new(std::cell::Cell::new((0, 0)));
        let seen = Rc::clone(&last);
        let sink: cancel::ProgressSink = Rc::new(move |done, total, _| seen.set((done, total)));
        cancel::scope(&cancel::CancelToken::new(), Some(sink), || Source::File(&open).finish()).unwrap();
        let end = bytes.len() as u64;
        assert_eq!(last.get(), (end, end));
    }

    #[test]
    fn a_cancel_at_the_final_report_cancels_the_read() {
        let (_dir, path, _) = file_of(HEAD * 2);
        let open = OpenFile::open(&path).unwrap();
        let token = cancel::CancelToken::new();
        let raised = token.clone();
        let sink: cancel::ProgressSink = Rc::new(move |_, _, _| raised.cancel());
        let finished = cancel::scope(&token, Some(sink), || Source::File(&open).finish());
        assert!(matches!(finished, Err(SourceError::Cancelled)), "{finished:?}");
    }

    /// A reader can take a failed read for a damaged file and read the file another way. The error is
    /// still that of the whole read, also when later reads succeed.
    #[test]
    fn a_read_that_failed_is_the_error_of_the_file() {
        for detached in [false, true] {
            let (_dir, path, bytes) = file_of(HEAD * 2);
            let end = bytes.len() as u64;
            let mut open = OpenFile::open(&path).unwrap();
            // Nothing can be read through a handle that only writes.
            let readable = std::mem::replace(&mut open.file, Arc::new(File::options().append(true).open(&path).unwrap()));
            let read = if detached {
                open.detached().read(&mut [0; 9]).map(drop).map_err(SourceError::from)
            } else {
                Source::File(&open).read_at(0, end).map(drop)
            };
            let Err(SourceError::Io(why)) = read else { panic!("detached {detached}: {read:?}") };
            open.file = readable;
            assert_eq!(Source::File(&open).read_at(0, end).unwrap(), Some(bytes), "detached {detached}");
            let finished = Source::File(&open).finish();
            let Err(SourceError::Io(kept)) = finished else { panic!("detached {detached}: {finished:?}") };
            assert_eq!((kept.kind(), kept.to_string()), (why.kind(), why.to_string()), "detached {detached}");
            assert!(Source::File(&open.again()).finish().is_ok(), "detached {detached}: another read of the file");
        }
    }

    #[test]
    fn an_error_for_want_of_memory_says_so() {
        for e in [io::Error::from(io::ErrorKind::OutOfMemory), io::Error::other(SourceError::Memory)] {
            assert!(matches!(SourceError::from(e), SourceError::Memory));
        }
        assert!(matches!(SourceError::from(io::Error::from(io::ErrorKind::NotFound)), SourceError::Io(_)));
    }

    #[test]
    fn only_a_regular_file_opens() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(OpenFile::open(dir.path()), Err(SourceError::Io(_))), "a folder");
        assert!(matches!(OpenFile::open(&dir.path().join("none")), Err(SourceError::Io(_))), "no file");
        let empty = dir.path().join("empty");
        std::fs::write(&empty, b"").unwrap();
        let open = OpenFile::open(&empty).unwrap();
        assert!(open.is_empty() && open.head().is_empty());
        assert_eq!(Source::File(&open).whole().unwrap().head(), b"");
    }
}
