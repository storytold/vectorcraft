//! The files that background jobs write. A canceled job whose write does not end can be given up on
//! ([`WriteJob::give_up`]). That write can still replace its file, so until it ends no other writer here
//! writes the file, and the job begins no other one.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use vectorcraft_doc::cancel::Cancelled;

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
    fn at(path: &str) -> Self {
        let file = created_file_key(path);
        let folder = file.parent().and_then(entry_identity);
        Self { path: path.into(), file, folder, there: file_id(Path::new(path)) }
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
    jobs().values().flat_map(Writes::unended).any(|file| file.path == Path::new(path))
}

/// Whether a job given up on still writes a file.
fn any_unended() -> bool {
    jobs().values().any(|writes| !writes.unended().is_empty())
}

/// An error while a job given up on can still replace the file that `path` leads to.
pub(super) fn refuse_unended(path: &str) -> Result<()> {
    let refused = is_unended(path)
        || any_unended() && {
            let target = WrittenFile::at(path);
            jobs().values().flat_map(Writes::unended).any(|unended| unended.is_written_by(&target))
        };
    if refused { Err(EngineError::Other(format!("{path}: {UNENDED_WRITE}"))) } else { Ok(()) }
}

/// Notes that the job of this thread, if any, writes the file at `path` until the value returned is dropped. An error
/// for a job given up on, and while such a job can still replace that file.
pub(super) fn begin(path: &str) -> std::io::Result<BegunWrite> {
    let running = RUNNING.get();
    if running.is_none() && !any_unended() {
        return Ok(BegunWrite(None));
    }
    let target = WrittenFile::at(path);
    let mut jobs = jobs();
    if running.and_then(|job| jobs.get(&job)).is_some_and(|writes| writes.given_up) {
        return Err(std::io::Error::other(Cancelled));
    }
    if jobs.values().flat_map(Writes::unended).any(|unended| unended.is_written_by(&target)) {
        return Err(std::io::Error::other(UNENDED_WRITE));
    }
    let Some((job, writes)) = running.and_then(|job| Some((job, jobs.get_mut(&job)?))) else { return Ok(BegunWrite(None)) };
    writes.begun += 1;
    writes.files.push(target.clone());
    Ok(BegunWrite(Some((job, target))))
}

/// A file that a job, given by its number, writes until this is dropped. `None` on a thread without a job.
pub(super) struct BegunWrite(Option<(u64, WrittenFile)>);

impl BegunWrite {
    /// An error when the job was given up on. The writer asks right before it creates or replaces the file.
    pub(super) fn check(&self) -> std::io::Result<()> {
        match &self.0 {
            Some((job, _)) if given_up(*job) => Err(std::io::Error::other(Cancelled)),
            _ => Ok(()),
        }
    }
}

impl Drop for BegunWrite {
    fn drop(&mut self) {
        let Some((job, file)) = self.0.take() else { return };
        let mut jobs = jobs();
        let Some(writes) = jobs.get_mut(&job) else { return };
        if let Some(at) = writes.files.iter().position(|open| *open == file) {
            writes.files.remove(at);
        }
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
