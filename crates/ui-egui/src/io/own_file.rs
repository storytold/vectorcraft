//! Writes over the document's own file that compare it just before they replace it ([`OwnFile::check`]): a save
//! or an export that automation wants leaves a version that another program wrote as it is, and a save that
//! compared the file before it was to write compares a later version again ([`OwnTarget::for_compared`]).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::Arc;

use vectorcraft_engine::file_access::ScopeHandle;

use super::fileio::{FileMoment, OwnFile, OwnFileCell, SaveMode, one_file};
use super::{VectorcraftApp, fileio};

/// A document's own file, for a write that may replace it.
#[derive(Clone, Default)]
pub(super) struct OwnTarget {
    /// The version that the app last read or wrote, shared with the document and its other writes.
    file: OwnFileCell,
    /// A moment right before the write of the file that is written now or was written last ([`Self::starts`]), at
    /// first the one when the write was asked for.
    began: Cell<FileMoment>,
    /// [`Self::replacing`] runs a write now.
    replaces: Cell<bool>,
    /// The version that this write noted of the file at its path ([`Self::written_after`]). Another program can have
    /// written that file again by then, so the version that the writer gives counts before this one.
    noted: RefCell<Option<OwnFile>>,
    /// Automation asked for the write and nobody answered a question about the file, so a changed one is
    /// not replaced.
    unasked: bool,
    /// The save that writes compared the file before ([`Self::for_compared`]), so a later version is not replaced.
    compared: bool,
    /// The paths that led to the file, each with the version it had there ([`Self::reaching`]).
    reached: Vec<Reached>,
    /// The version there at the OK of the question about replacing the file ([`note_approved`]), or the one
    /// that the save compared. That one may be replaced, a later one not.
    approved: Option<OwnFile>,
    /// What the answers of a save panel and of questions allow the write to replace.
    picked: PickedOwn,
}

/// A path that led to a document's own file, and the version the document knows of that file.
pub(super) type Reached = (String, OwnFile);

/// The paths that a person agreed to replace in a save panel ([`Self::at`]) or in a question ([`AskedFiles::now`]), each
/// with the version that was there at the answer: of the own file of an open document when the path led to it. The write
/// that goes on with the answer may replace that version at that path, a later one not. It keeps this while it asks
/// something else. A path without a version is one where no file was: no file that comes there later may be replaced.
#[derive(Clone, Default)]
pub(crate) struct PickedOwn(Arc<Vec<(String, Option<OwnFile>)>>);

impl PickedOwn {
    /// The versions that may be replaced, each with its path.
    fn allowed(&self) -> impl Iterator<Item = (&String, &OwnFile)> {
        self.0.iter().filter_map(|(path, version)| Some((path, version.as_ref()?)))
    }

    /// What the write that starts now may replace so.
    pub(crate) fn of(app: &VectorcraftApp) -> Self {
        app.saves.allowed_own.clone()
    }

    /// What a save panel allows that just answered `path`: the version there now of the own file of each open document
    /// to which `path` leads. `automated`: automation opened the panel.
    pub(crate) fn at(app: &VectorcraftApp, path: &str, automated: bool) -> Self {
        let own = app.session.documents().iter().filter_map(|st| st.own_file_at(path));
        Self(Arc::new(own.map(|own| (path.to_string(), version_now(own.path(), automated))).collect()))
    }

    /// This and what the answer of a `later` question allows, which counts for a path in both.
    pub(crate) fn and(&self, later: &Self) -> Self {
        let asked: HashSet<&str> = later.0.iter().map(|(path, _)| path.as_str()).collect();
        let earlier = self.0.iter().filter(|(path, _)| !asked.contains(path.as_str()));
        Self(Arc::new(earlier.chain(later.0.iter()).cloned().collect()))
    }

    /// Runs `write`, which goes on with the answer.
    pub(crate) fn run<R>(self, app: &mut VectorcraftApp, write: impl FnOnce(&mut VectorcraftApp) -> R) -> R {
        let before = std::mem::replace(&mut app.saves.allowed_own, self);
        // A panic caught further up still takes the permission back.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write(app)));
        app.saves.allowed_own = before;
        r.unwrap_or_else(|e| std::panic::resume_unwind(e))
    }
}

/// The version at `path` now. Its contents are read only for a write that automation asked for (`automated`): a person's
/// is compared only once a control request answers one of its questions. Without the contents, as of a large file, the
/// change time tells an edit that keeps the size and the time of the file.
fn version_now(path: &str, automated: bool) -> Option<OwnFile> {
    let version = if automated { OwnFile::now_with_contents(path) } else { OwnFile::now(path) };
    version.map(OwnFile::by_change_time)
}

/// The files that a question asks whether to replace. What goes on with its answer can start later, when another program
/// has written them again, so the question takes their versions as it is answered ([`Self::now`]).
pub(crate) struct AskedFiles {
    files: Vec<String>,
    /// The own files of the documents that were open when the question was asked.
    own: Vec<OwnFile>,
    /// The automation roots in force when asked: the files are read under them.
    scope: ScopeHandle,
    /// Automation asked ([`VectorcraftApp::automation_asked`]).
    automated: bool,
}

impl AskedFiles {
    /// `files`, for a question that is asked now.
    pub(crate) fn of(app: &VectorcraftApp, files: &[String]) -> Self {
        let own = app.session.documents().iter().filter_map(|st| st.own_file()).collect();
        Self { files: files.to_vec(), own, scope: ScopeHandle::capture(), automated: app.automation_asked() }
    }

    /// What the answer allows that agrees now: the version there of the own file to which a path leads, and of the file
    /// itself when it leads to none. `by_request`: a control request gives the answer, so the write is automation's.
    pub(crate) fn now(&self, by_request: bool) -> PickedOwn {
        self.scope.clone().within_current().run(|| {
            let mut reached: Vec<(String, Option<OwnFile>)> = Vec::new();
            for own in &self.own {
                let led: Vec<&String> = self.files.iter().filter(|file| own.is_at(file)).collect();
                if !led.is_empty()
                    && let Some(version) = version_now(own.path(), self.automated || by_request)
                {
                    reached.extend(led.into_iter().map(|file| (file.clone(), Some(version.clone()))));
                }
            }
            let led: HashSet<&String> = reached.iter().map(|(file, _)| file).collect();
            let others = self.files.iter().filter(|file| !led.contains(file)).map(|file| (file.clone(), version_now(file, false)));
            PickedOwn(Arc::new(reached.iter().cloned().chain(others).collect()))
        })
    }
}

impl OwnTarget {
    /// A target that compares `file`, as for a write that automation asked for.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn unasked_for_test(file: OwnFile) -> Self {
        let known = OwnFileCell::default();
        known.set(file, FileMoment::now());
        Self { file: known, unasked: true, ..Self::default() }
    }

    /// The file of document `uid`, for a write that starts now.
    pub(super) fn capture(app: &VectorcraftApp, uid: u64) -> Self {
        let file = own_file_cell(app, uid);
        let replaces = |file: &OwnFile| app.saves.replace_files_ok.iter().any(|path| file.is_at(path));
        let version = |file: OwnFile| app.saves.approved_own.iter().find(|approved| approved.path() == file.path()).cloned();
        let own = file.get();
        let approved = own.clone().filter(replaces).and_then(version);
        let (unasked, picked) = (app.automation_asked(), PickedOwn::of(app));
        // Another program can have put another file at the path that the save panel's answer named.
        let led_there = |(_, version): &(&String, &OwnFile)| own.as_ref().is_some_and(|own| own.path() == version.path());
        let reached = picked.allowed().filter(|_| unasked).filter(led_there).map(|(path, version)| (path.clone(), version.clone())).collect();
        Self { file, began: Cell::new(FileMoment::now()), unasked, reached, approved, picked, ..Self::default() }
    }

    /// Notes that the write of one file starts now, after the writes before it. The write can have waited for them,
    /// or for an answer, since it was asked for.
    pub(super) fn starts(&self) {
        self.began.set(FileMoment::now());
    }

    /// When the write of the last file started ([`Self::starts`]), for what records the version it left
    /// ([`OwnFileCell::set`]).
    pub(super) fn began(&self) -> FileMoment {
        self.began.get()
    }

    /// [`Self::capture`] for a write to `path`. An error when `path` is that file and must not be
    /// replaced.
    pub(super) fn of(app: &VectorcraftApp, uid: u64, path: &str) -> Result<Self, String> {
        let target = Self::unchecked(app, uid, path);
        target.check(path).map_err(|e| e.to_string())?;
        Ok(target)
    }

    /// [`Self::of`] without the comparison.
    fn unchecked(app: &VectorcraftApp, uid: u64, path: &str) -> Self {
        let target = Self::capture(app, uid);
        // A write of the document still in progress may put the app's own file at `path` first.
        if app.background.writes_for(uid) { target } else { target.reaching(path) }
    }

    /// The file of document `uid` at `path`, for a save that compared it or asked about it: the writer replaces
    /// the version that the app read or wrote last, and `version`, the one that the save compared or that the
    /// answer allowed. `None`: no file was there.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn for_compared(app: &VectorcraftApp, uid: u64, path: &str, version: Option<OwnFile>) -> Self {
        let file = own_file_cell(app, uid);
        // Without a version that the app knows, the file is compared with this one alone.
        let alone = version.clone().filter(|_| file.get().is_none_or(|known| !known.is_at(path)));
        let reached = alone.map(|version| (path.to_string(), version)).into_iter().collect();
        Self { file, began: Cell::new(FileMoment::now()), compared: true, reached, approved: version, ..Self::default() }
    }

    /// Whether the save that writes compared the file before ([`Self::for_compared`]).
    pub(super) fn is_compared(&self) -> bool {
        self.compared
    }

    /// Whether a version that came unseen is left as it is.
    fn compares(&self) -> bool {
        self.unasked || self.compared
    }

    /// The target for a write to `path` that is encoded next: when `path` leads to the document's file now,
    /// [`Self::check`] compares the file there with that version also when `path` leads to another file by
    /// then.
    pub(super) fn reaching(&self, path: &str) -> Self {
        let mut target = self.clone();
        if self.compares()
            && let Some(file) = self.known_at(path)
        {
            target.reached.retain(|(reached, _)| reached != path);
            target.reached.push((path.to_string(), file));
        }
        target
    }

    /// [`Self::reaching`] for each link to the document's file in the folders of `paths`: for an export whose
    /// files there get their names only once they are encoded. A person is asked about such files, so only a
    /// write that automation wants looks for them.
    pub(super) fn reaching_beside<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut target = self.clone();
        if let Some(file) = self.file.get().filter(|_| self.unasked) {
            let links = file.links_beside(paths);
            target.reached.retain(|(reached, _)| !links.contains(reached));
            target.reached.extend(links.into_iter().map(|link| {
                let known = self.known(file.clone(), &link);
                (link, known)
            }));
        }
        target
    }

    /// [`Self::reaching`] for the file at `path` alone, one of several that are written: without the other paths
    /// that led to the file.
    pub(super) fn for_file(&self, path: &str) -> Self {
        let reached = self.compared_at(path).map(|file| (path.to_string(), file)).into_iter().collect();
        Self { reached, ..self.clone() }
    }

    fn file_at(&self, path: &str) -> Option<OwnFile> {
        self.file.get().filter(|file| file.is_at(path))
    }

    /// The version that the document's file is compared with when `path` leads to it ([`Self::known`]).
    fn known_at(&self, path: &str) -> Option<OwnFile> {
        self.file_at(path).map(|file| self.known(file, path))
    }

    /// The version that the document's file `file`, to which `path` leads, is compared with: the approved one while that
    /// is there, or once the file is another than the app knows.
    fn known(&self, file: OwnFile, path: &str) -> OwnFile {
        let picked = self.picked.allowed().filter(|(picked, _)| *picked == path).map(|(_, version)| version);
        // The OK of a question is later than the answer of the save panel. What a save compared is the document's file,
        // however its path is spelled.
        let approved = self.approved.iter().chain(picked).find(|approved| self.compared || approved.path() == file.path());
        // A file that may hold other contents is left for the next comparison, which reads it.
        let file = if self.compared { file.by_change_time() } else { file };
        // The approved one first: it can often be told without reading the file.
        approved.filter(|approved| !approved.changed() || file.changed()).cloned().unwrap_or(file)
    }

    /// The place in `reached` of the path that names the entry at `path`, also with another spelling: the folder
    /// can spell the name another way than the export does.
    fn reached_at(&self, path: &str) -> Option<usize> {
        let named = self.reached.iter().position(|(reached, _)| reached == path);
        named.or_else(|| self.reached.iter().position(|(reached, _)| one_file(reached, path)))
    }

    /// Whether `path` names the document's own file.
    pub(super) fn is_at(&self, path: &str) -> bool {
        self.file_at(path).is_some()
    }

    /// Whether the file at `path` may be written now.
    pub(super) fn check(&self, path: &str) -> vectorcraft_engine::Result<()> {
        self.compared_at(path).map_or(Ok(()), |file| file.check_at(path))
    }

    /// The version that a write to `path` is compared with: `path` leads to the document's file, or did
    /// earlier ([`Self::reaching`]), and the write compares it.
    fn compared_at(&self, path: &str) -> Option<OwnFile> {
        let reached = || self.reached_at(path).map(|at| self.reached[at].1.clone());
        if self.compares() { self.known_at(path).or_else(reached) } else { None }
    }

    /// `fill`, which encodes into the file at `path`. What automation asked for gets [`Self::check`] once it is
    /// encoded: that takes a while, and another program may have written the file meanwhile, or put another one at
    /// `path`. The file of a save that compared it is checked by [`Self::replacing`], just before the writer
    /// replaces it.
    pub(super) fn checking_fill<'a>(
        &self,
        path: &'a str,
        fill: &'a mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>,
    ) -> impl FnMut(&mut dyn std::io::Write) -> std::io::Result<()> + 'a {
        let target = self.unasked.then(|| self.reaching(path));
        move |w| {
            fill(w)?;
            if let Some(target) = &target {
                target.check(path).map_err(std::io::Error::other)?;
            }
            Ok(())
        }
    }

    /// Runs `write`, which writes the file at `path`, with [`Self::check`] once more just before the
    /// writer replaces the file: the bytes are flushed to the disk before that, which takes a while too.
    /// Notes the version that the writer put in place, also when it failed after that, unless that file is another one
    /// than the document's. Without one from the writer, the version counts that `write` itself noted
    /// ([`Self::written_after`]).
    pub(super) fn replacing<T>(&self, path: &str, write: impl FnOnce() -> T) -> T {
        self.starts();
        *self.noted.borrow_mut() = None;
        let (out, placed) = {
            let _running = Running::start(&self.replaces);
            fileio::comparing_own_file(self.compared_at(path), path, write)
        };
        // The file that an answer allowed to replace can stand in the place of a link to the document's file.
        let placed = placed.filter(|placed| self.file.get().is_none_or(|own| own.is_at(placed.path())));
        if let Some(version) = placed.or_else(|| self.noted.take()) {
            self.file.set(version, self.began());
        }
        out
    }

    /// Notes that a person agreed to replace the file at `path`: the version in `agreed`, which was there at the answer,
    /// may be replaced, a later one not. When `path` leads to the document's file, only a version of that file counts:
    /// another file put at `path` meanwhile is not agreed to. An answer before this one no longer counts for `path`.
    pub(super) fn approve(&mut self, path: &str, agreed: &PickedOwn) {
        self.picked = self.picked.and(agreed);
        let own = self.file_at(path);
        let reached = self.reached_at(path);
        if own.is_none() && reached.is_none() {
            return;
        }
        let mut versions = agreed.allowed().filter(|(asked, _)| *asked == path).map(|(_, version)| version);
        let version = versions.find(|version| own.as_ref().is_none_or(|own| own.path() == version.path())).cloned();
        // When no file was there at the answer, one that comes later is compared with the version that the app knows.
        if let Some(at) = reached
            && let Some(version) = version.clone().or_else(|| self.file.get())
        {
            self.reached[at] = (path.to_string(), version);
        }
        if own.is_some() {
            self.approved = version;
        }
    }

    /// Notes that bytes with the SHA-256 `digest` were written to the file at `path`. When the file is gone by
    /// now, the version known before stays: a file that another program puts there later is compared with it.
    fn written(&self, path: &str, digest: impl FnOnce() -> Option<[u8; 32]>) {
        if let Some(file) = self.file_at(path)
            && let Some(digest) = digest()
            && let Some(written) = OwnFile::just_written(file.path(), digest)
        {
            if self.replaces.get() {
                *self.noted.borrow_mut() = Some(written);
            } else {
                self.file.set(written, self.began());
            }
        }
    }

    /// Records a successful write or verifies the file after a writer reports an error. A write that nobody
    /// was asked about can have been refused over the same contents: [`Self::replacing`] tells whether it
    /// put the file in place.
    pub(super) fn written_after(&self, path: &str, success: bool, digest: impl FnOnce() -> Option<[u8; 32]>) {
        self.written(path, || digest().filter(|digest| success || !self.unasked && holds(path, *digest)));
    }
}

/// Notes that a write of [`OwnTarget::replacing`] runs, until it ends, also by a panic.
struct Running<'a>(&'a Cell<bool>);

impl<'a> Running<'a> {
    fn start(runs: &'a Cell<bool>) -> Self {
        runs.set(true);
        Self(runs)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// The versions of document `uid`'s file, shared with the document.
fn own_file_cell(app: &VectorcraftApp, uid: u64) -> OwnFileCell {
    app.session.documents().iter().find(|st| st.uid == uid).map(|st| st.own_file_cell()).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
fn holds(path: &str, digest: [u8; 32]) -> bool {
    super::save::holds(std::path::Path::new(path), digest)
}

#[cfg(target_arch = "wasm32")]
fn holds(_: &str, _: [u8; 32]) -> bool {
    false
}

/// What [`for_export`] needs to know before the export of document `uid` to a given `path` is encoded. When
/// `path` leads to the document's file, waits for the document's writes in the background, one of which
/// may write there.
pub(super) fn before_export(app: &mut VectorcraftApp, uid: Option<u64>, path: Option<&str>) -> Option<Reached> {
    let (uid, path) = uid.zip(path)?;
    wait_for_save_to(app, uid, path, false);
    #[cfg(not(target_arch = "wasm32"))]
    if app.automation_asked()
        && app.background.writes_for(uid)
        && app.session.documents().iter().any(|st| st.uid == uid && st.own_file_at(path).is_some())
    {
        keeping_front(app, |app| super::background::wait_for_files_of(app, uid));
    }
    OwnTarget::unchecked(app, uid, path).reached.into_iter().find(|(reached, _)| reached == path)
}

/// The active document's own file, before an export is encoded that writes at once into the folders of `paths`
/// ([`OwnTarget::reaching_beside`]) and to those paths themselves. For automation it waits for the document's
/// writes in the background.
#[cfg_attr(target_arch = "wasm32", expect(clippy::needless_pass_by_ref_mut, reason = "the web writes no files in the background"))]
pub(super) fn before_files(app: &mut VectorcraftApp, paths: &[String]) -> OwnTarget {
    let Some(uid) = app.session.active().map(|st| st.uid) else { return OwnTarget::default() };
    #[cfg(not(target_arch = "wasm32"))]
    if app.automation_asked() && app.background.writes_for(uid) {
        keeping_front(app, |app| super::background::wait_for_files_of(app, uid));
    }
    let target = OwnTarget::capture(app, uid).reaching_beside(paths.iter().map(String::as_str));
    paths.iter().fold(target, |target, path| target.reaching(path))
}

/// [`OwnTarget::of`] for an export of document `uid` to `path` that is written at once. `reached` comes
/// from [`before_export`]: a file that another program put at `path` during the encoding is not replaced.
pub(super) fn for_export(app: &mut VectorcraftApp, uid: Option<u64>, path: &str, reached: Option<&Reached>) -> Result<OwnTarget, String> {
    let Some(uid) = uid else { return Ok(OwnTarget::default()) };
    before_write_at_once(app, uid, path, false);
    let mut target = OwnTarget::unchecked(app, uid, path);
    if target.reached_at(path).is_none() {
        target.reached.extend(reached.cloned());
    }
    target.check(path).map_err(|e| e.to_string())?;
    Ok(target)
}

/// Notes the versions in `agreed`, which a person agreed to replace in the question about `files`, of those that are the
/// own file of an open document. A file agreed to before keeps the version it had then.
pub(crate) fn note_approved(app: &mut VectorcraftApp, files: &[String], agreed: &PickedOwn) {
    let own: HashSet<String> = app.session.documents().iter().filter_map(|st| st.own_file()).map(|own| own.path().to_string()).collect();
    let versions: Vec<&OwnFile> = agreed.allowed().map(|(_, version)| version).filter(|version| own.contains(version.path())).collect();
    // Nothing may be replaced any more where no file was at the answer.
    let asked: HashSet<&str> = files.iter().map(String::as_str).chain(versions.iter().map(|version| version.path())).collect();
    app.saves.approved_own.retain(|approved| !asked.contains(approved.path()));
    app.saves.approved_own.extend(versions.into_iter().cloned());
}

/// Whether an export to `path` can write `file`: the one at `path` or, when it writes `several` files, one beside
/// it whose name starts as `path` does.
fn export_writes(path: &str, several: bool, file: &str) -> bool {
    let stem = std::path::Path::new(path).with_extension("");
    file == path || fileio::same_file(file, path) || several && file.starts_with(&*stem.to_string_lossy())
}

/// Whether an export of document `uid` to `path`, or to `several` files named after it, can write the document's own
/// file.
pub(super) fn export_may_replace(app: &VectorcraftApp, uid: u64, path: &str, several: bool) -> bool {
    app.session.documents().iter().filter(|st| st.uid == uid).filter_map(|st| st.own_file()).any(|own| export_writes(path, several, own.path()))
}

/// Before an automated export of document `uid` to `path`, or to `several` files named after it, takes the version of
/// the document's own file: waits for a running save that makes a file the export can write the document's own. Until
/// that save has ended, the document names the file it had before, and nothing compares the one the save wrote.
pub(super) fn wait_for_save_to(app: &mut VectorcraftApp, uid: u64, path: &str, several: bool) {
    let saves = |app: &VectorcraftApp| app.background.own_files().any(|(saved, file)| saved == uid && export_writes(path, several, file));
    if app.automation_asked() && saves(app) {
        keeping_front(app, |app| super::background::wait_until(app, |app| !saves(app)));
    }
}

/// Before an export of document `uid` to `path`, or to `several` files named after it, that does not go
/// behind the writes in the background: waits for them as [`before_engine_command`] does when it can
/// write the document's own file.
pub(super) fn before_write_at_once(app: &mut VectorcraftApp, uid: u64, path: &str, several: bool) {
    wait_for_save_to(app, uid, path, several);
    if export_may_replace(app, uid, path, several) {
        finish_own_write(app, uid);
    }
    wait_for_own_write(app, uid);
}

/// Whether the engine command `id` can write the document's own file.
fn may_write_own_file(id: &str) -> bool {
    SaveMode::of(id).is_some() || id.starts_with("document.export") || matches!(id, "file.print" | "command.batch" | "action.batch" | "script.run")
}

/// Waits for the writes of the active document's own file in the background, before the engine command
/// `id` compares that file ([`finish_own_write`], [`wait_for_own_write`]).
pub(crate) fn before_engine_command(app: &mut VectorcraftApp, id: &str) {
    if may_write_own_file(id)
        && let Some(uid) = app.session.active().map(|st| st.uid)
    {
        finish_own_write(app, uid);
        wait_for_own_write(app, uid);
    }
}

/// Waits for the running jobs that write the own file of document `uid`: one that replaces the file while
/// a command writes it would count as another program. The document in front stays there.
fn finish_own_write(app: &mut VectorcraftApp, uid: u64) {
    keeping_front(app, |app| super::background::wait_until(app, |app| !app.background.writes_own_file(uid)));
}

/// When the file of document `uid` is another version than the document knows, waits for the saves
/// and exports of the document in the background, one of which may have written it. The document in front
/// is in front again afterwards, also when the queued work of another document asks something.
pub(crate) fn wait_for_own_write(app: &mut VectorcraftApp, uid: u64) {
    // The comparison can read the whole file.
    if app.background.writes_for(uid) && app.session.documents().iter().any(|st| st.uid == uid && st.own_file().is_some_and(|file| file.changed())) {
        #[cfg(not(target_arch = "wasm32"))]
        keeping_front(app, |app| super::background::wait_for_files_of(app, uid));
        #[cfg(target_arch = "wasm32")]
        finish_own_write(app, uid);
    }
}

/// Runs `wait` and brings the document in front back there: queued work of another document that asks
/// something leaves that one in front.
fn keeping_front(app: &mut VectorcraftApp, wait: impl FnOnce(&mut VectorcraftApp)) {
    let front = app.session.active().map(|st| st.uid);
    wait(app);
    if let Some(front) = front {
        super::background::bring_to_front(app, front);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use serde_json::{Value, json};
    use vectorcraft_engine::Session;

    use super::*;

    /// Another program puts its file in the place of a hard link to the document's file while an export
    /// through that link is encoded, or after a person agreed to replace the link and before an export that starts while
    /// another write of the document waits: automation's export is refused, and a person's goes on.
    #[test]
    fn an_export_compares_the_file_in_the_place_of_a_hard_link() {
        use crate::background::{Kind, Waits, queue_for};

        let folder = vectorcraft_testkit::TempDir::new("own-target-hard-link");
        let (own, link) = (folder.join("own.svg"), folder.join("link.svg"));
        let path = link.to_string_lossy().into_owned();
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": own.to_string_lossy()})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let replace = || {
            std::fs::remove_file(&link).unwrap();
            std::fs::write(&link, "another program's version").unwrap();
        };
        for (automated, agreed) in [(true, false), (false, false), (true, true), (false, true)] {
            let _ = std::fs::remove_file(&link);
            std::fs::hard_link(&own, &link).unwrap();
            let target = crate::file_asks::as_automated(&mut app, automated, |app| {
                if agreed {
                    queue_for(app, uid, Waits::Document, Kind::Export, String::new(), |_| Ok(json!({})));
                    let target = PickedOwn::at(app, &path, app.automation_asked()).run(app, |app| {
                        replace();
                        let reached = before_export(app, Some(uid), Some(&path));
                        for_export(app, Some(uid), &path, reached.as_ref()).map(drop)
                    });
                    assert!(app.background.writes_for(uid), "the other write still waits, automated: {automated}");
                    return target;
                }
                let reached = before_export(app, Some(uid), Some(&path));
                replace();
                for_export(app, Some(uid), &path, reached.as_ref()).map(drop)
            });
            match target {
                Ok(()) => assert!(!automated, "automation's export replaces the file, agreed: {agreed}"),
                Err(e) => assert!(automated && e.contains(vectorcraft_engine::CHANGED_ON_DISK), "automated: {automated}, agreed: {agreed}, {e}"),
            }
        }
    }

    /// An export gives its files their names once they are encoded. Another program's file that by then has the place
    /// of a hard link beside the export's path stays for automation, and a person's export goes on. Another file in
    /// the folder is not compared.
    #[test]
    fn a_link_found_before_the_encoding_is_compared_once_the_files_have_names() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-beside");
        let at = |name: &str| folder.join(name).to_string_lossy().into_owned();
        let (own, link, other) = (at("own.svg"), at("sheet-2.png"), at("sheet-1.png"));
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), crate::Services::default()));
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": own})).unwrap();
        for automated in [true, false] {
            let _ = std::fs::remove_file(&link);
            std::fs::hard_link(&own, &link).unwrap();
            let target = crate::file_asks::as_automated(&mut app, automated, |app| before_files(app, &[at("sheet.png")]));
            for path in [&link, &other] {
                let _ = std::fs::remove_file(path);
                std::fs::write(path, "another program's version").unwrap();
            }
            let refused = |path: &str| matches!(target.for_file(path).check(path), Err(vectorcraft_engine::EngineError::ChangedOnDisk));
            assert_eq!((refused(&link), refused(&other)), (automated, false), "automated: {automated}");
        }
    }

    /// The wait for a document's writes starts the queued save of another document, which asks something and
    /// comes to the front: the command goes on with the document it was given for.
    #[test]
    fn a_wait_for_a_documents_writes_keeps_it_in_front() {
        use crate::background::{Kind, Waits, queue_for};

        let folder = vectorcraft_testkit::TempDir::new("own-target-front");
        let own = folder.join("own.svg");
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": own.to_string_lossy()})).unwrap();
        let uid = app.session.active().unwrap().uid;
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        let other = app.session.active().unwrap().uid;
        crate::background::bring_to_front(&mut app, uid);
        std::fs::write(&own, "another program's version").unwrap();
        queue_for(&mut app, other, Waits::Document, Kind::Save, String::new(), |_| Ok(json!({"pending": "question"})));
        queue_for(&mut app, uid, Waits::Document, Kind::Export, String::new(), |_| Ok(json!({})));
        before_engine_command(&mut app, "document.save");
        assert!(!app.background.writes_for(uid) && !app.background.writes_for(other), "the queued work has run");
        assert_eq!(app.session.active().map(|st| st.uid), Some(uid));
    }

    /// The writer compares the file once more just before it replaces it, also when another program has put
    /// its file in the place of a hard link since the last comparison: automation's write is refused, and a
    /// person's goes on.
    #[test]
    fn a_write_keeps_a_file_put_in_the_place_of_a_hard_link_after_the_check() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-late-link");
        let (own, link) = (folder.join("own.svg"), folder.join("link.svg"));
        let path = link.to_string_lossy().into_owned();
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": own.to_string_lossy()})).unwrap();
        let uid = app.session.active().unwrap().uid;
        for (automated, kept) in [(true, "another program's version"), (false, "ours")] {
            let _ = std::fs::remove_file(&link);
            std::fs::hard_link(&own, &link).unwrap();
            let target = crate::file_asks::as_automated(&mut app, automated, |app| OwnTarget::of(app, uid, &path)).unwrap();
            std::fs::remove_file(&link).unwrap();
            std::fs::write(&link, "another program's version").unwrap();
            let written = target.replacing(&path, || fileio::write_atomic(&link, b"ours"));
            assert_eq!(written.is_err(), automated);
            assert_eq!(std::fs::read_to_string(&link).unwrap(), kept, "automated: {automated}");
        }
    }

    /// An answer allows an export to replace the file that another program put in the place of a hard link to the
    /// document's file. That file is not the document's, whose known version stays: a later change of it is found.
    #[test]
    fn an_export_over_the_file_in_the_place_of_a_link_keeps_the_documents_version() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-link-replaced");
        let (own, link) = (folder.join("own.svg"), folder.join("link.svg"));
        let path = link.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": own.to_string_lossy()})).unwrap();
        std::fs::hard_link(&own, &link).unwrap();
        let uid = app.session.active().unwrap().uid;
        let mut target = crate::file_asks::as_automated(&mut app, true, |app| OwnTarget::of(app, uid, &path)).unwrap();
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "another program's file").unwrap();
        target.approve(&path, &agreed_now(&mut app, &path));
        target.replacing(&path, || fileio::write_atomic(&link, b"ours")).expect("the answer allows it");
        assert_eq!(std::fs::read(&link).unwrap(), b"ours");
        let changed = || app.session.active().unwrap().own_file().map(|own| own.changed());
        assert_eq!(changed(), Some(false), "the document's own file is as the app wrote it");
        std::fs::write(&own, "another program's version").unwrap();
        assert_eq!(changed(), Some(true), "the change is found");
    }

    /// Another program writes the document's file right after a save has put it in place, before the save notes what it
    /// wrote. The version known is the one that the writer put there, with its size: it counts as the app's own when it
    /// is there again. A writer that gives no version leaves the one that the save notes.
    #[test]
    fn a_save_knows_the_version_that_its_writer_put_in_place() {
        const SAVED: &[u8] = b"saved";
        let folder = vectorcraft_testkit::TempDir::new("own-target-writers-version");
        let own = folder.join("own.svg");
        let path = own.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": path})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let changed = |app: &VectorcraftApp, there: &[u8]| {
            std::fs::write(&own, there).unwrap();
            app.session.active().unwrap().own_file().unwrap().changed()
        };
        for (writer_tells, later) in [(true, Some("a longer version of another program")), (true, None), (false, None)] {
            let about = format!("the writer tells the version: {writer_tells}, a later version: {later:?}");
            let target = OwnTarget::for_compared(&app, uid, &path, OwnFile::now(&path));
            target
                .replacing(&path, || {
                    let written = if writer_tells { fileio::write_atomic(&own, SAVED) } else { std::fs::write(&own, SAVED) };
                    written?;
                    if let Some(later) = later {
                        std::fs::write(&own, later)?;
                    }
                    target.written_after(&path, true, || Some(craft::platform::watch::content_digest(SAVED)));
                    std::io::Result::Ok(())
                })
                .unwrap();
            assert!(!changed(&app, SAVED), "{about}: the app's own version");
            assert!(changed(&app, b"other"), "{about}: another program's version of that size");
        }
    }

    /// An export through a hard link waits for the one before it, which puts the app's own file in the
    /// link's place: that is no other program's version.
    #[test]
    fn an_export_through_a_hard_link_waits_for_the_one_before_it() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-second-export");
        let (own, link) = (folder.join("own.svg"), folder.join("link.svg"));
        let path = link.to_string_lossy().into_owned();
        let services = crate::Services {
            write_shared: Some(std::sync::Arc::new(|p, b| vectorcraft_format::write_atomic(std::path::Path::new(p), b).map_err(|e| e.to_string()))),
            ..crate::Services::default()
        };
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": own.to_string_lossy()})).unwrap();
        std::fs::hard_link(&own, &link).unwrap();
        app.session.prefs.background_export = true;
        crate::file_asks::as_automated(&mut app, true, |app| {
            app.run("file.exportAs", json!({"path": path})).unwrap();
            let uid = app.session.active().unwrap().uid;
            assert!(app.background.writes_for(uid), "the first export is in the background");
            let reached = before_export(app, Some(uid), Some(&path));
            assert!(!app.background.writes_for(uid), "the document has no background writes");
            assert!(app.session.active().unwrap().own_file_at(&path).is_none(), "the first export replaced the hard link");
            for_export(app, Some(uid), &path, reached.as_ref()).expect("the second export is allowed");
        });
    }

    /// What the OK of a question about the file at `path` allows now, for automation's write.
    fn agreed_now(app: &mut VectorcraftApp, path: &str) -> PickedOwn {
        crate::file_asks::as_automated(app, true, |app| AskedFiles::of(app, &[path.to_string()]).now(false))
    }

    /// The OK for a hard link to the document's file counts for the version there then, not for one written before the
    /// export goes on, and not for a file that another program puts in the link's place later. An OK for that file
    /// counts for it alone.
    #[test]
    fn an_approval_through_a_hard_link_counts_for_the_version_there() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-approved-link");
        let (own, link) = (folder.join("own.svg"), folder.join("link.svg"));
        let path = link.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": own.to_string_lossy()})).unwrap();
        std::fs::hard_link(&own, &link).unwrap();
        let uid = app.session.active().unwrap().uid;
        let mut target = crate::file_asks::as_automated(&mut app, true, |app| OwnTarget::of(app, uid, &path)).unwrap();
        std::fs::write(&own, "another program's version").unwrap();
        let refused = |target: &OwnTarget| matches!(target.check(&path), Err(vectorcraft_engine::EngineError::ChangedOnDisk));
        assert!(refused(&target), "nobody agreed");
        let agreed = agreed_now(&mut app, &path);
        target.approve(&path, &agreed);
        assert!(!refused(&target), "the approved version");
        std::fs::write(&own, "a later version").unwrap();
        target.approve(&path, &agreed);
        assert!(refused(&target), "a version written between the answer and the export");
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "another program's new file").unwrap();
        assert!(refused(&target), "another file in the link's place");
        let agreed = agreed_now(&mut app, &path);
        target.approve(&path, &agreed);
        assert!(!refused(&target), "the new file, which the person agreed to replace");
        std::fs::write(&link, "a later file").unwrap();
        target.approve(&path, &agreed);
        assert!(refused(&target), "a later file in the link's place");
    }

    /// The hard link is gone when the person agrees to replace its file: the export may write there, but not over a
    /// file that another program puts in the link's place after that.
    #[test]
    fn an_approval_of_a_link_that_is_gone_allows_no_later_file() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-gone-link");
        let (own, link) = (folder.join("own.svg"), folder.join("link.svg"));
        let path = link.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": own.to_string_lossy()})).unwrap();
        std::fs::hard_link(&own, &link).unwrap();
        let uid = app.session.active().unwrap().uid;
        let mut target = crate::file_asks::as_automated(&mut app, true, |app| OwnTarget::of(app, uid, &path)).unwrap();
        std::fs::remove_file(&link).unwrap();
        let agreed = agreed_now(&mut app, &path);
        target.approve(&path, &agreed);
        target.check(&path).expect("no file is there");
        std::fs::write(&link, "another program's new file").unwrap();
        // The file can come before the export goes on with the answer, or after.
        for _ in 0..2 {
            assert!(matches!(target.check(&path), Err(vectorcraft_engine::EngineError::ChangedOnDisk)));
            target.approve(&path, &agreed);
        }
    }

    /// Another program removes the file as soon as an export has written it, and puts its own there later: the next
    /// automated write is refused.
    #[test]
    fn a_file_gone_right_after_its_write_is_still_compared() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-gone");
        let own = folder.join("own.svg").to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": own})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let mut target = || crate::file_asks::as_automated(&mut app, true, |app| OwnTarget::of(app, uid, &own));
        let writing = target().unwrap();
        std::fs::remove_file(&own).unwrap();
        writing.written_after(&own, true, || Some([7; 32]));
        target().expect("no file is there");
        std::fs::write(&own, "another program's version").unwrap();
        assert!(target().is_err_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)));
    }

    /// The drawing that another program writes to the document's file.
    const OTHER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50"><rect width="9" height="9"/></svg>"#;

    /// A save in the background tells what it wrote only after a Revert has read the file. Its end decides which of the
    /// two versions is the document's: the save's when it is there then, and else the one that was read. The other one
    /// counts as another program's when it is there later.
    #[test]
    fn the_end_of_a_save_decides_between_its_version_and_the_one_read_meanwhile() {
        let saved = "the save's version";
        // What is in the file at the end of the save, and the version that is the document's from then on.
        for (at_the_end, known) in [(OTHER, OTHER), (saved, saved), ("a third version", OTHER)] {
            let folder = vectorcraft_testkit::TempDir::new("own-target-end-of-save");
            let own = folder.join("own.svg");
            let path = own.to_string_lossy().into_owned();
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
            app.run("document.save", json!({"path": path})).unwrap();
            let uid = app.session.active().unwrap().uid;
            let began = FileMoment::now();
            std::fs::write(&own, OTHER).unwrap();
            app.run("shape.rectangle", json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
            app.run("file.revert", json!({"confirmed": true})).unwrap();
            std::fs::write(&own, saved).unwrap();
            let wrote = OwnFile::just_written(&path, craft::platform::watch::content_digest(saved.as_bytes())).unwrap();
            std::fs::write(&own, at_the_end).unwrap();
            app.session.note_own_file(uid, &path, wrote, began);
            app.session.settle_own_file(uid, FileMoment::now());
            let changed = [OTHER, saved].map(|later| {
                std::fs::write(&own, later).unwrap();
                app.session.active().unwrap().own_file().unwrap().changed()
            });
            assert_eq!(changed, [known != OTHER, known != saved], "at the end: {at_the_end}");
        }
    }

    /// The app knows what a save in the background wrote only once its writer returns. A Revert meanwhile reads
    /// the version that another program put in the place of the save's, or the one before the save puts its own
    /// in place. Either way the next save replaces the version that came last, and no later one.
    #[test]
    fn a_save_and_a_revert_meanwhile_count_in_the_order_of_the_file() {
        use std::sync::atomic::{AtomicBool, Ordering};

        for (writes_first, automated) in [(true, false), (true, true), (false, false), (false, true)] {
            let about = format!("the save writes first: {writes_first}, automated: {automated}");
            let folder = vectorcraft_testkit::TempDir::new("own-target-revert-meanwhile");
            let own = folder.join("own.svg");
            let path = own.to_string_lossy().into_owned();
            let (held, go_on) = (std::sync::Arc::new(AtomicBool::new(false)), crate::testing::background::Gate::default());
            let (holds, gate) = (held.clone(), go_on.clone());
            let write = move |p: &str, b: &[u8]| {
                let hold = || {
                    holds.store(true, Ordering::SeqCst);
                    gate.wait();
                };
                if !writes_first {
                    hold();
                }
                let written = fileio::write_atomic(std::path::Path::new(p), b).map_err(|e| e.to_string());
                if writes_first {
                    hold();
                }
                written
            };
            let services = crate::Services { write_shared: Some(std::sync::Arc::new(write)), ..crate::Services::default() };
            let mut app = VectorcraftApp::new(Session::new(), services);
            crate::testing::background::threaded(&mut app);
            let rectangle = |app: &mut VectorcraftApp, x: u8| app.run("shape.rectangle", json!({"x": x, "y": 5, "width": 20, "height": 20})).unwrap();
            app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
            app.run("document.save", json!({"path": path})).unwrap();
            rectangle(&mut app, 5);
            // With options no dialog asks for them.
            let params = json!({"path": path, "options": {}});
            let saving = crate::file_asks::as_automated(&mut app, automated, |app| app.run("file.saveAs", params)).unwrap();
            assert_eq!(saving["background"], true, "{about}");
            vectorcraft_testkit::wait_until("the writer of the save", || held.load(Ordering::SeqCst));
            let first = std::fs::read(&own).unwrap();
            if writes_first {
                std::fs::write(&own, OTHER).unwrap();
            }
            app.run("file.revert", json!({"confirmed": true})).unwrap();
            go_on.open();
            crate::background::wait_all(&mut app);

            let last = std::fs::read(&own).unwrap();
            assert_eq!(last == OTHER.as_bytes(), writes_first, "{about}");
            // At another place than the first one, which the Revert took back: the next save writes other bytes.
            rectangle(&mut app, 20);
            // Another program puts the version before that one back.
            std::fs::write(&own, &first).unwrap();
            let refused = app.run("document.save", json!({}));
            assert!(refused.is_err_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{about}: the version before is back");
            std::fs::write(&own, &last).unwrap();
            app.run("document.save", json!({})).unwrap_or_else(|e| panic!("{about}: {e}"));
            assert_ne!(std::fs::read(&own).unwrap(), last, "{about}");
            std::fs::write(&own, "a later version").unwrap();
            let refused = app.run("document.save", json!({}));
            assert!(refused.is_err_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{about}");
        }
    }

    /// A save records what it wrote again when it ends. When a later write has put its own version in the file by
    /// then, also one that was asked for while the save ran, that version stays, also when another program has put
    /// the save's version back.
    #[test]
    fn a_save_that_ends_after_a_later_write_leaves_its_version() {
        for put_back in [false, true] {
            let folder = vectorcraft_testkit::TempDir::new("own-target-later-write");
            let path = folder.join("own.svg").to_string_lossy().into_owned();
            let write = |bytes: &[u8]| {
                std::fs::write(&path, bytes).unwrap();
                OwnFile::just_written(&path, craft::platform::watch::content_digest(bytes)).unwrap()
            };
            let (known, save, later) = (OwnFileCell::default(), FileMoment::now(), FileMoment::now());
            let saved = write(b"saved");
            known.set(saved.clone(), save);
            known.set(write(b"later"), later);
            if put_back {
                std::fs::write(&path, b"saved").unwrap();
            }
            known.set(saved, save);
            assert_eq!(known.get().unwrap().changed(), put_back, "the later write's version counts, the save's is back: {put_back}");
            std::fs::write(&path, b"other").unwrap();
            assert!(known.get().unwrap().changed(), "another program's version");
        }
    }

    /// An app that writes its files where they are, each in the background as soon as it is asked for. The app takes
    /// the results only when it waits for them. Also what it wrote, in order.
    fn writing_at_once() -> (VectorcraftApp, crate::testing::background::Files) {
        let files = crate::testing::background::Files::default();
        let wrote = files.clone();
        let write = move |path: &str, bytes: &[u8]| {
            fileio::write_atomic(std::path::Path::new(path), bytes).map_err(|e| e.to_string())?;
            wrote.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((path.to_string(), bytes.to_vec()));
            Ok(())
        };
        let services = crate::Services { write_shared: Some(std::sync::Arc::new(write)), ..crate::Services::default() };
        let mut app = VectorcraftApp::new(Session::new(), services);
        crate::testing::background::with_jobs(&mut app, std::sync::Arc::new(craft::host::InlineJobs));
        (app, files)
    }

    /// The app takes the result of a save only after a Revert has read the file and a copy has replaced it. The
    /// copy's version is the document's from then on: another program has put the save's version back by then, and the
    /// next save that nobody can be asked about leaves that one.
    #[test]
    fn the_late_end_of_a_save_leaves_the_version_of_a_copy_after_it() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-late-end");
        let own = folder.join("own.svg");
        let (mut app, files) = writing_at_once();
        // With options no dialog asks for them.
        let params = json!({"path": own.to_string_lossy(), "options": {}});
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": own.to_string_lossy()})).unwrap();
        for (x, id) in [(5, "file.saveAs"), (20, "file.saveCopy")] {
            app.run("shape.rectangle", json!({"x": x, "y": 5, "width": 20, "height": 20})).unwrap();
            assert_eq!(app.run(id, params.clone()).unwrap()["background"], true, "{id}");
            if id == "file.saveAs" {
                app.run("file.revert", json!({"confirmed": true})).unwrap();
            }
        }
        let wrote: Vec<Vec<u8>> = files.lock().unwrap().iter().map(|(_, bytes)| bytes.clone()).collect();
        let [saved, copied] = <[Vec<u8>; 2]>::try_from(wrote).unwrap();
        assert_ne!(saved, copied);
        assert_eq!(std::fs::read(&own).unwrap(), copied, "the copy is in place");
        std::fs::write(&own, &saved).unwrap();
        crate::background::wait_all(&mut app);
        let refused = app.run("document.save", json!({}));
        assert!(refused.is_err_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)));
        assert_eq!(std::fs::read(&own).unwrap(), saved, "the other program's version stays");
    }

    /// A copy over the document's file waits behind a save that was asked for before it and starts later. The copy is
    /// written last, so its version is the document's, and the next save replaces it.
    #[test]
    fn a_copy_that_waited_behind_a_save_is_the_later_write() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-waiting-copy");
        let [own, other] = ["own.svg", "other.svg"].map(|name| folder.join(name));
        let (mut app, files) = writing_at_once();
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": own.to_string_lossy()})).unwrap();
        for (x, id, file, queued) in [(0, "file.saveCopy", &other, false), (10, "file.saveAs", &own, true), (20, "file.saveCopy", &own, true)] {
            app.run("shape.rectangle", json!({"x": x, "y": 5, "width": 20, "height": 20})).unwrap();
            let reply = app.run(id, json!({"path": file.to_string_lossy(), "options": {}})).unwrap();
            assert_eq!((reply["background"] == true, reply["queued"] == true), (true, queued), "{id} {file:?}");
        }
        // The save writes the drawing as it is at its turn, and the copy as it was when it was asked for.
        app.run("shape.rectangle", json!({"x": 30, "y": 5, "width": 20, "height": 20})).unwrap();
        crate::background::wait_all(&mut app);
        let wrote: Vec<Vec<u8>> = files.lock().unwrap().iter().map(|(_, bytes)| bytes.clone()).collect();
        let [_, saved, copied] = <[Vec<u8>; 3]>::try_from(wrote).unwrap();
        assert_ne!(saved, copied);
        assert_eq!(std::fs::read(&own).unwrap(), copied, "the copy is written last");
        app.run("document.save", json!({})).unwrap();
        assert_ne!(std::fs::read(&own).unwrap(), copied, "the next save replaces the copy");
    }

    /// The end of a save decides that its version is later than the one a Revert read meanwhile. The version of a
    /// write that has started when the app takes that end, and is recorded after it, is later still.
    #[test]
    fn a_write_that_started_before_the_end_of_a_save_is_the_later_one() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-started-before");
        let own = folder.join("own.svg");
        let path = own.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": path})).unwrap();
        let uid = app.session.active().unwrap().uid;
        app.run("shape.rectangle", json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
        let record = |app: &mut VectorcraftApp, version: &str, began: FileMoment| {
            std::fs::write(&own, version).unwrap();
            let wrote = OwnFile::just_written(&path, craft::platform::watch::content_digest(version.as_bytes())).unwrap();
            app.session.note_own_file(uid, &path, wrote, began);
        };
        let save = FileMoment::now();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let (saved, copied) = ("the save's version", "the copy's version");
        record(&mut app, saved, save);
        let ended = FileMoment::now();
        let copy = FileMoment::now();
        app.session.settle_own_file(uid, ended);
        record(&mut app, copied, copy);
        app.session.settle_own_file(uid, FileMoment::now());
        let changed = [copied, saved].map(|there| {
            std::fs::write(&own, there).unwrap();
            app.session.active().unwrap().own_file().unwrap().changed()
        });
        assert_eq!(changed, [false, true]);
    }

    /// A save and a copy over its file are written in the background, and a Revert reads the file while one of the two
    /// waits for its turn. Another program puts that version back, and the app takes the result of the save only once
    /// the copy has started. The copy's version is the document's from its own end on, so the next save replaces it and
    /// not the other one.
    #[test]
    fn the_end_of_a_save_decides_nothing_about_a_copy_that_has_started() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::testing::background::Gate;

        for during_copy in [true, false] {
            let about = format!("the Revert reads the file while the copy waits: {during_copy}");
            let folder = vectorcraft_testkit::TempDir::new("own-target-started-copy");
            let own = folder.join("own.svg");
            let path = own.to_string_lossy().into_owned();
            let (save, copy) = (Gate::default(), Gate::default());
            let (started, written) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
            let (gates, starts, writes) = ([save.clone(), copy.clone()], started.clone(), written.clone());
            let write = move |path: &str, bytes: &[u8]| {
                if let Some(gate) = gates.get(starts.fetch_add(1, Ordering::SeqCst)) {
                    gate.wait();
                }
                fileio::write_atomic(std::path::Path::new(path), bytes).map_err(|e| e.to_string())?;
                writes.fetch_add(1, Ordering::SeqCst);
                Ok(())
            };
            let services = crate::Services { write_shared: Some(Arc::new(write)), ..crate::Services::default() };
            let mut app = VectorcraftApp::new(Session::new(), services);
            crate::testing::background::threaded(&mut app);
            app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
            app.run("document.save", json!({"path": path})).unwrap();
            // With options no dialog asks for them.
            let params = json!({"path": path, "options": {}});
            for (x, id) in [(5, "file.saveAs"), (20, "file.saveCopy")] {
                app.run("shape.rectangle", json!({"x": x, "y": 5, "width": 20, "height": 20})).unwrap();
                assert_eq!(app.run(id, params.clone()).unwrap()["background"], true, "{about}: {id}");
            }
            let waits = |turn: usize| vectorcraft_testkit::wait_until("the writer", || started.load(Ordering::SeqCst) == turn);
            if during_copy {
                save.open();
                waits(2);
            } else {
                waits(1);
            }
            let read = std::fs::read(&own).unwrap();
            app.run("file.revert", json!({"confirmed": true})).unwrap();
            save.open();
            waits(2);
            // Writes the copy, whose result stays with the worker: what is in the file once the version is recorded.
            let finish_copy = |app: &VectorcraftApp| {
                copy.open();
                let recorded = || app.session.active().and_then(|st| st.own_file()).is_some_and(|file| !file.changed());
                vectorcraft_testkit::wait_until("the version of the copy", || written.load(Ordering::SeqCst) == 2 && recorded());
                std::fs::read(&own).unwrap()
            };
            let early = during_copy.then(|| finish_copy(&app));
            std::fs::write(&own, &read).unwrap();
            crate::background::wait_until(&mut app, |app| app.background.jobs.len() == 1);
            let copied = early.unwrap_or_else(|| finish_copy(&app));
            std::fs::write(&own, if during_copy { &copied } else { &read }).unwrap();
            crate::background::wait_all(&mut app);

            let changed = [&read, &copied].map(|there| {
                std::fs::write(&own, there).unwrap();
                app.session.active().unwrap().own_file().unwrap().changed()
            });
            assert_eq!(changed, [true, false], "{about}");
            app.run("document.save", json!({})).unwrap_or_else(|e| panic!("{about}: {e}"));
        }
    }

    /// An automated copy with a file for each artboard, the last of them the document's file, which another program
    /// changed: the copy writes none of its files.
    #[test]
    fn a_copy_refused_for_its_last_file_writes_none() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-copy");
        let services = crate::Services {
            write_shared: Some(std::sync::Arc::new(|p, b| vectorcraft_format::write_atomic(std::path::Path::new(p), b).map_err(|e| e.to_string()))),
            ..crate::Services::default()
        };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        let copies = json!({"path": folder.join("logo.eps").to_string_lossy(), "options": {"useArtboards": true}});
        app.session.execute("file.new", &json!({"width": 50, "height": 50, "artboards": 2})).unwrap();
        let copied = app.session.execute("file.saveCopy", &copies).unwrap();
        let files: Vec<String> = serde_json::from_value(copied["files"].clone()).unwrap();
        assert_eq!(files.len(), 3, "the central file and one for each artboard");
        app.session.execute("document.save", &json!({"path": files[2]})).unwrap();
        let contents = || files.iter().map(|file| std::fs::read(file).unwrap()).collect::<Vec<_>>();
        let mut copy = |x: i32| {
            app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
            // A copy written in the background tells of a refusal later.
            let _ = crate::file_asks::as_automated(&mut app, true, |app| app.run("file.saveCopy", copies.clone()));
            crate::background::wait_all(&mut app);
        };
        let saved = contents();
        copy(5);
        assert_ne!(contents()[0], saved[0], "a copy over the document's own version is written");
        std::fs::write(&files[2], "another program's version").unwrap();
        let before = contents();
        copy(20);
        assert_eq!(contents(), before);
    }

    /// The OK of the question about replacing files counts for the version that was there then, also when a later
    /// question about another file is answered before the export writes. An OK while no file is there allows none.
    #[test]
    fn an_approval_counts_for_the_version_that_was_there() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-approved");
        let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
        let (own, other) = (path("own.svg"), path("other.svg"));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": own})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let refused = |app: &mut VectorcraftApp| crate::file_asks::as_automated(app, true, |app| OwnTarget::of(app, uid, &own).is_err());
        let agree = |app: &mut VectorcraftApp, file: &str| {
            let agreed = agreed_now(app, file);
            note_approved(app, &[file.to_string()], &agreed);
        };
        assert!(!refused(&mut app), "the app's own version");
        std::fs::write(&own, "another program's version").unwrap();
        assert!(refused(&mut app), "nobody agreed");
        agree(&mut app, &own);
        assert!(refused(&mut app), "the answer was for another export");
        app.saves.replace_files_ok.push(own.clone());
        assert!(!refused(&mut app), "the approved version");
        let approved = std::fs::metadata(&own).unwrap().modified().unwrap();
        std::fs::write(&own, "ANOTHER PROGRAM'S VERSION").unwrap();
        std::fs::File::options().write(true).open(&own).unwrap().set_modified(approved).unwrap();
        assert!(refused(&mut app), "a later version with the size and time of the approved one");
        std::fs::write(&own, "a later version").unwrap();
        agree(&mut app, &other);
        assert!(refused(&mut app), "a version after the answer");
        agree(&mut app, &own);
        assert!(!refused(&mut app), "the later version is approved now");
        std::fs::remove_file(&own).unwrap();
        agree(&mut app, &own);
        std::fs::write(&own, "a later version").unwrap();
        assert!(refused(&mut app), "the version is put back after an answer that found no file");
    }

    /// The answer of a later question counts for a path that an earlier answer allowed too. For another path the
    /// earlier answer still counts. A later answer that found no file at a path allows none there.
    #[test]
    fn a_later_answer_counts_for_a_path_in_both() {
        let answer = |from: &str, paths: [(&str, bool); 2]| {
            let version = |(path, there): (&str, bool)| (path.to_string(), there.then(|| OwnFile::written(from, 1, None, None)));
            PickedOwn(Arc::new(paths.map(version).into()))
        };
        let panel = answer("the panel's", [("a.svg", true), ("b.svg", true)]);
        for (there, allows) in [(true, Some(("b.svg", "the question's"))), (false, None)] {
            let both = panel.and(&answer("the question's", [("b.svg", there), ("c.svg", true)]));
            let allowed: Vec<_> = both.allowed().map(|(path, version)| (path.as_str(), version.path())).collect();
            let expected: Vec<_> = [Some(("a.svg", "the panel's")), allows, Some(("c.svg", "the question's"))].into_iter().flatten().collect();
            assert_eq!(allowed, expected, "the later answer found a file: {there}");
        }
    }

    /// A save panel's answer allows a version of the document's file, and the file is gone at the OK of a later question
    /// about it. The export that goes on does not replace that version when another program puts it back, at the path of
    /// the file or in the place of a link to it.
    #[test]
    fn a_later_answer_that_found_no_file_ends_what_the_panel_allowed() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-revoked");
        let [own, link] = ["own.svg", "link.svg"].map(|name| folder.join(name).to_string_lossy().into_owned());
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": own})).unwrap();
        let uid = app.session.active().unwrap().uid;
        for path in [&link, &own] {
            let _ = std::fs::remove_file(&link);
            std::fs::write(&own, THEIRS).unwrap();
            std::fs::hard_link(&own, &link).unwrap();
            let panel = PickedOwn::at(&app, path, true);
            let target = panel.run(&mut app, |app| crate::file_asks::as_automated(app, true, |app| OwnTarget::of(app, uid, path)));
            let mut target = target.expect("the panel's answer allows the version");
            std::fs::remove_file(path).unwrap();
            target.approve(path, &agreed_now(&mut app, path));
            target.check(path).expect("no file is there");
            std::fs::write(path, THEIRS).unwrap();
            assert!(matches!(target.check(path), Err(vectorcraft_engine::EngineError::ChangedOnDisk)), "{path}");
        }
    }

    /// An answer can allow a file whose contents are not read, as in the place of a link to the document's file. An edit
    /// after the answer that keeps the size and the time of that file is found.
    #[cfg(unix)]
    #[test]
    fn an_answer_allows_no_later_edit_that_keeps_the_size_and_the_time() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-same-time");
        let (own, link) = (folder.join("own.svg"), folder.join("link.svg"));
        let path = link.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": own.to_string_lossy()})).unwrap();
        std::fs::hard_link(&own, &link).unwrap();
        let uid = app.session.active().unwrap().uid;
        let mut target = crate::file_asks::as_automated(&mut app, true, |app| OwnTarget::of(app, uid, &path)).unwrap();
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, THEIRS).unwrap();
        target.approve(&path, &agreed_now(&mut app, &path));
        target.check(&path).expect("the version that was there at the answer");
        let time = std::fs::metadata(&link).unwrap().modified().unwrap();
        let moved = vectorcraft_testkit::edit_until_change_time_moves(&link, || {
            std::fs::write(&link, THEIRS.to_uppercase()).unwrap();
            std::fs::File::options().write(true).open(&link).unwrap().set_modified(time).unwrap();
        });
        assert!(moved, "the file system gives a changed file another change time");
        assert!(matches!(target.check(&path), Err(vectorcraft_engine::EngineError::ChangedOnDisk)));
    }

    /// A writer puts the document's file in place and then panics, which its caller catches. The version that the caller
    /// notes after that is the one that the document knows.
    #[test]
    fn a_version_noted_after_a_writer_panicked_is_known() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-panic");
        let own = folder.join("own.svg");
        let path = own.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": path})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let target = OwnTarget::of(&app, uid, &path).unwrap();
        let write = std::panic::AssertUnwindSafe(|| {
            target.replacing::<()>(&path, || {
                std::fs::write(&own, THEIRS).unwrap();
                panic!("the writer failed");
            });
        });
        assert!(std::panic::catch_unwind(write).is_err(), "the writer panicked");
        target.written_after(&path, false, || Some(craft::platform::watch::content_digest(THEIRS.as_bytes())));
        assert!(!app.session.active().unwrap().own_file().unwrap().changed(), "the version that the app wrote");
        std::fs::write(&own, LATER).unwrap();
        assert!(app.session.active().unwrap().own_file().unwrap().changed(), "a version of another program");
    }

    /// What another program writes to the document's file, and what it writes there later.
    const THEIRS: &str = "another program's version";
    const LATER: &str = "a later version of the other program";

    /// What a helper of these tests gives, or the error that stopped it.
    type Made<T> = Result<T, Box<dyn std::error::Error>>;

    /// An app whose save panels the test answers, with a document that has its file at `own`. Another program writes
    /// [`LATER`] to the file `late` just before the app writes there.
    fn picking(own: &std::path::Path, late: Option<&std::path::Path>) -> Made<(VectorcraftApp, crate::testing::picks::Picker)> {
        let late = late.map(std::path::Path::to_path_buf);
        let write: crate::background::SharedWriteFn = std::sync::Arc::new(move |path: &str, bytes: &[u8]| {
            let path = std::path::Path::new(path);
            if late.as_deref() == Some(path) {
                std::fs::write(path, LATER).map_err(|e| e.to_string())?;
            }
            fileio::write_atomic(path, bytes).map_err(|e| e.to_string())
        });
        let at_once = write.clone();
        let services = crate::Services {
            write: Some(Box::new(move |path, bytes| at_once(path, bytes))),
            write_shared: Some(write),
            exists: Some(std::sync::Arc::new(|path: &str| std::path::Path::new(path).exists())),
            ..crate::Services::default()
        };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        app.session.prefs.background_export = true;
        app.session.prefs.background_save = true;
        let picker = crate::testing::picks::scripted(&mut app);
        app.run("file.new", json!({"width": 50, "height": 50}))?;
        app.run("shape.rectangle", json!({"x": 5, "y": 5, "width": 20, "height": 20}))?;
        app.run("document.save", json!({"path": own.to_string_lossy()}))?;
        Ok((app, picker))
    }

    /// The document was read from its file `own`, and reading it left something out.
    fn read_with_losses(app: &mut VectorcraftApp, own: &std::path::Path) -> Made<()> {
        let st = app.session.doc_mut()?;
        st.imported_from = Some(own.to_string_lossy().into_owned());
        st.import_losses = vec!["hidden layers".into()];
        Ok(())
    }

    /// Presses OK in the one dialog that is open, as automation or as a person, and ends what it starts.
    fn press_ok(app: &mut VectorcraftApp, automated: bool, what: &str) {
        let open = crate::testing::picks::open_dialogs(app);
        assert_eq!(open.len(), 1, "{what}: one dialog is open, {}", app.ui.status);
        crate::file_asks::as_automated(app, automated, |app| crate::testing::picks::answer_dialog(app, open[0].id, &[], true));
        crate::background::wait_all(app);
    }

    /// Automation runs `id`, which opens a save panel. It also presses OK in Export As, which comes before the panel.
    fn open_panel(app: &mut VectorcraftApp, picker: &crate::testing::picks::Picker, id: &str, params: &Value) {
        let reply = crate::file_asks::as_automated(app, true, |app| app.run(id, params.clone()));
        if id == "file.exportAs" {
            press_ok(app, true, id);
        }
        assert_eq!(picker.requests().len(), 1, "{id} {params} opens a save panel: {reply:?}, {}", app.ui.status);
    }

    /// Automation runs `id`, which opens a save panel ([`open_panel`]), and a person answers the panel with `path`.
    fn answer_panel(app: &mut VectorcraftApp, picker: &crate::testing::picks::Picker, id: &str, params: &Value, path: &std::path::Path) -> Made<()> {
        open_panel(app, picker, id, params);
        picker.answer_saved(&path.to_string_lossy(), None);
        let ctx = app.ui_ctx.clone().ok_or("the app has no window")?;
        crate::testing::picks::poll(app, &ctx);
        crate::background::wait_all(app);
        Ok(())
    }

    /// A person agrees in the save panel of automation's export or save to replace the document's file, which another
    /// program changed: the version there at the answer is replaced, and one written after it stays.
    #[test]
    fn a_save_panels_answer_replaces_the_version_that_is_there_then() {
        let writes = [
            ("file.saveForWeb", json!({"format": "gif", "acknowledgeLoss": true}), "link.gif"),
            ("file.export.svg", json!({"decimals": 2}), "own.svg"),
            ("file.export.pdf", json!({"acknowledgeLoss": true}), "link.pdf"),
            ("document.exportSelection", json!({"format": "svg"}), "own.svg"),
            ("document.exportSelection", json!({"acknowledgeLoss": false}), "own.svg"),
            ("document.exportForOffice", json!({"acknowledgeLoss": true}), "link.png"),
            ("file.saveCopy", json!({"options": {}, "acknowledgeLoss": true}), "link.svg"),
        ];
        for (id, params, name) in writes {
            for later in [false, true] {
                let folder = vectorcraft_testkit::TempDir::new("own-target-panel");
                let (own, file) = (folder.join("own.svg"), folder.join(name));
                let (mut app, picker) = picking(&own, later.then_some(file.as_path())).unwrap();
                if file != own {
                    // An export in another format replaces the drawing only when reading it left something out.
                    std::fs::hard_link(&own, &file).unwrap();
                    read_with_losses(&mut app, &own).unwrap();
                }
                // In place, so that the link leads to it too.
                std::fs::write(&own, THEIRS).unwrap();
                answer_panel(&mut app, &picker, id, &params, &file).unwrap();
                let there = std::fs::read(&file).unwrap();
                let found = (there == LATER.as_bytes(), there == THEIRS.as_bytes());
                assert_eq!(found, (later, false), "{id} {params}, a later version: {later}: {}", app.ui.status);
            }
        }
    }

    /// A save panel's answer allows the version that is there as the app takes it, in the frame in which the panel
    /// answers. An export goes on with it in the next frame: a version that another program writes by then stays. A copy
    /// goes on at once, so such a version comes after the copy.
    #[test]
    fn a_save_panels_answer_is_for_the_version_there_when_it_is_taken() {
        let writes = [
            ("file.export.svg", json!({"decimals": 2}), "own.svg"),
            ("file.saveForWeb", json!({"format": "gif", "acknowledgeLoss": true}), "link.gif"),
            ("file.saveCopy", json!({"options": {}, "acknowledgeLoss": true}), "link.svg"),
        ];
        for (id, params, name) in writes {
            for later in [false, true] {
                let folder = vectorcraft_testkit::TempDir::new("own-target-taken");
                let (own, file) = (folder.join("own.svg"), folder.join(name));
                let (mut app, picker) = picking(&own, None).unwrap();
                if file != own {
                    std::fs::hard_link(&own, &file).unwrap();
                    read_with_losses(&mut app, &own).unwrap();
                }
                std::fs::write(&own, THEIRS).unwrap();
                open_panel(&mut app, &picker, id, &params);
                picker.answer_saved(&file.to_string_lossy(), None);
                let ctx = app.ui_ctx.clone().unwrap();
                app.take_file_answers(&ctx);
                crate::background::wait_all(&mut app);
                if later {
                    std::fs::write(&file, LATER).unwrap();
                }
                crate::testing::picks::poll(&mut app, &ctx);
                crate::background::wait_all(&mut app);
                let there = std::fs::read(&file).unwrap();
                let found = (there == LATER.as_bytes(), there == THEIRS.as_bytes());
                assert_eq!(found, (later, false), "{id} {params}, a later version: {later}: {}", app.ui.status);
            }
        }
    }

    /// The answer of a question about replacing the document's file allows the version that is there as a person presses
    /// Replace or a control request gives the OK. The app goes on with it later: a version that another program writes by
    /// then stays. The export asks about the name with the extension added, or about a list of files.
    #[test]
    fn a_questions_answer_is_for_the_version_there_when_it_is_given() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use craft::ui::testing::{Fixture, Room};

        let rows = [(false, false, false), (false, false, true), (false, true, true), (true, false, false), (true, false, true), (true, true, true)];
        for (list, by_request, later) in rows {
            let what = format!("a list: {list}, a request answers: {by_request}, a later version: {later}");
            let folder = vectorcraft_testkit::TempDir::new("own-target-given");
            let own = folder.join("own.svg");
            let (app, picker) = picking(&own, None).unwrap();
            let app = Rc::new(RefCell::new(app));
            let shown = Rc::clone(&app);
            // Shows the questions alone. The app goes on with their answers in the pump below.
            let mut fixture = Fixture::new(move |ui| {
                let dialogs = shown.borrow().dialogs().unwrap();
                dialogs.with(|host| host.run(ui));
            });
            fixture.in_room(Room::Window);
            let ctx = fixture.ctx().clone();
            std::fs::write(&own, THEIRS).unwrap();
            {
                let mut app = app.borrow_mut();
                app.ui_ctx = Some(ctx.clone());
                craft::host::Host::clone(&app.host).install(&ctx);
                if list {
                    let (uid, file) = (app.session.active().unwrap().uid, own.to_string_lossy().into_owned());
                    let params = json!({"path": file, "decimals": 2});
                    crate::file_asks::as_automated(&mut app, true, |app| {
                        crate::dialogs::confirm::ask_replace_files(app, uid, &[file], &[], "", "file.export.svg", params);
                    });
                } else {
                    answer_panel(&mut app, &picker, "file.export.svg", &json!({"decimals": 2}), &folder.join("own")).unwrap();
                }
            }
            fixture.settle();
            let open = crate::testing::picks::open_dialogs(&app.borrow());
            assert_eq!(open.len(), 1, "{what}: one question is open, {}", app.borrow().ui.status);
            if by_request {
                let dialogs = app.borrow().dialogs().unwrap();
                assert!(dialogs.with(|host| host.confirm_by_id(&ctx, open[0].id)), "{what}: the question takes the answer");
            } else {
                let replace = fixture.by_label("Replace").expect("the question's button");
                fixture.click(&replace);
            }
            if later {
                std::fs::write(&own, LATER).unwrap();
            }
            let mut app = app.borrow_mut();
            crate::dialogs::host::pump(&mut app, &ctx);
            crate::background::wait_all(&mut app);
            let there = std::fs::read(&own).unwrap();
            let found = (there == LATER.as_bytes(), there == THEIRS.as_bytes());
            assert_eq!(found, (later, false), "{what}: {}", app.ui.status);
        }
    }

    /// What an export asks after the save panel.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Asks {
        /// Whether to replace the file at the name with the extension added, which the panel did not ask about.
        Name,
        /// Whether what replacing the file loses may be lost.
        Losses,
        /// Whether to replace the file at the name of the image that the export writes beside its own.
        Image,
        /// The options of the format, in which automation presses OK. A person answers the questions.
        Options,
    }

    /// Leaves an earlier file at the name of the image that an SVG export of the drawing writes beside `own`.
    fn leave_an_image(app: &mut VectorcraftApp, own: &std::path::Path) -> Made<()> {
        app.run("object.rasterize", json!({"ppi": 72}))?;
        let copies = own.with_file_name("copies");
        std::fs::create_dir(&copies)?;
        let copy = json!({"path": copies.join("own.svg").to_string_lossy(), "images": "link"});
        let copy = app.session.execute("document.export", &copy)?;
        let image = copy["linked"][0].as_str().and_then(|image| std::path::Path::new(image).file_name()).ok_or("the copy has no linked image")?;
        std::fs::write(own.with_file_name(image), "an earlier file")?;
        Ok(())
    }

    /// Another program writes the document's file again while an export asks something after the save panel. That version
    /// is replaced when the question is about the file itself, and stays after any other question: the answer of the
    /// save panel was for the version before.
    #[test]
    fn a_question_after_the_save_panel_keeps_what_the_panels_answer_allowed() {
        let exporter = vectorcraft_plugins::wat::exporter("test.ui.own", r#"["tow"]"#, r#"{"size":{"type":"number","min":0,"max":9,"default":4}}"#);
        let exporter = wat::parse_str(vectorcraft_plugins::wat::returning(&exporter, r#"{"dataBase64":"SGk="}"#)).unwrap();
        // Plug-ins count for the whole process, whichever session installs them.
        let mut plugins = Session::new();
        plugins.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&exporter)})).unwrap();
        let exports: [(&str, Value, &str, &[Asks]); _] = [
            ("file.export.svg", json!({"decimals": 2}), "own", &[Asks::Name]),
            ("file.export.svg", json!({"decimals": 2}), "own.svg", &[Asks::Losses]),
            ("file.export.pdf", json!({"viewAfterSaving": false}), "own.pdf", &[Asks::Losses]),
            ("file.export.svg", json!({"images": "link"}), "own.svg", &[Asks::Image]),
            ("file.exportAs", json!({"format": "svg"}), "own.svg", &[Asks::Options]),
            ("file.exportAs", json!({"format": "pdf"}), "own.pdf", &[Asks::Options]),
            ("file.exportAs", json!({"format": "tow"}), "link.tow", &[Asks::Options, Asks::Losses]),
        ];
        for (id, params, answer, asks) in exports {
            for changed in [false, true] {
                let what = format!("{id} {params} to {answer} asks about {asks:?}, changed meanwhile: {changed}");
                let folder = vectorcraft_testkit::TempDir::new("own-target-question");
                let own = folder.join(if answer == "own.pdf" { "own.pdf" } else { "own.svg" });
                let file = if answer == "own" { own.clone() } else { folder.join(answer) };
                let (mut app, picker) = picking(&own, None).unwrap();
                if file != own {
                    std::fs::hard_link(&own, &file).unwrap();
                }
                if asks.contains(&Asks::Losses) {
                    read_with_losses(&mut app, &own).unwrap();
                }
                if asks == [Asks::Image] {
                    leave_an_image(&mut app, &own).unwrap();
                }
                std::fs::write(&own, THEIRS).unwrap();
                answer_panel(&mut app, &picker, id, &params, &folder.join(answer)).unwrap();
                assert_eq!(std::fs::read_to_string(&file).unwrap(), THEIRS, "{what}: nothing is written before the question");
                if changed {
                    // A new file in the place of the one there, which can be a link: most programs save so.
                    let new = folder.join("new");
                    std::fs::write(&new, LATER).unwrap();
                    std::fs::rename(&new, &file).unwrap();
                }
                // The first answer ends an export that leaves the file as it is.
                let stays = changed && asks != [Asks::Name];
                let answered = if stays { &asks[..1] } else { asks };
                for asked in answered {
                    press_ok(&mut app, *asked == Asks::Options, &what);
                }
                let there = std::fs::read(&file).unwrap();
                let found = (there == LATER.as_bytes(), there == THEIRS.as_bytes());
                assert_eq!(found, (stays, false), "{what}: {}", app.ui.status);
            }
        }
        plugins.execute("plugin.remove", &json!({"id": "test.ui.own"})).unwrap();
    }

    /// What a save panel's answer allows counts for the path that was answered, for the version there then, and only
    /// while the write that goes on with the answer starts. Other work that starts meanwhile does not have it.
    #[test]
    fn a_save_panels_answer_counts_for_its_path_and_its_write() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-answer");
        let [own, link] = ["own.svg", "link.svg"].map(|name| folder.join(name).to_string_lossy().into_owned());
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": own})).unwrap();
        std::fs::hard_link(&own, &link).unwrap();
        let uid = app.session.active().unwrap().uid;
        // Whether a write to the document's file, and one to the link, may go on: a single file, and one of several.
        let allowed = |app: &mut VectorcraftApp| {
            let several = before_files(app, &[own.clone(), link.clone()]);
            [&own, &link].map(|path| (OwnTarget::of(app, uid, path).is_ok(), several.for_file(path).check(path).is_ok()))
        };
        let (no, yes) = ((false, false), (true, true));
        std::fs::write(&own, THEIRS).unwrap();
        crate::file_asks::as_automated(&mut app, true, |app| {
            assert_eq!(allowed(app), [no, no], "nobody agreed");
            PickedOwn::at(app, &link, true).run(app, |app| {
                assert_eq!(allowed(app), [no, yes], "the answer was the link");
                let allowance = crate::io::save::take_allowance(app);
                assert_eq!(allowed(app), [no, no], "other work that starts meanwhile");
                crate::io::save::give_allowance(app, allowance);
                assert_eq!(allowed(app), [no, yes], "the write goes on");
                std::fs::write(&own, LATER).unwrap();
                assert_eq!(allowed(app), [no, no], "a version written after the answer");
            });
            let failed = std::panic::AssertUnwindSafe(|| PickedOwn::at(app, &link, true).run(app, |_| -> bool { panic!("the write failed") }));
            assert!(std::panic::catch_unwind(failed).is_err(), "the write panicked");
            assert_eq!(allowed(app), [no, no], "after the write");
        });
    }

    /// A save that compared the document's file replaces the version it compared and the one that the app wrote last, and
    /// no other. Without a version that the app knows, it replaces the one it compared alone.
    #[test]
    fn a_save_that_compared_its_file_replaces_no_later_version() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-compared");
        let own = folder.join("own.svg");
        let path = own.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": path})).unwrap();
        let written = std::fs::read(&own).unwrap();
        let uid = app.session.active().unwrap().uid;
        let no_document = uid + 1;
        for (uid, knows) in [(uid, true), (no_document, false)] {
            std::fs::write(&own, "another program's version").unwrap();
            let target = OwnTarget::for_compared(&app, uid, &path, OwnFile::now(&path));
            let refused = || matches!(target.check(&path), Err(vectorcraft_engine::EngineError::ChangedOnDisk));
            assert!(target.is_compared() && !refused(), "the version it compared");
            std::fs::write(&own, "a later version of another program").unwrap();
            assert!(refused(), "a version written after that");
            std::fs::write(&own, &written).unwrap();
            assert_eq!(refused(), !knows, "the contents that the app wrote last");
        }
    }

    /// The app does not know the contents of a large file that it opened. A save that compared such a file does not
    /// replace it once it was edited, also when the edit kept its size and time.
    #[cfg(unix)]
    #[test]
    fn a_save_that_compared_a_file_of_unknown_contents_goes_by_its_change_time() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-change-time");
        let own = folder.join("own.svg");
        let path = own.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": path})).unwrap();
        let uid = app.session.active().unwrap().uid;
        app.session.note_own_file(uid, &path, OwnFile::now(&path).unwrap(), FileMoment::now());
        let target = OwnTarget::for_compared(&app, uid, &path, OwnFile::now(&path).map(OwnFile::by_change_time));
        target.check(&path).expect("the version it compared");
        let compared = std::fs::metadata(&own).unwrap();
        let edited = vec![b'x'; usize::try_from(compared.len()).unwrap()];
        let moved = vectorcraft_testkit::edit_until_change_time_moves(&own, || {
            std::fs::write(&own, &edited).unwrap();
            std::fs::File::options().write(true).open(&own).unwrap().set_modified(compared.modified().unwrap()).unwrap();
        });
        assert!(moved, "the file system gives a changed file another change time");
        assert!(matches!(target.check(&path), Err(vectorcraft_engine::EngineError::ChangedOnDisk)));
    }
}
