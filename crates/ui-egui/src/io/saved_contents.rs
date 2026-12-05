//! The bytes of each open document's file as the app last read or wrote them, kept as a SHA-256
//! digest (#10734). Save asks before replacing a file another app changed, and the save flow
//! counts a new change time or a new inode as a change. A cloud-sync folder sets
//! attributes on a file after uploading it, or puts the same bytes back as a new file. When the
//! file on disk still holds the bytes the app wrote, Save writes without asking.
//!
//! Files are read and digested on threads of their own: a file in a cloud folder may have to be
//! downloaded first.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use craft::host::Wake;
use craft::platform::watch::FileStamp;
use sha2::{Digest, Sha256};

/// A version of a document's file: its path, its stamp when read, and the digest of its bytes.
#[derive(Clone)]
struct Version {
    path: PathBuf,
    stamp: FileStamp,
    digest: [u8; 32],
}

#[derive(Default)]
struct State {
    versions: HashMap<u64, Version>,
    /// Counts the notes of each document: a digest taken for an older note is dropped.
    notes: HashMap<u64, u64>,
    /// The digest being taken for each document's newest note.
    pending: HashMap<u64, JoinHandle<()>>,
}

/// The digests of the open documents' files.
pub(crate) struct SavedContents {
    state: Arc<Mutex<State>>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SavedContents {
    /// No digests yet.
    pub(crate) fn new() -> Self {
        Self { state: Arc::default() }
    }

    /// The app just read or wrote document `key`'s file at `path`, and `stamp` is that version.
    /// The file is opened and its digest taken on a thread of its own. Any stamp change
    /// before or during the read leaves no digest, so Save asks on a change.
    pub(crate) fn note(&self, key: u64, path: &Path, stamp: FileStamp) {
        let note = {
            let mut state = lock(&self.state);
            state.versions.remove(&key);
            state.pending.remove(&key);
            let note = state.notes.entry(key).or_default();
            *note = note.wrapping_add(1);
            *note
        };
        let state = Arc::clone(&self.state);
        let path = path.to_path_buf();
        let work = move || {
            let Ok(file) = File::open(&path) else { return };
            let Some(digest) = digest_of(file, stamp) else { return };
            let mut state = lock(&state);
            if state.notes.get(&key) == Some(&note) {
                state.versions.insert(key, Version { path, stamp, digest });
            }
        };
        // Without a thread nothing is recorded, and Save asks on any change, as before.
        if let Ok(handle) = std::thread::Builder::new().name("vectorcraft-file-digest".into()).spawn(work) {
            lock(&self.state).pending.insert(key, handle);
        }
    }

    /// Starts comparing document `key`'s file at `path` with the version the app last read or
    /// wrote, on a thread of its own that first waits for that version's digest. The answer is
    /// the file's version now when it holds the same bytes, and `None` when the bytes differ, the
    /// file can't be read, or no digest of `path` was taken. `wake` runs once the answer is sent,
    /// so a frame collects it. `None` here when no thread starts.
    pub(crate) fn check(&self, key: u64, path: &Path, wake: Wake) -> Option<Receiver<Option<FileStamp>>> {
        let pending = lock(&self.state).pending.remove(&key);
        let state = Arc::clone(&self.state);
        let path = path.to_path_buf();
        let (send, answer) = mpsc::channel();
        let work = move || {
            if let Some(handle) = pending {
                // A digest thread that panicked recorded nothing.
                let _ = handle.join();
            }
            // The caller may be gone (its document closed): the answer is dropped.
            let _ = send.send(unchanged(&state, key, &path));
            wake.wake();
        };
        std::thread::Builder::new().name("vectorcraft-file-check".into()).spawn(work).ok().map(|_| answer)
    }

    /// Document `key` closed: its digest is dropped, and one still being taken is not recorded.
    pub(crate) fn forget(&self, key: u64) {
        let mut state = lock(&self.state);
        state.versions.remove(&key);
        state.pending.remove(&key);
        let note = state.notes.entry(key).or_default();
        *note = note.wrapping_add(1);
    }

    /// Drops closed documents' versions, pending handles and note counters only when needed.
    /// Removing a note counter prevents its digest thread from recording a version later.
    pub(crate) fn retain_open(&self, open: impl Iterator<Item = u64> + Clone) {
        let mut state = lock(&self.state);
        let is_open = |key: &u64| open.clone().any(|uid| uid == *key);
        if state.notes.keys().any(|key| !is_open(key)) {
            state.versions.retain(|key, _| is_open(key));
            state.pending.retain(|key, _| is_open(key));
            state.notes.retain(|key, _| is_open(key));
        }
    }
}

/// [`SavedContents::check`]'s answer, on its thread.
fn unchanged(state: &Mutex<State>, key: u64, path: &Path) -> Option<FileStamp> {
    let version = lock(state).versions.get(&key).filter(|v| v.path == path).cloned()?;
    let now = FileStamp::at(path)?;
    if now.len() != version.stamp.len() || digest_of(File::open(path).ok()?, now)? != version.digest || FileStamp::at(path) != Some(now) {
        return None;
    }
    if let Some(v) = lock(state).versions.get_mut(&key).filter(|v| v.digest == version.digest) {
        v.stamp = now;
    }
    Some(now)
}

/// The digest of `file`, read while its full stamp stays at `stamp`; `None` when the stamp
/// differs or the file can't be read. A Unix change time alone can also signal changed bytes.
fn digest_of(mut file: File, stamp: FileStamp) -> Option<[u8; 32]> {
    if !file.metadata().is_ok_and(|m| FileStamp::of(&m) == stamp) {
        return None;
    }
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(buffer.get(..n)?);
    }
    file.metadata().is_ok_and(|m| FileStamp::of(&m) == stamp).then(|| hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retaining_open_documents_drops_closed_documents_state() {
        let folder = crate::tests_folder::Folder::new("saved-contents-retain");
        let file = folder.file("document", b"saved contents");
        let path = Path::new(&file);
        let stamp = FileStamp::at(path).unwrap();
        let contents = SavedContents::new();
        for uid in [1, 2] {
            contents.note(uid, path, stamp);
            assert!(contents.check(uid, path, Wake::none()).unwrap().recv().unwrap().is_some());
        }
        // A third document closes while its digest handle is still retained.
        contents.note(3, path, stamp);
        contents.retain_open([2].into_iter());

        {
            let state = lock(&contents.state);
            for uid in [1, 3] {
                assert!(!state.versions.contains_key(&uid));
                assert!(!state.pending.contains_key(&uid));
                assert!(!state.notes.contains_key(&uid));
            }
        }
        assert!(contents.check(1, path, Wake::none()).unwrap().recv().unwrap().is_none());
        assert!(contents.check(3, path, Wake::none()).unwrap().recv().unwrap().is_none());
        assert!(contents.check(2, path, Wake::none()).unwrap().recv().unwrap().is_some());
    }
}
