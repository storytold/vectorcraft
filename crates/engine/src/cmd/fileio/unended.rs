//! The files that background jobs write. A canceled job whose write does not end can be given up on
//! ([`WriteJob::give_up`]). That write can still replace its file, so until it ends no other writer here
//! writes the file, and the job begins no other one.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use vectorcraft_doc::cancel::Cancelled;
#[cfg(not(target_arch = "wasm32"))]
use vectorcraft_doc::source::open_file_id;

use super::load::{entry_identity, file_id};
use super::save::created_file_key;
use crate::{EngineError, Result};

/// Why nothing is written to the file that a job given up on still writes.
pub const UNENDED_WRITE: &str = "an earlier save or export of this file was canceled but has not ended, and it may still replace the file: choose another name, or try again later";

/// The jobs of this process by their number, each while a [`WriteJob`] stands for it.
static JOBS: Mutex<BTreeMap<u64, Writes>> = Mutex::new(BTreeMap::new());

thread_local! {
    /// The number of the job whose work runs on this thread.
    static RUNNING: Cell<Option<u64>> = const { Cell::new(None) };
}

/// What a job writes.
#[derive(Default)]
struct Writes {
    /// The files that it writes now.
    files: Vec<WrittenFile>,
    /// The metadata of the files that it put in place, each by the path it was written to.
    placed: BTreeMap<String, Metadata>,
    /// How many files it has begun to write.
    begun: u64,
    given_up: bool,
}

impl Writes {
    /// The files that it writes now, when it was given up on.
    fn unended(&self) -> &[WrittenFile] {
        if self.given_up { &self.files } else { &[] }
    }
}

/// A file that a job writes.
#[derive(Clone, PartialEq, Eq)]
struct WrittenFile {
    path: PathBuf,
    /// The file that `path` leads to, its name without the case and the Unicode normalization.
    file: PathBuf,
    /// The identity of its folder, which a folder keeps when it is renamed or moved.
    folder: Option<(u64, u64)>,
    /// The identity of the file that is there already.
    there: Option<(u64, u64)>,
}

impl WrittenFile {
    /// The file that a write to `path` creates or replaces. The folders and links of `path` are looked up.
    fn at(path: &Path) -> Self {
        let file = created_file_key(path);
        let folder = file.parent().and_then(entry_identity);
        Self { path: path.into(), file, folder, there: file_id(path) }
    }

    /// Whether a write to `target`, looked up now, writes this file, which a job began to write before. A writer that has
    /// opened the folder writes the file there, whatever the path of the folder is by then. One that can't replace the file
    /// writes into it, under each of its names.
    fn is_written_by(&self, target: &Self) -> bool {
        let same_folder = self.folder.is_some() && self.folder == target.folder;
        self.file == target.file
            || same_folder && self.file.file_name() == target.file.file_name()
            || self.there.is_some() && self.there == target.there
    }
}

fn jobs() -> MutexGuard<'static, BTreeMap<u64, Writes>> {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A background job that writes files. Its clones stand for the same job.
#[derive(Clone, Debug)]
pub struct WriteJob(Arc<JobNumber>);

/// The number of a job in [`JOBS`], which keeps the job until this is dropped.
#[derive(Debug)]
struct JobNumber(u64);

impl Drop for JobNumber {
    fn drop(&mut self) {
        jobs().remove(&self.0);
    }
}

impl WriteJob {
    /// A job that differs from every other one of this process.
    pub fn unique() -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        jobs().insert(number, Writes::default());
        Self(Arc::new(JobNumber(number)))
    }

    fn number(&self) -> u64 {
        self.0.0
    }

    /// Runs `work`, the job's work. The files that the writers here write on this thread meanwhile are the job's.
    pub fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        let _outer = OuterJob(RUNNING.replace(Some(self.number())));
        work()
    }

    /// How many files the job has begun to write.
    pub fn begun(&self) -> u64 {
        jobs().get(&self.number()).map_or(0, |writes| writes.begun)
    }

    /// Gives up on the job, whose work has not ended: it begins to write no other file, and no other writer writes the file
    /// that it writes now until that write ends ([`UNENDED_WRITE`]). That file stays as it is when its writer has not begun
    /// to replace it. Returns whether the job is given up on. A job that has begun another file since `begun` was read
    /// keeps running.
    pub fn give_up(&self, begun: u64) -> bool {
        let mut jobs = jobs();
        let Some(writes) = jobs.get_mut(&self.number()).filter(|writes| writes.begun == begun) else { return false };
        writes.given_up = true;
        true
    }
}

/// Goes on with the job around another one when the work of that one ends, also by a panic.
struct OuterJob(Option<u64>);

impl Drop for OuterJob {
    fn drop(&mut self) {
        RUNNING.set(self.0);
    }
}

/// Whether job `number` was given up on.
fn given_up(number: u64) -> bool {
    jobs().get(&number).is_some_and(|writes| writes.given_up)
}

/// Whether the job whose work runs on this thread was given up on ([`WriteJob::give_up`]). Later jobs can have written its
/// files again by now.
pub fn is_given_up() -> bool {
    with_given_up(|given_up| given_up)
}

/// Runs `note` with [`is_given_up`]. No job is given up on until it returns. It must neither begin to write a file nor ask
/// about a job.
pub fn with_given_up<T>(note: impl FnOnce(bool) -> T) -> T {
    let jobs = jobs();
    note(RUNNING.get().and_then(|job| jobs.get(&job)).is_some_and(|writes| writes.given_up))
}

/// Whether a job given up on still writes the file at this very `path`. Nothing is looked up on disk.
pub fn is_unended(path: &str) -> bool {
    names_unended(Path::new(path))
}

/// [`is_unended`] for a path that need not be UTF-8.
fn names_unended(path: &Path) -> bool {
    jobs().values().flat_map(Writes::unended).any(|file| file.path == path)
}

/// Whether a job given up on still writes a file.
fn any_unended() -> bool {
    jobs().values().any(|writes| !writes.unended().is_empty())
}

/// An error while a job given up on can still replace the file that `path` leads to.
pub(super) fn refuse_unended(path: &str) -> Result<()> {
    refuse_named(path)?;
    let refused = any_unended() && {
        let target = WrittenFile::at(Path::new(path));
        jobs().values().flat_map(Writes::unended).any(|unended| unended.is_written_by(&target))
    };
    if refused { Err(unended_write(path)) } else { Ok(()) }
}

/// An error while a job given up on still writes the file at this very `path` ([`is_unended`]). The writers ask this
/// before they look the file up, which can take forever in the folder that the job waits for.
pub(super) fn refuse_named(path: &str) -> Result<()> {
    if is_unended(path) { Err(unended_write(path)) } else { Ok(()) }
}

fn unended_write(path: &str) -> EngineError {
    EngineError::Other(format!("{path}: {UNENDED_WRITE}"))
}

/// Notes that the job of this thread, if any, writes the file at `path` until the value returned is dropped. An error
/// for a job given up on, and while such a job can still replace that file.
pub(super) fn begin(path: &Path) -> std::io::Result<BegunWrite> {
    let begun = BegunWrite { job: RUNNING.get(), files: RefCell::default() };
    begun.note(path, true)?;
    Ok(begun)
}

/// Notes that the job of this thread, if any, put the file with `metadata` in place at `path`.
pub(super) fn note_placed(path: &str, metadata: &Metadata) {
    if let Some(job) = RUNNING.get()
        && let Some(writes) = jobs().get_mut(&job)
    {
        writes.placed.insert(path.to_owned(), metadata.clone());
    }
}

/// The metadata of the file that the job whose work runs on this thread put in place at `path`, by the path that it gave
/// the writer. Nothing is looked up on disk, so a file that is put there later is never taken for that one.
pub fn placed(path: &str) -> Option<Metadata> {
    let job = RUNNING.get()?;
    jobs().get(&job)?.placed.get(path).cloned()
}

/// A write that has begun, until this is dropped.
pub(super) struct BegunWrite {
    /// The number of the job that writes. `None` on a thread without a job.
    job: Option<u64>,
    /// The files that the job notes for this write.
    files: RefCell<Vec<WrittenFile>>,
}

impl BegunWrite {
    /// Notes that the write replaces or creates the file that `target` leads to now, which can be another one than when
    /// the write began. The writer calls this right before it does so. An error when the job was given up on, and while
    /// another job given up on can still replace that file.
    pub(super) fn goes_to(&self, target: &Path) -> std::io::Result<()> {
        self.note(target, false)
    }

    /// Notes the file that is open as `destination`, which the write copies its content into, wherever another program
    /// moved it since [`Self::goes_to`]. An error while another job given up on can still write that file.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn writes_into(&self, destination: &std::fs::File) -> std::io::Result<()> {
        let there = open_file_id(destination);
        let mut jobs = jobs();
        let of_another_job = jobs
            .iter()
            .filter(|(number, _)| Some(**number) != self.job)
            .flat_map(|(_, writes)| writes.unended())
            .any(|unended| there.is_some() && unended.there == there);
        if of_another_job {
            return Err(std::io::Error::other(UNENDED_WRITE));
        }
        self.note_open(&mut jobs, there);
        Ok(())
    }

    /// Notes the new file that is open as `destination`, which the write has created to copy its content into, as
    /// [`Self::writes_into`] does. A job given up on right before that writes the file all the same.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn created(&self, destination: &std::fs::File) {
        let there = open_file_id(destination);
        self.note_open(&mut jobs(), there);
    }

    /// Notes the open file with the identity `there` among the files of this write's job in `jobs`.
    #[cfg(not(target_arch = "wasm32"))]
    fn note_open(&self, jobs: &mut BTreeMap<u64, Writes>, there: Option<(u64, u64)>) {
        let Some(writes) = self.job.and_then(|job| jobs.get_mut(&job)) else { return };
        let mut files = self.files.borrow_mut();
        let opened = files.last().map(|file| WrittenFile { there, ..file.clone() });
        if let Some(opened) = opened.filter(|opened| !files.contains(opened)) {
            writes.files.push(opened.clone());
            files.push(opened);
        }
    }

    /// Notes the file at `path` for this write, which `begins` with it or goes on.
    fn note(&self, path: &Path, begins: bool) -> std::io::Result<()> {
        if self.job.is_none() && !any_unended() {
            return Ok(());
        }
        // Without a lookup, which can take long in a network folder.
        if self.job.is_some_and(given_up) {
            return Err(std::io::Error::other(Cancelled));
        }
        if names_unended(path) {
            return Err(std::io::Error::other(UNENDED_WRITE));
        }
        let target = WrittenFile::at(path);
        let mut jobs = jobs();
        if self.job.and_then(|job| jobs.get(&job)).is_some_and(|writes| writes.given_up) {
            return Err(std::io::Error::other(Cancelled));
        }
        if jobs.values().flat_map(Writes::unended).any(|unended| unended.is_written_by(&target)) {
            return Err(std::io::Error::other(UNENDED_WRITE));
        }
        let Some(writes) = self.job.and_then(|job| jobs.get_mut(&job)) else { return Ok(()) };
        writes.begun += u64::from(begins);
        let mut files = self.files.borrow_mut();
        if !files.contains(&target) {
            writes.files.push(target.clone());
            files.push(target);
        }
        Ok(())
    }
}

impl Drop for BegunWrite {
    fn drop(&mut self) {
        let Some(job) = self.job else { return };
        let mut jobs = jobs();
        let Some(writes) = jobs.get_mut(&job) else { return };
        for file in self.files.take() {
            if let Some(at) = writes.files.iter().position(|open| *open == file) {
                writes.files.remove(at);
            }
        }
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
