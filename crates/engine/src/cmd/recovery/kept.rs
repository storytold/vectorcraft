//! The recovery copies kept for saves whose folder has not been flushed. A save waits for the flush of
//! the folder it writes into for a bounded time only, and until that folder has been flushed a power
//! failure can bring back the file that the save replaced. The copy of a document that such a save leaves
//! without unsaved work stays until then, also when the document is closed or the app quits. Its details
//! name the files of the save in such folders ([`Meta::saved_files`]), with the linked images that the save
//! left as they were. A power failure does not undo the save's other files. While the files named are on
//! disk as they were saved, the copy has nothing to recover, so it is not offered as one that a crash left.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vectorcraft_format::Unflushed;
use web_time::Instant;

use super::{DOC_EXT, META_EXT, Meta, Owner, RecoveryStore, holding, remove_copy_files, slot_of, tidy_after_removal, turn_within};
use crate::Session;
use crate::cmd::fileio;
use crate::cmd::library::EditedItem;

/// How long saved files are looked at, for all the copies that a command lists, restores or discards.
#[cfg(not(test))]
pub(super) const LOOK_WAIT: Duration = Duration::from_secs(2);
/// A test waits for the answer, however busy the computer is.
#[cfg(test)]
pub(super) const LOOK_WAIT: Duration = Duration::MAX;

/// How long the details of all kept copies together wait for another copy that is being written as the app quits,
/// and after a command that wrote a library.
pub(super) const QUIT_WAIT: Duration = Duration::from_secs(1);

/// A version of a file that a save wrote. A version read back without its path or SHA-256 matches no file.
/// A version read back without its length can match only an empty file. A copy whose details match no file
/// is offered.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct FileVersion {
    path: String,
    /// Its length in bytes.
    size: u64,
    /// The SHA-256 of its contents, in hexadecimal.
    sha256: String,
}

/// A write of a file by this session, which kept what the version before it had apart from the change.
#[derive(Clone, Debug)]
pub(crate) struct Rewrite {
    /// The SHA-256 of the version that it replaced.
    pub(crate) before: [u8; 32],
    pub(crate) now: FileVersion,
}

fn hexadecimal(sha256: [u8; 32]) -> String {
    sha256.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl FileVersion {
    /// The version at `path` that has the contents `bytes`.
    pub(crate) fn holding(path: &str, bytes: &[u8]) -> Self {
        Self::new(path, bytes.len() as u64, <sha2::Sha256 as sha2::Digest>::digest(bytes).into())
    }

    /// The version at `path` that has the length `size` and contents with the SHA-256 `sha256`.
    pub(crate) fn new(path: &str, size: u64, sha256: [u8; 32]) -> Self {
        Self { path: fileio::absolute_path(path), size, sha256: hexadecimal(sha256) }
    }

    /// Whether this is the version that `rewrite` replaced.
    fn is_before(&self, rewrite: &Rewrite) -> bool {
        self.path == rewrite.now.path && self.sha256 == hexadecimal(rewrite.before)
    }

    /// Whether the file is still this version. Not known, and so `false`, where the file may not be read.
    #[cfg(not(target_arch = "wasm32"))]
    fn is_there(&self) -> bool {
        fileio::file_stamp(&self.path).is_some_and(|(size, _)| size == self.size)
            && fileio::file_sha256(&self.path).is_some_and(|sha256| Self::new(&self.path, self.size, sha256) == *self)
    }

    /// Starts a flush of the file's folder and gives what tells when it has worked; nothing when it has already.
    #[cfg(not(target_arch = "wasm32"))]
    fn start_flush(&self) -> Vec<Unflushed> {
        let path = std::path::Path::new(&self.path);
        // A flush that fails is one of those noted.
        let (_, writes) = vectorcraft_format::noting_unflushed(|| vectorcraft_format::start_parent_flush(path));
        writes
    }
}

/// What `look` finds, when it answers within `wait`, which goes down by the time that the answer took. A
/// network folder may never answer. The look then goes on without anyone waiting for it.
#[cfg(not(target_arch = "wasm32"))]
fn within<T: Send + 'static>(wait: &mut Duration, look: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    if wait.is_zero() {
        return None;
    }
    let (answer, answered) = std::sync::mpsc::channel();
    let asked = std::time::Instant::now();
    let work = move || {
        // Nobody listens any more when the look took too long.
        let _ = answer.send(look());
    };
    std::thread::Builder::new().name("vectorcraft-saved-files".into()).spawn(work).ok()?;
    let found = answered.recv_timeout(*wait).ok().flatten();
    *wait = wait.saturating_sub(asked.elapsed());
    found
}

/// A file of a save whose folder was not known to be flushed: one that the save wrote, or a linked image that
/// it left as it was.
#[derive(Clone, Debug)]
pub(crate) struct UnflushedFile {
    /// Its version; `None` when it is not known.
    pub(crate) version: Option<FileVersion>,
    /// What tells when its folder has been flushed.
    pub(crate) writes: Vec<Unflushed>,
}

/// The last save of a file whose folder was not known to be flushed when the save returned.
pub(super) struct UnflushedSave {
    /// The file the save wrote the document to.
    path: String,
    /// The item of the library in that file, for a document that is saved into a library.
    item: Option<EditedItem>,
    /// The document saved, while it was not saved anywhere else since.
    uid: Option<u64>,
    writes: Vec<Unflushed>,
    /// The versions of its files in such folders; `None` when one is not known.
    files: Option<Vec<FileVersion>>,
    /// The copy kept for this save. While `needs_copy`, it is one of an earlier save of the same file.
    copy: Option<Kept>,
    /// No copy has been kept for this save yet. The next one that the document needs no more is ([`retire`]).
    needs_copy: bool,
}

impl UnflushedSave {
    fn flushed(&self) -> bool {
        self.writes.iter().all(Unflushed::flushed)
    }
}

/// A copy that no document needs any more.
struct Kept {
    store: Arc<dyn RecoveryStore>,
    /// Its name in the store.
    file: String,
    /// Its details name the saved files.
    noted: bool,
}

impl Kept {
    fn is(&self, store: &dyn RecoveryStore, file: &str) -> bool {
        self.file == file && self.store.location() == store.location()
    }

    /// Whether the store still has it. Yes when that cannot be told.
    fn is_there(&self) -> bool {
        let area = self.file.split_once('/').map_or("", |(area, _)| area);
        let entry = format!("{}{DOC_EXT}", self.file);
        self.store.list_area(area).map_or(true, |names| names.contains(&entry))
    }

    fn remove(&self, s: &Session) -> Result<(), String> {
        let store = self.store.as_ref();
        holding(s, store, &self.file, || remove_copy_files(store, &self.file))
    }

    /// [`Self::remove`] for a copy whose job is not done: an error while a copy is being written, which can be
    /// this one.
    fn remove_unless_writing(&self, s: &Session) -> Result<(), String> {
        let store = self.store.as_ref();
        holding(s, store, &self.file, || {
            let _turn = turn_within(Duration::ZERO)?;
            remove_copy_files(store, &self.file)
        })
    }

    /// Names the saved `files` in its details, unless they do already. Another copy that is being written
    /// gets until `deadline` to finish. What fails is tried again by the next [`settle_within`].
    fn note(&mut self, s: &Session, files: &[FileVersion], deadline: Instant) {
        if self.noted {
            return;
        }
        let store = self.store.as_ref();
        let named = holding(s, store, &self.file, || {
            let _turn = turn_within(deadline.saturating_duration_since(Instant::now()))?;
            let name = format!("{}{META_EXT}", self.file);
            let mut meta: Meta = serde_json::from_slice(&store.read(&name)?).map_err(|e| e.to_string())?;
            meta.saved_files = files.to_vec();
            store.write(&name, &serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?)
        });
        self.noted = named.is_ok();
    }
}

/// Document `uid` was saved to the file at `path`, for a library as its item `item`. `unflushed` are the
/// files of that save whose folder was not known to be flushed. When there are none, the copies kept for
/// earlier saves of that file go.
pub(crate) fn saved(s: &mut Session, uid: u64, path: &str, item: Option<&EditedItem>, unflushed: Vec<UnflushedFile>) {
    let writes: Vec<Unflushed> = unflushed.iter().flat_map(|file| file.writes.iter().cloned()).collect();
    let files: Option<Vec<FileVersion>> = unflushed.into_iter().map(|file| file.version).collect();
    let saves = &mut s.recovery.unflushed;
    for save in saves.iter_mut() {
        if save.uid == Some(uid) {
            save.uid = None;
        }
        // The flush that this save still needs is enough for the earlier ones, whose version is gone.
        if save.path == path {
            save.writes.clone_from(&writes);
            save.files.clone_from(&files);
            if let Some(copy) = &mut save.copy {
                copy.noted = false;
            }
        }
    }
    if !writes.is_empty() {
        match saves.iter_mut().find(|save| save.path == path && save.item.as_ref() == item) {
            Some(save) => (save.uid, save.needs_copy) = (Some(uid), true),
            None => {
                saves.push(UnflushedSave { path: path.to_string(), item: item.cloned(), uid: Some(uid), writes, files, copy: None, needs_copy: true })
            }
        }
    }
    choose_late_job(s, uid, path, item);
    settle(s);
}

/// Document `uid` was saved to the file at `path`, as its item `item`, for which an earlier save may have kept a
/// copy. Of the jobs for that copy that are not done, only the last one with the work saved now still writes it.
/// Once the file's folder has been flushed, no job writes a copy kept for that file any more, whatever its item.
fn choose_late_job(s: &Session, uid: u64, path: &str, item: Option<&EditedItem>) {
    let saved = s.documents().iter().find(|st| st.uid == uid);
    for save in s.recovery.unflushed.iter().filter(|save| save.path == path) {
        let flushed = save.flushed();
        if !flushed && save.item.as_ref() != item {
            continue;
        }
        let Some(slot) = save.copy.as_ref().and_then(|copy| slot_of(s, copy.store.as_ref(), &copy.file)) else { continue };
        let job = saved.filter(|_| !flushed).map_or(0, |st| slot.job_with_saved_work(st));
        slot.saved_job.store(job, Ordering::SeqCst);
    }
}

/// Document `uid` needs its copy `file` in `store` no more. The copy goes, unless the folder of the
/// document's last save is not known to be flushed, no copy has been kept for that save yet, and the document has
/// no other copy, which is newer. Then it is kept, in place of the one of an earlier save. A copy of changes that
/// are given up after the save thus leaves the kept one as it is. No job writes other work over a kept copy. The
/// last job made before, if it has the work that was saved, still writes it: the copy can be older.
pub(super) fn retire(s: &mut Session, uid: u64, store: &Arc<dyn RecoveryStore>, file: &str) -> Result<(), String> {
    let copy = Kept { store: store.clone(), file: file.to_string(), noted: false };
    let newest = !s.documents().iter().any(|st| st.uid == uid && st.recovery.as_ref().is_some_and(|other| other.file != file));
    let needs_it = |save: &UnflushedSave| newest && save.uid == Some(uid) && save.needs_copy && !save.flushed();
    let needed_by = s.recovery.unflushed.iter().position(needs_it);
    if let Some(slot) = slot_of(s, store.as_ref(), file) {
        let saved = needed_by.and_then(|_| s.documents().iter().find(|st| st.uid == uid));
        let files = needed_by.and_then(|at| s.recovery.unflushed.get(at)).and_then(|save| save.files.as_deref());
        slot.name_saved_files(files.unwrap_or_default());
        // First, so that a job that is about to write finds either the copy in use or the copy kept.
        slot.saved_job.store(saved.map_or(0, |st| slot.job_with_saved_work(st)), Ordering::SeqCst);
        slot.retired.store(true, Ordering::SeqCst);
    }
    let Some(save) = needed_by.and_then(|at| s.recovery.unflushed.get_mut(at)) else {
        return copy.remove(s);
    };
    save.needs_copy = false;
    let before = save.copy.replace(copy).filter(|before| !before.is(store.as_ref(), file));
    if let Some(before) = before {
        if let Some(slot) = slot_of(s, before.store.as_ref(), &before.file) {
            slot.saved_job.store(0, Ordering::SeqCst);
        }
        if let Err(e) = before.remove(s) {
            log::warn!("Could not clean up superseded recovery copy {}: {e}", before.file);
        }
    }
    settle(s);
    Ok(())
}

/// Whether document `uid` has a last save whose folder is not known to be flushed.
pub(super) fn waits_for_flush(s: &Session, uid: u64) -> bool {
    s.recovery.unflushed.iter().any(|save| save.uid == Some(uid) && !save.flushed())
}

/// The job that stored the copy `file` in `store` is done, and the document has needed the copy no more since the
/// job was made ([`retire`]). The copy goes, unless it is kept for a save.
pub(super) fn finish_retired(s: &mut Session, store: &Arc<dyn RecoveryStore>, file: &str) {
    let mut kept = s.recovery.unflushed.iter_mut().filter_map(|save| save.copy.as_mut());
    if let Some(copy) = kept.find(|copy| copy.is(store.as_ref(), file)) {
        // The saved files could not be named in the details while the job wrote these.
        copy.noted = false;
        settle(s);
        return;
    }
    let copy = Kept { store: store.clone(), file: file.to_string(), noted: false };
    if copy.is_there()
        && let Err(e) = copy.remove(s)
    {
        log::warn!("Could not clean up recovery copy {file}: {e}");
    }
}

/// Whether this session keeps the copy `file` in `store` for a save.
fn keeps(s: &Session, store: &dyn RecoveryStore, file: &str) -> bool {
    s.recovery.unflushed.iter().filter_map(|save| save.copy.as_ref()).any(|copy| copy.is(store, file))
}

/// The names of the copies kept in area `area` of `store`.
pub(super) fn kept_in(s: &Session, store: &dyn RecoveryStore, area: &str) -> Vec<String> {
    let copies = s.recovery.unflushed.iter().filter_map(|save| save.copy.as_ref());
    let here = copies.filter(|copy| copy.store.location() == store.location() && copy.file.split_once('/').is_some_and(|(a, _)| a == area));
    here.map(|copy| copy.file.clone()).collect()
}

/// The saves go by the new version of each library's file that this session wrote in place of the version they go by.
/// A save whose version another program replaced goes on with that version: the new one can lack the saved item.
fn follow_libraries(rewrites: &[Rewrite], saves: &mut [UnflushedSave]) {
    for rewrite in rewrites {
        for save in &mut *saves {
            for file in save.files.iter_mut().flatten().filter(|file| file.is_before(rewrite)) {
                file.clone_from(&rewrite.now);
                if let Some(copy) = &mut save.copy {
                    copy.noted = false;
                }
            }
        }
    }
}

/// After a command that wrote a library: the details of the kept copies name the new version of its file at once,
/// or at the next heartbeat when another copy is being written for longer than [`QUIT_WAIT`].
pub(crate) fn note_rewrites(s: &mut Session) {
    if s.libraries.has_rewrites() {
        settle_within(s, QUIT_WAIT);
    }
}

/// The copies kept for saves whose folder has been flushed since go. The details of the others name the
/// saved files, a library's file as it was last written here ([`follow_libraries`]). Saves, the heartbeat
/// and the commands for the copies run this, the latter also in an app
/// without a heartbeat.
pub(super) fn settle(s: &mut Session) {
    settle_within(s, Duration::ZERO);
}

/// [`settle`], in which another copy that is being written gets `wait` to finish, for all kept copies together.
pub(super) fn settle_within(s: &mut Session, wait: Duration) {
    let deadline = Instant::now() + wait;
    let mut saves = std::mem::take(&mut s.recovery.unflushed);
    follow_libraries(&s.libraries.take_rewrites(), &mut saves);
    saves.retain_mut(|save| {
        if save.flushed() {
            let Some(copy) = &save.copy else { return false };
            let removed = match slot_of(s, copy.store.as_ref(), &copy.file) {
                // The job with the saved work can still write the copy, which waits for its end.
                Some(slot) if slot.saved_job.load(Ordering::SeqCst) != 0 => return true,
                Some(_) => copy.remove_unless_writing(s),
                None => copy.remove(s),
            };
            // One that cannot be removed now is tried again.
            if removed.is_err() {
                return copy.is_there();
            }
            tidy_after_removal(s, copy.store.as_ref(), &copy.file);
            return false;
        }
        if let (Some(copy), Some(files)) = (&mut save.copy, &save.files) {
            if let Some(slot) = slot_of(s, copy.store.as_ref(), &copy.file) {
                slot.name_saved_files(files);
            }
            copy.note(s, files, deadline);
        }
        save.uid.is_some() || save.copy.is_some()
    });
    s.recovery.unflushed = saves;
}

/// What tells when the folders of `files` have been flushed, if each file is on disk as it was saved.
/// `None` when one is not, when the caller may not read one, or when that is not known within `wait`
/// ([`within`]). A look holds a clone of `looking` until it is done, and no other one starts before that.
#[cfg(not(target_arch = "wasm32"))]
fn on_disk(looking: &Arc<()>, files: &[FileVersion], wait: &mut Duration) -> Option<Vec<Unflushed>> {
    if Arc::strong_count(looking) > 1 {
        return None;
    }
    let (looking, files, scope) = (looking.clone(), files.to_vec(), crate::file_access::ScopeHandle::capture());
    let look = move || {
        // It goes before the answer is sent.
        let _looking = looking;
        files.iter().all(FileVersion::is_there).then(|| files.iter().flat_map(FileVersion::start_flush).collect())
    };
    within(wait, move || scope.run(look))
}

/// The browser has no files on disk.
#[cfg(target_arch = "wasm32")]
fn on_disk(_: &Arc<()>, _: &[FileVersion], _: &mut Duration) -> Option<Vec<Unflushed>> {
    None
}

/// Whether the copy `file` in `store`, which has the details `meta` and is in an area of `who`, has nothing
/// to recover: this session keeps it for a save, or an app that is gone did and the saved files are on disk
/// as they were saved. This session then goes on keeping it until their folders have been flushed, and does
/// not look at the files again: a later change of them is another program's, as a power failure ends the
/// session. The files are looked at for `wait` at most, which goes down by the time that this took. They are not
/// looked at while an earlier look has no answer yet.
pub(super) fn is_kept(s: &mut Session, store: &Arc<dyn RecoveryStore>, file: &str, meta: &Meta, who: Owner, wait: &mut Duration) -> bool {
    if keeps(s, store.as_ref(), file) {
        return true;
    }
    let Some(first) = meta.saved_files.first().filter(|_| who == Owner::Gone) else { return false };
    let Some(writes) = on_disk(&s.recovery.looking, &meta.saved_files, wait) else { return false };
    s.recovery.unflushed.push(UnflushedSave {
        path: first.path.clone(),
        item: None,
        uid: None,
        writes,
        files: Some(meta.saved_files.clone()),
        copy: Some(Kept { store: store.clone(), file: file.to_string(), noted: true }),
        needs_copy: false,
    });
    true
}

/// Only Unix flushes the folder of a file.
#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};
    use vectorcraft_format::HeldFolder;
    use vectorcraft_testkit::TempDir;

    use super::*;
    use crate::cmd::recovery::{self, FolderStore, RecoveryJob, forget_all, heartbeat};

    fn run(s: &mut Session, command: &str, params: Value) -> Value {
        s.execute(command, &params).unwrap_or_else(|e| panic!("{command} {params}: {e}"))
    }

    /// An app that keeps its copies in the folder `recovery`, with nothing open.
    fn app(recovery: &Path) -> Session {
        let mut s = Session::new();
        s.prefs.recovery_folder = recovery.to_str().unwrap().to_string();
        s
    }

    fn draw(s: &mut Session) {
        run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}));
    }

    /// An app with one document, which has the file `name` in the folder `files` and a change since that only
    /// its recovery copy holds. The path of that file.
    fn app_with_change(recovery: &Path, files: &Path, name: &str) -> (Session, PathBuf) {
        let mut s = app(recovery);
        run(&mut s, "file.new", json!({"width": 50, "height": 50}));
        draw(&mut s);
        let path = files.join(name);
        run(&mut s, "document.save", json!({"path": path}));
        draw(&mut s);
        run(&mut s, "file.recovery.save", json!({}));
        (s, path)
    }

    /// The copies in the folder `recovery`.
    fn copies(recovery: &Path) -> Vec<String> {
        let names = FolderStore::new(recovery).list().unwrap();
        names.iter().filter_map(|name| name.strip_suffix(DOC_EXT)).map(str::to_string).collect()
    }

    /// The copies that `s` lists.
    fn listed(s: &mut Session) -> Vec<String> {
        let reply = run(s, "file.recovery.list", json!({}));
        reply["copies"].as_array().unwrap().iter().map(|copy| copy["file"].as_str().unwrap().to_string()).collect()
    }

    /// The copy of a saved document stays until the folder of its file has been flushed, by the flush that
    /// was late or by the one of a later save. Meanwhile it is not listed.
    #[test]
    fn a_copy_stays_until_the_folder_of_the_saved_file_has_been_flushed() {
        let script = json!({"source": "vc.run('document.save', {});", "name": "save.js"});
        for (command, params) in [("document.save", json!({})), ("script.run", script)] {
            for works in [true, false] {
                let (recovery, files) = (TempDir::new("kept-copies"), TempDir::new("kept-files"));
                let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
                let copy = copies(&recovery);
                assert_eq!(copy, listed(&mut s));
                let folder = HeldFolder::new(&files).unwrap();
                run(&mut s, command, params.clone());
                assert!(!s.doc().unwrap().has_unsaved_work(), "{command} saved nothing");
                heartbeat(&mut s);
                assert_eq!((copies(&recovery), listed(&mut s)), (copy.clone(), vec![]), "{command}: the folder has not answered");
                folder.answer(works);
                heartbeat(&mut s);
                assert_eq!(copies(&recovery), if works { vec![] } else { copy }, "{command}: the folder has answered, {works}");
                draw(&mut s);
                run(&mut s, "document.save", json!({}));
                assert_eq!(copies(&recovery), Vec::<String>::new(), "{command}: the folder was flushed for the next save");
            }
        }
    }

    /// A copy kept as the app quits is not offered by the next one while the saved file is on disk, and goes
    /// once the folder has been flushed. It is offered when the older file is there again, as after a power
    /// failure.
    #[test]
    fn a_kept_copy_is_offered_when_the_older_file_is_back() {
        for name in ["doc.vectorcraft", "doc.svg"] {
            for older_is_back in [false, true] {
                let case = format!("{name}, the older file is back: {older_is_back}");
                let (recovery, files) = (TempDir::new("kept-quit"), TempDir::new("kept-quit-files"));
                let (mut s, path) = app_with_change(&recovery, &files, name);
                let (copy, older) = (copies(&recovery), std::fs::read(&path).unwrap());
                let folder = HeldFolder::new(&files).unwrap();
                run(&mut s, "document.save", json!({}));
                forget_all(&mut s);
                drop(s);
                assert_eq!(copies(&recovery), copy, "{case}");
                if older_is_back {
                    std::fs::write(&path, older).unwrap();
                }
                let mut next = app(&recovery);
                assert_eq!(listed(&mut next), if older_is_back { copy } else { vec![] }, "{case}");
                let restored = run(&mut next, "file.recovery.restore", json!({}));
                let offered = usize::from(older_is_back);
                assert_eq!(restored["restored"].as_array().unwrap().len(), offered, "{case}: {restored}");
                folder.answer(true);
                heartbeat(&mut next);
                // A restored document is unsaved work, with a copy of its own.
                assert_eq!((copies(&recovery).len(), listed(&mut next).len()), (offered, offered), "{case}");
            }
        }
    }

    /// An app without a heartbeat removes the copies of a folder that has been flushed when it runs a command for
    /// the copies. The images of the last copy go too, and so does the area of the app that is gone.
    #[test]
    fn a_command_for_the_copies_removes_those_of_a_flushed_folder() {
        for command in ["file.recovery.list", "file.recovery.restore", "file.recovery.discard"] {
            let (recovery, files) = (TempDir::new("kept-command"), TempDir::new("kept-command-files"));
            let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
            run(&mut s, "object.rasterize", json!({"ppi": 72}));
            let saved = run(&mut s, "file.recovery.save", json!({}));
            assert!(saved["saved"][0]["imageBytes"].as_u64().unwrap() > 0, "{command}: the copy has an image");
            let folder = HeldFolder::new(&files).unwrap();
            run(&mut s, "document.save", json!({}));
            let copy = copies(&recovery);
            drop(s);
            let mut next = app(&recovery);
            run(&mut next, command, json!({}));
            assert_eq!((copies(&recovery), copy.len()), (copy, 1), "{command}: the folder has not answered");
            folder.answer(true);
            run(&mut next, command, json!({}));
            assert!(std::fs::read_dir(&*recovery).unwrap().next().is_none(), "{command}: the folder has answered");
        }
    }

    /// A look at saved files that does not answer in time is not waited for any longer, and no further one starts.
    #[test]
    fn a_look_that_does_not_answer_ends_the_looks() {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let mut wait = Duration::from_millis(1);
        assert_eq!(within(&mut wait, move || held.recv().ok()), None);
        assert_eq!((wait, within(&mut wait, || Some(()))), (Duration::ZERO, None));
        drop(release);
    }

    /// A kept copy is offered when nobody could look at its saved file in time, and while an earlier look has no
    /// answer yet.
    #[test]
    fn a_kept_copy_is_offered_when_its_file_is_not_looked_at() {
        let (recovery, files) = (TempDir::new("kept-in-time"), TempDir::new("kept-in-time-files"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        let _folder = HeldFolder::new(&files).unwrap();
        run(&mut s, "document.save", json!({}));
        drop(s);
        let (mut next, file) = (app(&recovery), copies(&recovery).remove(0));
        let store = recovery::store(&next).unwrap();
        let meta = recovery::read_meta(store.as_ref(), &file);
        let earlier = next.recovery.looking.clone();
        let mut kept = |mut wait: Duration| is_kept(&mut next, &store, &file, &meta, Owner::Gone, &mut wait);
        let during_another = kept(Duration::MAX);
        drop(earlier);
        assert_eq!((during_another, kept(Duration::ZERO), kept(Duration::MAX)), (false, false, true));
    }

    /// Details that lack a part of the saved file's version do not tell whether that file is there: the copy is
    /// offered, with its title.
    #[test]
    fn a_kept_copy_is_offered_when_its_details_are_incomplete() {
        let (recovery, files) = (TempDir::new("kept-incomplete"), TempDir::new("kept-incomplete-files"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        let _folder = HeldFolder::new(&files).unwrap();
        run(&mut s, "document.save", json!({}));
        drop(s);
        let (store, file) = (FolderStore::new(&*recovery), copies(&recovery).remove(0));
        let name = format!("{file}{META_EXT}");
        let details: Value = serde_json::from_slice(&store.read(&name).unwrap()).unwrap();
        for part in ["path", "size", "sha256"] {
            let mut incomplete = details.clone();
            incomplete["saved_files"][0].as_object_mut().unwrap().remove(part).expect(part);
            store.write(&name, &serde_json::to_vec(&incomplete).unwrap()).unwrap();
            let reply = run(&mut app(&recovery), "file.recovery.list", json!({}));
            let listed = &reply["copies"][0];
            assert_eq!((&listed["file"], &listed["title"]), (&json!(file), &details["title"]), "without its {part}");
        }
    }

    /// A client that may not read the saved file is not told whether the file is as it was saved: its list
    /// names the copy.
    #[test]
    fn a_kept_copy_is_listed_where_the_saved_file_may_not_be_read() {
        use crate::file_access::{AutomationRoots, confine};

        let (recovery, files, other) = (TempDir::new("kept-scope"), TempDir::new("kept-scope-files"), TempDir::new("kept-scope-other"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        let copy = copies(&recovery);
        let _folder = HeldFolder::new(&files).unwrap();
        run(&mut s, "document.save", json!({}));
        drop(s);
        let listed_within = |root: &Path| {
            let roots = AutomationRoots::new(&[root], &[]).unwrap();
            confine(roots.as_ref(), || listed(&mut app(&recovery)))
        };
        assert_eq!((listed_within(&other), listed_within(&files)), (copy, vec![]));
    }

    /// The images that an SVG file links to are beside the path that it is saved to, which can be a link into
    /// another folder. A save that leaves an image as it is keeps the copy until the image's folder has been
    /// flushed too.
    #[test]
    fn a_copy_stays_until_the_folder_of_an_image_left_as_it_is_has_been_flushed() {
        use std::os::unix::fs::MetadataExt as _;

        let (recovery, files, elsewhere) = (TempDir::new("kept-image"), TempDir::new("kept-image-files"), TempDir::new("kept-image-elsewhere"));
        let mut s = app(&recovery);
        run(&mut s, "file.new", json!({"width": 50, "height": 50}));
        draw(&mut s);
        run(&mut s, "object.rasterize", json!({"ppi": 72}));
        let (file, link) = (elsewhere.join("doc.svg"), files.join("doc.svg"));
        run(&mut s, "document.save", json!({"path": file}));
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let folder = HeldFolder::new(&files).unwrap();
        let mut images = vec![];
        for save in ["the first save", "the next save"] {
            draw(&mut s);
            run(&mut s, "file.recovery.save", json!({}));
            let reply = run(&mut s, "document.save", json!({"path": link, "images": "link"}));
            images.push(std::fs::metadata(reply["linked"][0].as_str().unwrap()).unwrap().ino());
            heartbeat(&mut s);
            assert_eq!(copies(&recovery).len(), 1, "{save}: the folder of the image has not answered");
        }
        assert_eq!(images[0], images[1], "the next save left the image as it is");
        folder.answer(true);
        heartbeat(&mut s);
        assert_eq!(copies(&recovery), Vec::<String>::new());
    }

    /// The recovery job for the one document that needs a copy.
    fn job(s: &mut Session) -> RecoveryJob {
        let store = recovery::store(s).unwrap();
        let (mut jobs, _) = recovery::jobs(s, &store).unwrap();
        assert_eq!(jobs.len(), 1);
        jobs.remove(0)
    }

    /// A job from before the save that writes only after it puts the work that the save wrote into the kept copy,
    /// also when the folder has been flushed by then. The next launch offers that work when the older file is back,
    /// and nothing while the saved file is on disk. A newer job for the same work that was dropped unwritten, as the
    /// app drops those of a document whose job still runs, does not take its place.
    #[test]
    fn a_kept_copy_gets_the_saved_work_from_a_job_that_writes_late() {
        for (older_is_back, flushed, dropped) in [(false, false, false), (true, false, false), (false, true, false), (true, false, true)] {
            let case = format!("the older file is back: {older_is_back}, flushed before the job writes: {flushed}, a newer job dropped: {dropped}");
            let (recovery, files) = (TempDir::new("kept-late-work"), TempDir::new("kept-late-work-files"));
            let (mut s, path) = app_with_change(&recovery, &files, "doc.vectorcraft");
            let older = std::fs::read(&path).unwrap();
            draw(&mut s);
            let late = job(&mut s);
            if dropped {
                drop(job(&mut s));
            }
            let folder = HeldFolder::new(&files).unwrap();
            run(&mut s, "document.save", json!({}));
            let saved = recovery::object_count(&s.doc().unwrap().doc);
            if flushed {
                folder.answer(true);
                heartbeat(&mut s);
            }
            assert_eq!(copies(&recovery), [late.file.as_str()], "{case}: the copy waits for the job");
            assert_eq!(late.write().unwrap().get("superseded"), None, "{case}");
            let named = recovery::read_meta(late.store.as_ref(), &late.file).saved_files;
            assert_eq!(named.len(), 1, "{case}: the details name the saved file before the app hears of the job");
            late.finish(&mut s);
            assert_eq!(copies(&recovery).len(), usize::from(!flushed), "{case}");
            forget_all(&mut s);
            drop(s);
            if older_is_back {
                std::fs::write(&path, &older).unwrap();
            }
            let mut next = app(&recovery);
            let restored = run(&mut next, "file.recovery.restore", json!({}));
            assert_eq!(restored["restored"].as_array().unwrap().len(), usize::from(older_is_back), "{case}: {restored}");
            let found = next.doc().ok().map(|st| recovery::object_count(&st.doc));
            assert_eq!(found, older_is_back.then_some(saved), "{case}");
        }
    }

    /// A job from before the save has an edit that was undone before the save. It writes nothing over the kept copy.
    #[test]
    fn a_kept_copy_gets_no_work_that_was_undone_before_the_save() {
        let (recovery, files) = (TempDir::new("kept-undone"), TempDir::new("kept-undone-files"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        draw(&mut s);
        let late = job(&mut s);
        run(&mut s, "edit.undo", json!({}));
        let _folder = HeldFolder::new(&files).unwrap();
        run(&mut s, "document.save", json!({}));
        let kept = recovery.join(format!("{}{DOC_EXT}", late.file));
        let before = std::fs::read(&kept).unwrap();
        assert_eq!(late.write().unwrap()["superseded"], true);
        late.finish(&mut s);
        assert!(std::fs::read(&kept).unwrap() == before, "the kept copy is as it was");
    }

    /// A second save of the same file before its folder has been flushed decides anew whether a late job still writes
    /// the kept copy. The next launch offers the work of the second save when the older file is back.
    #[test]
    fn the_last_save_decides_whether_a_late_job_writes_the_kept_copy() {
        // The steps before the first save and before the second one, and whether the job has the work saved last.
        for (first, second, writes) in [(None, "edit.undo", false), (Some("edit.undo"), "edit.redo", true)] {
            let (recovery, files) = (TempDir::new("kept-saved-twice"), TempDir::new("kept-saved-twice-files"));
            let (mut s, path) = app_with_change(&recovery, &files, "doc.vectorcraft");
            let older = std::fs::read(&path).unwrap();
            draw(&mut s);
            let late = job(&mut s);
            let _folder = HeldFolder::new(&files).unwrap();
            if let Some(step) = first {
                run(&mut s, step, json!({}));
            }
            run(&mut s, "document.save", json!({}));
            run(&mut s, second, json!({}));
            assert!(s.doc().unwrap().has_unsaved_work(), "{second} changes the saved document");
            run(&mut s, "document.save", json!({}));
            let saved = recovery::object_count(&s.doc().unwrap().doc);
            assert_eq!(copies(&recovery), [late.file.as_str()], "{second}: the copy is kept");
            assert_eq!(late.write().unwrap().get("superseded").is_none(), writes, "{second}");
            late.finish(&mut s);
            forget_all(&mut s);
            drop(s);
            std::fs::write(&path, &older).unwrap();
            let mut next = app(&recovery);
            let restored = run(&mut next, "file.recovery.restore", json!({}));
            assert_eq!(restored["restored"].as_array().unwrap().len(), 1, "{second}: {restored}");
            assert_eq!(recovery::object_count(&next.doc().unwrap().doc), saved, "{second}");
        }
    }

    /// A second save that has been flushed ends the keeping of the copy of the first one, whether or not a late job has
    /// the work saved last. The job writes nothing more, and the next launch offers nothing. While a
    /// copy is being written, the kept one waits for the next heartbeat.
    #[test]
    fn a_flushed_save_ends_the_wait_for_a_late_job() {
        // No other test writes a copy meanwhile.
        if !crate::tests::in_own_process("cmd::recovery::kept::tests::a_flushed_save_ends_the_wait_for_a_late_job") {
            return;
        }
        // The steps before the first save and before the second one, and whether a copy is being written during that.
        for (first, second, writing) in [(Some("edit.undo"), "edit.redo", false), (None, "edit.undo", false), (None, "edit.undo", true)] {
            let case = format!("{second}, a copy is being written: {writing}");
            let (recovery, files) = (TempDir::new("kept-then-flushed"), TempDir::new("kept-then-flushed-files"));
            let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
            draw(&mut s);
            let late = job(&mut s);
            let folder = HeldFolder::new(&files).unwrap();
            if let Some(step) = first {
                run(&mut s, step, json!({}));
            }
            run(&mut s, "document.save", json!({}));
            assert_eq!(copies(&recovery), [late.file.as_str()], "{case}: the first save keeps the copy");
            run(&mut s, second, json!({}));
            folder.answer(true);
            let turn = writing.then(|| recovery::WRITES.lock().unwrap());
            run(&mut s, "document.save", json!({}));
            drop(turn);
            assert_eq!(copies(&recovery).len(), usize::from(writing), "{case}: after the second save");
            assert_eq!(late.write().unwrap()["superseded"], true, "{case}");
            heartbeat(&mut s);
            assert_eq!(copies(&recovery), Vec::<String>::new(), "{case}");
            drop(s);
            assert_eq!(listed(&mut app(&recovery)), Vec::<String>::new(), "{case}");
        }
    }

    /// Work that is newer than the save gets a copy beside the kept one. A job from before the save writes only
    /// the kept copy, and the document goes on with the newer one. That one stays when the kept copy
    /// goes, and it is offered after a crash.
    #[test]
    fn newer_work_gets_a_copy_beside_the_kept_one() {
        let (recovery, files) = (TempDir::new("kept-newer"), TempDir::new("kept-newer-files"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        draw(&mut s);
        let older = job(&mut s);
        let folder = HeldFolder::new(&files).unwrap();
        run(&mut s, "document.save", json!({}));
        draw(&mut s);
        let newer = job(&mut s);
        let file = newer.file.clone();
        assert_ne!(file, older.file);
        newer.write().unwrap();
        newer.finish(&mut s);
        let path_of = |copy: &str| recovery.join(format!("{copy}{DOC_EXT}"));
        let (kept, before) = (path_of(&older.file), std::fs::read(path_of(&file)).unwrap());
        let kept_before = std::fs::read(&kept).unwrap();
        assert_eq!(older.write().unwrap()["file"], json!(older.file));
        older.finish(&mut s);
        assert!(std::fs::read(&kept).unwrap() != kept_before, "the kept copy has the work that was saved");
        assert!(std::fs::read(path_of(&file)).unwrap() == before, "the newer copy is as it was");
        assert_eq!(s.doc().unwrap().recovery.as_ref().unwrap().file, file);
        folder.answer(true);
        heartbeat(&mut s);
        assert_eq!(copies(&recovery), [file.as_str()]);
        drop(s);
        assert_eq!(listed(&mut app(&recovery)), [file]);
    }

    /// The newer copy also stays when the recovery folder changes before the app takes the job's result, and the
    /// kept copy goes.
    #[test]
    fn newer_work_beside_a_kept_copy_stays_when_the_recovery_folder_changes() {
        let (recovery, files, next) = (TempDir::new("kept-moved"), TempDir::new("kept-moved-files"), TempDir::new("kept-moved-next"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        draw(&mut s);
        let older = job(&mut s);
        let folder = HeldFolder::new(&files).unwrap();
        run(&mut s, "document.save", json!({}));
        draw(&mut s);
        let newer = job(&mut s);
        let file = newer.file.clone();
        newer.write().unwrap();
        s.prefs.recovery_folder = next.to_str().unwrap().to_string();
        newer.finish(&mut s);
        drop(older);
        folder.answer(true);
        heartbeat(&mut s);
        assert_eq!(copies(&recovery), [file]);
    }

    /// The copy of changes made after the save goes when they are given up, also when its job is done only then.
    /// The one kept for the save stays. A later save keeps the copy of those changes in its place.
    #[test]
    fn a_kept_copy_stays_when_the_changes_after_the_save_are_given_up() {
        for (end, done_before) in [("file.revert", true), ("file.close", true), ("file.close", false), ("quit", true), ("document.save", true)] {
            let case = format!("{end}, the job is done before it: {done_before}");
            let (recovery, files) = (TempDir::new("kept-given-up"), TempDir::new("kept-given-up-files"));
            let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
            let _folder = HeldFolder::new(&files).unwrap();
            run(&mut s, "document.save", json!({}));
            let kept = copies(&recovery);
            draw(&mut s);
            let newer = job(&mut s);
            let file = newer.file.clone();
            newer.write().unwrap();
            assert_eq!(copies(&recovery).len(), 2, "{case}");
            let give_up = |s: &mut Session| {
                if end == "quit" {
                    forget_all(s);
                } else {
                    run(s, end, json!({}));
                }
            };
            if done_before {
                newer.finish(&mut s);
                give_up(&mut s);
            } else {
                give_up(&mut s);
                newer.finish(&mut s);
            }
            assert_eq!(copies(&recovery), if end == "document.save" { vec![file] } else { kept }, "{case}");
        }
    }

    /// A save that finds no copy of its document keeps the one of the changes after it, when these are given up.
    #[test]
    fn a_save_without_a_copy_keeps_the_one_of_later_changes() {
        let (recovery, files) = (TempDir::new("kept-first"), TempDir::new("kept-first-files"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        let uid = s.doc().unwrap().uid;
        recovery::forget(&mut s, uid);
        let folder = HeldFolder::new(&files).unwrap();
        run(&mut s, "document.save", json!({}));
        assert_eq!(copies(&recovery), Vec::<String>::new());
        draw(&mut s);
        run(&mut s, "file.recovery.save", json!({}));
        let copy = copies(&recovery);
        assert_eq!(copy.len(), 1);
        run(&mut s, "file.close", json!({}));
        assert_eq!(copies(&recovery), copy);
        folder.answer(true);
        heartbeat(&mut s);
        assert_eq!(copies(&recovery), Vec::<String>::new());
    }

    /// A save keeps the newest copy of its document. The older one is in an area that another app holds now, so it
    /// goes only when that app lets go of the area.
    #[test]
    fn a_save_keeps_the_newest_copy_of_its_document() {
        let (recovery, files) = (TempDir::new("kept-newest"), TempDir::new("kept-newest-files"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        let older = copies(&recovery).remove(0);
        let (area, _) = older.split_once('/').unwrap();
        std::fs::remove_file(recovery.join(area).join(".lock")).unwrap();
        let Ok(recovery::Lock::Held(other)) = FolderStore::new(&*recovery).lock(area) else { panic!("the other app locks the area") };
        heartbeat(&mut s);
        run(&mut s, "file.recovery.save", json!({}));
        let newest = s.doc().unwrap().recovery.as_ref().unwrap().file.clone();
        assert_ne!(newest, older);
        let _folder = HeldFolder::new(&files).unwrap();
        run(&mut s, "document.save", json!({}));
        drop(other);
        heartbeat(&mut s);
        assert_eq!(copies(&recovery), [newest]);
    }

    /// Newer work does not get the name of a kept copy whose files are gone, and so stays when the folder has been
    /// flushed.
    #[test]
    fn newer_work_does_not_get_the_name_of_a_kept_copy() {
        let (recovery, files) = (TempDir::new("kept-name"), TempDir::new("kept-name-files"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        let folder = HeldFolder::new(&files).unwrap();
        run(&mut s, "document.save", json!({}));
        let kept = copies(&recovery).remove(0);
        for half in [DOC_EXT, META_EXT] {
            std::fs::remove_file(recovery.join(format!("{kept}{half}"))).unwrap();
        }
        draw(&mut s);
        run(&mut s, "file.recovery.save", json!({}));
        let newer = copies(&recovery);
        assert_eq!(newer.len(), 1);
        folder.answer(true);
        heartbeat(&mut s);
        assert_eq!(copies(&recovery), newer);
    }

    /// A copy whose job is done only after the document was saved is kept as well: one that the job writes before
    /// or during the save, and the document's first copy, which the job writes after the save. The next launch does
    /// not offer it while the saved file is on disk.
    #[test]
    fn a_copy_whose_job_is_done_after_the_save_is_kept() {
        for written in ["before", "during", "after"] {
            let (recovery, files) = (TempDir::new("kept-late"), TempDir::new("kept-late-files"));
            let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
            if written == "after" {
                let uid = s.doc().unwrap().uid;
                recovery::forget(&mut s, uid);
            }
            draw(&mut s);
            let late = job(&mut s);
            if written != "after" {
                late.write().unwrap();
            }
            let folder = HeldFolder::new(&files).unwrap();
            // The job has the turn while it writes.
            let turn = (written == "during").then(|| recovery::WRITES.lock().unwrap());
            run(&mut s, "document.save", json!({}));
            drop(turn);
            if written == "after" {
                late.write().unwrap();
            }
            late.finish(&mut s);
            let copy = copies(&recovery);
            drop(s);
            let mut next = app(&recovery);
            assert_eq!((copy.len(), listed(&mut next)), (1, vec![]), "written {written} the save");
            folder.answer(true);
            heartbeat(&mut next);
            assert_eq!(copies(&recovery), Vec::<String>::new(), "written {written} the save");
        }
    }

    /// A copy that its job still writes while a save removes it goes once the job is done.
    #[test]
    fn a_copy_written_during_a_save_that_needs_none_goes() {
        let (recovery, files) = (TempDir::new("kept-none"), TempDir::new("kept-none-files"));
        let (mut s, _) = app_with_change(&recovery, &files, "doc.vectorcraft");
        draw(&mut s);
        let late = job(&mut s);
        late.write().unwrap();
        let bytes = std::fs::read(recovery.join(format!("{}{DOC_EXT}", late.file))).unwrap();
        run(&mut s, "document.save", json!({}));
        assert_eq!(copies(&recovery), Vec::<String>::new(), "the folder has been flushed");
        let (area, _) = late.file.split_once('/').unwrap();
        late.store_copy(late.store.as_ref(), area, late.meta.clone(), &BTreeMap::new(), &bytes).unwrap();
        assert_eq!(copies(&recovery), [late.file.as_str()]);
        late.finish(&mut s);
        assert_eq!(copies(&recovery), Vec::<String>::new());
    }

    /// An app with a graphic of the one library in the folder `libraries` open to edit, which was placed linked
    /// and has a change that only its recovery copy holds.
    fn app_with_changed_graphic(recovery: &Path, libraries: &Path) -> Session {
        let mut s = app(recovery);
        s.libraries.set_dir(Some(libraries.to_str().unwrap().to_string()));
        run(&mut s, "library.create", json!({"name": "Brand"}));
        run(&mut s, "file.new", json!({"width": 50, "height": 50}));
        let shape = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
        let graphic = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [shape]}))["id"].clone();
        run(&mut s, "library.use", json!({"kind": "graphic", "item": graphic, "place": "linked"}));
        run(&mut s, "file.close", json!({}));
        run(&mut s, "library.editGraphic", json!({"item": graphic}));
        draw(&mut s);
        run(&mut s, "file.recovery.save", json!({}));
        s
    }

    /// The file of the one library in the folder `libraries`.
    fn library_file(libraries: &Path) -> PathBuf {
        let mut entries = std::fs::read_dir(libraries).unwrap().map(|entry| entry.unwrap().path());
        entries.find(|path| path.extension().is_some_and(|ext| ext == crate::cmd::library::LIBRARY_EXT)).unwrap()
    }

    /// The copy kept for a document saved into a library is not offered by the next launch while the library's
    /// file is as it was saved.
    #[test]
    fn a_copy_kept_for_a_library_is_offered_when_the_older_file_is_back() {
        for older_is_back in [false, true] {
            let (recovery, libraries) = (TempDir::new("kept-graphic"), TempDir::new("kept-graphic-files"));
            let mut s = app_with_changed_graphic(&recovery, &libraries);
            let copy = copies(&recovery);
            let library = library_file(&libraries);
            let older = std::fs::read(&library).unwrap();
            let _folder = HeldFolder::new(&libraries).unwrap();
            run(&mut s, "document.save", json!({}));
            drop(s);
            if older_is_back {
                std::fs::write(&library, older).unwrap();
            }
            assert_eq!(listed(&mut app(&recovery)), if older_is_back { copy } else { vec![] }, "the older file is back: {older_is_back}");
        }
    }

    /// A library that is written again after the save, by the app that saved or by the next one that keeps the copy, has
    /// the saved graphic in the new version of its file. The copy is not offered while that one is there.
    #[test]
    fn a_copy_kept_for_a_library_is_not_offered_after_another_change_of_the_library() {
        for older_is_back in [false, true] {
            let (recovery, libraries) = (TempDir::new("kept-renamed"), TempDir::new("kept-renamed-files"));
            let mut s = app_with_changed_graphic(&recovery, &libraries);
            let copy = copies(&recovery);
            let library = library_file(&libraries);
            let older = std::fs::read(&library).unwrap();
            let _folder = HeldFolder::new(&libraries).unwrap();
            run(&mut s, "document.save", json!({}));
            let saved = std::fs::read(&library).unwrap();
            run(&mut s, "library.rename", json!({"name": "Studio"}));
            assert!(std::fs::read(&library).unwrap() != saved, "the library was written again");
            let named = recovery::read_meta(&FolderStore::new(&*recovery), &copy[0]).saved_files;
            assert!(named.len() == 1 && named[0].is_there(), "the details name the new version right after the command");
            forget_all(&mut s);
            drop(s);
            let mut next = app(&recovery);
            next.libraries.set_dir(Some(libraries.to_str().unwrap().to_string()));
            assert_eq!((listed(&mut next), copies(&recovery)), (vec![], copy.clone()), "after the first app");
            run(&mut next, "library.rename", json!({"name": "Agency"}));
            forget_all(&mut next);
            drop(next);
            if older_is_back {
                std::fs::write(&library, &older).unwrap();
            }
            assert_eq!(listed(&mut app(&recovery)), if older_is_back { copy } else { vec![] }, "the older file is back: {older_is_back}");
        }
    }

    /// Another program puts the older file of a library back, and the library is renamed here after that: its file
    /// lacks the saved graphic, so the next launch offers the copy.
    #[test]
    fn a_copy_kept_for_a_library_is_offered_when_the_library_is_changed_from_an_older_file() {
        let (recovery, libraries) = (TempDir::new("kept-older"), TempDir::new("kept-older-files"));
        let mut s = app_with_changed_graphic(&recovery, &libraries);
        let copy = copies(&recovery);
        let library = library_file(&libraries);
        let older = std::fs::read(&library).unwrap();
        let _folder = HeldFolder::new(&libraries).unwrap();
        run(&mut s, "document.save", json!({}));
        run(&mut s, "file.close", json!({}));
        std::fs::write(&library, &older).unwrap();
        run(&mut s, "library.rename", json!({"name": "Studio"}));
        assert!(std::fs::read(&library).unwrap() != older, "the library was written again");
        forget_all(&mut s);
        drop(s);
        assert_eq!(listed(&mut app(&recovery)), copy);
    }

    /// A second save of a library graphic decides by the work that it saved itself whether a late job still writes the
    /// kept copy.
    #[test]
    fn the_last_save_of_a_graphic_decides_whether_a_late_job_writes_the_kept_copy() {
        // The steps before the first save and before the second one, and whether the job has the work saved last.
        for (first, second, writes) in [(None, "edit.undo", false), (Some("edit.undo"), "edit.redo", true)] {
            let (recovery, libraries) = (TempDir::new("kept-graphic-twice"), TempDir::new("kept-graphic-twice-files"));
            let mut s = app_with_changed_graphic(&recovery, &libraries);
            draw(&mut s);
            let late = job(&mut s);
            let _folder = HeldFolder::new(&libraries).unwrap();
            if let Some(step) = first {
                run(&mut s, step, json!({}));
            }
            run(&mut s, "document.save", json!({}));
            run(&mut s, second, json!({}));
            assert!(s.doc().unwrap().has_unsaved_work(), "{second} changes the saved graphic");
            run(&mut s, "document.save", json!({}));
            assert_eq!(copies(&recovery), [late.file.as_str()], "{second}: the copy is kept");
            assert_eq!(late.write().unwrap().get("superseded").is_none(), writes, "{second}");
        }
    }

    /// A flushed save of another graphic writes the library's file with the graphic saved before it. The copy kept for
    /// that one goes, and its late job writes nothing more.
    #[test]
    fn a_flushed_save_of_another_graphic_ends_the_wait_for_a_late_job() {
        // No other test writes a copy meanwhile.
        if !crate::tests::in_own_process("cmd::recovery::kept::tests::a_flushed_save_of_another_graphic_ends_the_wait_for_a_late_job") {
            return;
        }
        let (recovery, libraries) = (TempDir::new("kept-other-graphic"), TempDir::new("kept-other-graphic-files"));
        let mut s = app_with_changed_graphic(&recovery, &libraries);
        draw(&mut s);
        let late = job(&mut s);
        let folder = HeldFolder::new(&libraries).unwrap();
        run(&mut s, "document.save", json!({}));
        folder.answer(true);
        run(&mut s, "file.new", json!({"width": 50, "height": 50}));
        let shape = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 9, "height": 9}))["id"].clone();
        let other = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [shape]}))["id"].clone();
        run(&mut s, "library.editGraphic", json!({"item": other}));
        draw(&mut s);
        assert_eq!(copies(&recovery), [late.file.as_str()], "the copy waits for the job");
        run(&mut s, "document.save", json!({}));
        assert_eq!(copies(&recovery), Vec::<String>::new());
        assert_eq!(late.write().unwrap()["superseded"], true);
    }

    /// A document saved into a library keeps its copy until the folder of the library has been flushed. A
    /// flush that fails does not fail that save, and the copy goes once a later flush of the folder has worked.
    #[test]
    fn a_copy_stays_until_the_folder_of_the_library_has_been_flushed() {
        for fails in [false, true] {
            let (recovery, libraries) = (TempDir::new("kept-library"), TempDir::new("kept-library-files"));
            let mut s = app_with_changed_graphic(&recovery, &libraries);
            let copy = copies(&recovery);
            let folder = HeldFolder::new(&libraries).unwrap();
            if fails {
                folder.answer(true);
                vectorcraft_format::fail_next_folder_flush();
            }
            run(&mut s, "document.save", json!({}));
            assert!(!s.doc().unwrap().has_unsaved_work(), "the library was saved");
            assert_eq!((copies(&recovery), copy.len()), (copy.clone(), 1), "fails: {fails}");
            folder.answer(true);
            heartbeat(&mut s);
            assert_eq!(copies(&recovery), if fails { copy.clone() } else { vec![] }, "fails: {fails}");
            if fails {
                vectorcraft_format::write_atomic(&libraries.join("later.txt"), b"later").unwrap();
                heartbeat(&mut s);
                assert_eq!(copies(&recovery), Vec::<String>::new(), "a later flush of the folder worked");
            }
        }
    }

    /// The file of a graphic that is placed linked repeats the art that the library's file has, and the next save
    /// writes it again when it has other art. No copy waits for the folder of such files.
    #[test]
    fn no_copy_waits_for_the_folder_of_a_linked_graphic() {
        let (recovery, libraries) = (TempDir::new("kept-linked"), TempDir::new("kept-linked-files"));
        let mut s = app_with_changed_graphic(&recovery, &libraries);
        let links = libraries.join("Linked Graphics");
        let linked = std::fs::read_dir(&links).unwrap().next().unwrap().unwrap().path();
        let before = std::fs::read(&linked).unwrap();
        let _folder = HeldFolder::new(&links).unwrap();
        run(&mut s, "document.save", json!({}));
        assert_ne!(std::fs::read(&linked).unwrap(), before, "the save writes the linked file");
        assert_eq!(copies(&recovery), Vec::<String>::new());
    }
}
