//! Writes over the document's own file that compare it just before they replace it ([`OwnFile::check`]): a save
//! or an export that automation wants leaves a version that another program wrote as it is, and a save that
//! compared the file before it was to write compares a later version again ([`OwnTarget::for_compared`]).

use super::fileio::{OwnFile, OwnFileCell, SaveMode, one_file};
use super::{VectorcraftApp, fileio};

/// A document's own file, for a write that may replace it.
#[derive(Clone, Default)]
pub(super) struct OwnTarget {
    /// The version that the app last read or wrote, shared with the document and its other writes.
    file: OwnFileCell,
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
}

/// A path that led to a document's own file, and the version the document knows of that file.
pub(super) type Reached = (String, OwnFile);

impl OwnTarget {
    /// A target that compares `file`, as for a write that automation asked for.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn unasked_for_test(file: OwnFile) -> Self {
        let target = Self { unasked: true, ..Self::default() };
        target.file.set(file);
        target
    }

    /// The file of document `uid`, for a write that starts now.
    pub(super) fn capture(app: &VectorcraftApp, uid: u64) -> Self {
        let file = own_file_cell(app, uid);
        let replaces = |file: &OwnFile| app.saves.replace_files_ok.iter().any(|path| file.is_at(path));
        let version = |file: OwnFile| app.saves.approved_own.iter().find(|approved| approved.path() == file.path()).cloned();
        let approved = file.get().filter(replaces).and_then(version);
        Self { file, unasked: app.automation_asked(), approved, ..Self::default() }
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
        Self { file, compared: true, reached, approved: version, ..Self::default() }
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
            if !links.is_empty() {
                let file = self.known(file);
                target.reached.retain(|(reached, _)| !links.contains(reached));
                target.reached.extend(links.into_iter().map(|link| (link, file.clone())));
            }
        }
        target
    }

    /// [`Self::reaching`] for the file at `path` alone, one of several that are written: without the other paths
    /// that led to the file.
    pub(super) fn for_file(&self, path: &str) -> Self {
        let reached = self.compared_at(path).map(|file| (path.to_string(), file)).into_iter().collect();
        Self { file: self.file.clone(), reached, approved: self.approved.clone(), ..*self }
    }

    fn file_at(&self, path: &str) -> Option<OwnFile> {
        self.file.get().filter(|file| file.is_at(path))
    }

    /// The version that the document's file is compared with when `path` leads to it ([`Self::known`]).
    fn known_at(&self, path: &str) -> Option<OwnFile> {
        self.file_at(path).map(|file| self.known(file))
    }

    /// The version that the document's file `file` is compared with: the approved one while that is there, or once
    /// the file is another than the app knows.
    fn known(&self, file: OwnFile) -> OwnFile {
        // What a save compared is the document's file, however its path is spelled.
        let approved = self.approved.as_ref().filter(|approved| self.compared || approved.path() == file.path());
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
    /// Notes the version that the writer put in place, also when it failed after that.
    pub(super) fn replacing<T>(&self, path: &str, write: impl FnOnce() -> T) -> T {
        let (out, placed) = fileio::comparing_own_file(self.compared_at(path), path, write);
        if let Some(placed) = placed {
            self.file.set(placed);
        }
        out
    }

    /// Notes that a person just agreed to replace the file at `path`: the version there now may be replaced, a
    /// later one not. When `path` leads to the document's file, that version is the only one read: another file
    /// put at `path` meanwhile is not agreed to.
    pub(super) fn approve(&mut self, path: &str) {
        let own = self.file_at(path);
        if own.is_none() && self.reached_at(path).is_none() {
            return;
        }
        self.approve_version(path, OwnFile::now_with_contents(own.as_ref().map_or(path, OwnFile::path)));
    }

    /// [`Self::approve`] of `version`, the one that was at `path` when the person agreed.
    pub(super) fn approve_version(&mut self, path: &str, version: Option<OwnFile>) {
        // When no file is there any more, one that comes later is still compared with the version from before.
        if let Some(at) = self.reached_at(path)
            && let Some(version) = &version
        {
            self.reached[at] = (path.to_string(), version.clone());
        }
        if self.file_at(path).is_some() {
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
            self.file.set(written);
        }
    }

    /// Records a successful write or verifies the file after a writer reports an error. A write that nobody
    /// was asked about can have been refused over the same contents: [`Self::replacing`] tells whether it
    /// put the file in place.
    pub(super) fn written_after(&self, path: &str, success: bool, digest: impl FnOnce() -> Option<[u8; 32]>) {
        self.written(path, || digest().filter(|digest| success || !self.unasked && holds(path, *digest)));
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
    OwnTarget::unchecked(app, uid, path).reached.pop()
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
    if target.reached.is_empty() {
        target.reached.extend(reached.cloned());
    }
    target.check(path).map_err(|e| e.to_string())?;
    Ok(target)
}

/// The version that is at `path` now, when `path` leads to the own file of an open document.
pub(crate) fn own_version_at(app: &VectorcraftApp, path: &str) -> Option<OwnFile> {
    let own = app.session.documents().iter().filter_map(|st| st.own_file()).find(|own| own.is_at(path))?;
    OwnFile::now_with_contents(own.path())
}

/// Notes the versions at `files`, which the person just agreed to replace, of those that are the own file of an
/// open document. A file agreed to before keeps the version it had then.
pub(crate) fn note_approved(app: &mut VectorcraftApp, files: &[String]) {
    let own = |st: &vectorcraft_engine::DocState| st.own_file().filter(|own| files.iter().any(|file| own.is_at(file)));
    for own in app.session.documents().iter().filter_map(own).collect::<Vec<_>>() {
        app.saves.approved_own.retain(|approved| approved.path() != own.path());
        app.saves.approved_own.extend(OwnFile::now_with_contents(own.path()));
    }
}

/// Whether an export to `path` can write `file`: the one at `path` or, when it writes `several` files, one beside
/// it whose name starts as `path` does. A hard or symbolic link to `file` with such a name counts too. Names in other
/// letter cases are equal here, since they can name one file.
fn export_writes(path: &str, several: bool, file: &str) -> bool {
    if file == path || fileio::same_file(file, path) {
        return true;
    }
    let stem = std::path::Path::new(path).with_extension("").to_string_lossy().to_lowercase();
    let named = |file: &str| file.to_lowercase().starts_with(&stem);
    several && (named(file) || OwnFile::now(file).is_some_and(|own| own.links_beside([path]).iter().any(|link| named(link))))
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
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;

    /// Another program puts its file in the place of a hard link to the document's file while an export
    /// through that link is encoded: automation's export is refused, and a person's goes on.
    #[test]
    fn an_export_compares_the_file_in_the_place_of_a_hard_link() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-hard-link");
        let (own, link) = (folder.join("own.svg"), folder.join("link.svg"));
        let path = link.to_string_lossy().into_owned();
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": own.to_string_lossy()})).unwrap();
        let uid = app.session.active().map(|st| st.uid);
        for automated in [true, false] {
            let _ = std::fs::remove_file(&link);
            std::fs::hard_link(&own, &link).unwrap();
            let target = crate::file_asks::as_automated(&mut app, automated, |app| {
                let reached = before_export(app, uid, Some(&path));
                std::fs::remove_file(&link).unwrap();
                std::fs::write(&link, "another program's version").unwrap();
                for_export(app, uid, &path, reached.as_ref()).map(drop)
            });
            match target {
                Ok(()) => assert!(!automated, "automation's export replaces the file"),
                Err(e) => assert!(automated && e.contains(vectorcraft_engine::CHANGED_ON_DISK), "automated: {automated}, {e}"),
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

    /// An export of several files can write the document's file through a hard link that has the name of one of them.
    /// The letter case of the link's name does not matter. A link with another name and an export of one file leave it
    /// alone.
    #[test]
    fn an_export_of_several_files_can_write_the_document_through_a_link_beside_it() {
        let folder = vectorcraft_testkit::TempDir::new("own-target-companion");
        let at = |name: &str| folder.join(name).to_string_lossy().into_owned();
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), crate::Services::default()));
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": at("own.svg")})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let replaces = |app: &VectorcraftApp, several| export_may_replace(app, uid, &at("sheet.png"), several);
        assert!(!replaces(&app, true), "no link");
        std::fs::hard_link(at("own.svg"), at("other.png")).unwrap();
        assert!(!replaces(&app, true), "a link that no file of the export is named as");
        std::fs::hard_link(at("own.svg"), at("Sheet-2.png")).unwrap();
        assert!(replaces(&app, true), "a link named as a file of the export");
        assert!(!replaces(&app, false), "an export of one file");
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

    /// The OK for a hard link to the document's file counts for the version there then, not for a file that another
    /// program puts in the link's place later.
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
        target.approve(&path);
        assert!(!refused(&target), "the approved version");
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "another program's new file").unwrap();
        assert!(refused(&target), "another file in the link's place");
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
        target.approve(&path);
        target.check(&path).expect("no file is there");
        std::fs::write(&link, "another program's new file").unwrap();
        assert!(matches!(target.check(&path), Err(vectorcraft_engine::EngineError::ChangedOnDisk)));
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
    /// question about another file is answered before the export writes.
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
        assert!(!refused(&mut app), "the app's own version");
        std::fs::write(&own, "another program's version").unwrap();
        assert!(refused(&mut app), "nobody agreed");
        note_approved(&mut app, std::slice::from_ref(&own));
        assert!(refused(&mut app), "the answer was for another export");
        app.saves.replace_files_ok.push(own.clone());
        assert!(!refused(&mut app), "the approved version");
        let approved = std::fs::metadata(&own).unwrap().modified().unwrap();
        std::fs::write(&own, "ANOTHER PROGRAM'S VERSION").unwrap();
        std::fs::File::options().write(true).open(&own).unwrap().set_modified(approved).unwrap();
        assert!(refused(&mut app), "a later version with the size and time of the approved one");
        std::fs::write(&own, "a later version").unwrap();
        note_approved(&mut app, &[other]);
        assert!(refused(&mut app), "a version after the answer");
    }

    /// An automated Save for Web opens a save panel, and the person agrees there to replace the document's file, which
    /// another program changed: the image replaces that version. The path named without a panel is refused.
    #[test]
    fn a_web_image_replaces_the_changed_file_that_the_save_panel_asked_about() {
        for picked in [true, false] {
            let folder = vectorcraft_testkit::TempDir::new("own-file-web-panel");
            let own = folder.join("own.gif").to_string_lossy().into_owned();
            let services = crate::Services {
                exists: Some(std::sync::Arc::new(|p| std::path::Path::new(p).exists())),
                write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
                ..crate::Services::default()
            };
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
            let picker = crate::tests_picks::scripted(&mut app);
            app.session.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
            app.session.execute("document.save", &json!({"path": own, "format": "svg"})).unwrap();
            std::fs::write(&own, "another program's version").unwrap();
            let mut params = json!({"format": "gif"});
            if !picked {
                params["path"] = json!(own);
            }
            let asked = crate::file_asks::as_automated(&mut app, true, |app| app.run("file.saveForWeb", params));
            if picked {
                assert_eq!(asked, Ok(json!({"pending": "fileDialog"})));
                picker.answer_saved(&own, None);
                let ctx = app.ui_ctx.clone().unwrap();
                crate::tests_picks::poll(&mut app, &ctx);
                assert!(std::fs::read(&own).unwrap().starts_with(b"GIF89a"), "{}", app.ui.status);
            } else {
                assert!(asked.is_err_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)));
                assert_eq!(std::fs::read(&own).unwrap(), b"another program's version");
            }
        }
    }

    /// The save panel's answer counts for the version that was there then: a batch takes that one and no later one.
    #[test]
    fn a_batch_replaces_the_version_picked_in_the_save_panel_and_no_later_one() {
        use super::super::export::OutputBatch;
        let folder = vectorcraft_testkit::TempDir::new("own-file-batch-panel");
        let own = folder.join("own.svg").to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("document.save", &json!({"path": own})).unwrap();
        std::fs::write(&own, "another program's version").unwrap();
        let mut batch = crate::file_asks::as_automated(&mut app, true, |app| OutputBatch::before_encoding(app, std::slice::from_ref(&own)));
        let refused = |batch: &mut OutputBatch| {
            batch.check_own_file(std::iter::once(own.as_str())).is_err_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK))
        };
        assert!(refused(&mut batch), "nobody agreed");
        let other = folder.join("other.svg").to_string_lossy().into_owned();
        std::fs::write(&other, "no document's file").unwrap();
        assert!(own_version_at(&app, &other).is_none(), "another file");
        let picked = own_version_at(&app, &own).expect("the document's file");
        batch.approve_picked(&own, picked.clone());
        assert!(!refused(&mut batch), "the approved version");
        std::fs::write(&own, "a later version").unwrap();
        assert!(refused(&mut batch), "a version after the answer");
        batch.approve_picked(&own, picked);
        assert!(refused(&mut batch), "a version written between the answer and the batch");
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
        app.session.note_own_file(uid, &path, OwnFile::now(&path).unwrap());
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
