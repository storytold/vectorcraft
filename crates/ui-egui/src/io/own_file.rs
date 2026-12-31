//! Writes over the document's own file that nobody can be asked about: a save or an export that
//! automation wants leaves a version that another program wrote as it is ([`OwnFile::check`]).

use super::fileio::{OwnFile, OwnFileCell, SaveMode};
use super::{VectorcraftApp, fileio};

/// A document's own file, for a write that may replace it.
#[derive(Clone, Default)]
pub(super) struct OwnTarget {
    /// The version that the app last read or wrote, shared with the document and its other writes.
    file: OwnFileCell,
    /// Automation asked for the write and nobody answered a question about the file, so a changed one is
    /// not replaced.
    unasked: bool,
    /// The version there at the OK of the question about replacing the file ([`note_approved`]). That one
    /// may be replaced, a later one not.
    approved: Option<OwnFile>,
}

impl OwnTarget {
    /// The file of document `uid`, for a write that starts now. `answered`: the changed file was asked
    /// about before.
    pub(super) fn capture(app: &VectorcraftApp, uid: u64, answered: bool) -> Self {
        let file = app.session.documents().iter().find(|st| st.uid == uid).map(|st| st.own_file_cell()).unwrap_or_default();
        let replaces = |file: &OwnFile| app.saves.replace_files_ok.iter().any(|path| file.is_at(path));
        let version = |file: OwnFile| app.saves.approved_own.iter().find(|approved| approved.path() == file.path()).cloned();
        let approved = file.get().filter(replaces).and_then(version);
        Self { file, unasked: !answered && app.automation_asked(), approved }
    }

    /// [`Self::capture`] for a write to `path`. An error when `path` is that file and must not be
    /// replaced.
    pub(super) fn of(app: &VectorcraftApp, uid: u64, path: &str, answered: bool) -> Result<Self, String> {
        let target = Self::capture(app, uid, answered);
        target.check(path).map_err(|e| e.to_string())?;
        Ok(target)
    }

    fn file_at(&self, path: &str) -> Option<OwnFile> {
        self.file.get().filter(|file| file.is_at(path))
    }

    /// The version that the file at `path` is compared with: the approved one once the file is another
    /// than the app knows.
    fn compared(&self, path: &str) -> Option<OwnFile> {
        let file = self.file_at(path)?;
        let approved = self.approved.as_ref().filter(|approved| approved.path() == file.path() && file.changed());
        Some(approved.cloned().unwrap_or(file))
    }

    /// Whether `path` names the document's own file.
    pub(super) fn is_at(&self, path: &str) -> bool {
        self.file_at(path).is_some()
    }

    /// Whether the file at `path` may be written now.
    pub(super) fn check(&self, path: &str) -> vectorcraft_engine::Result<()> {
        if !self.unasked {
            return Ok(());
        }
        self.compared(path).map_or(Ok(()), |file| file.check())
    }

    /// `fill`, which encodes into the file at `path`, with [`Self::check`] once it is encoded: that takes a
    /// while, and another program may have written the file meanwhile.
    pub(super) fn checking_fill<'a>(
        &'a self,
        path: &'a str,
        fill: &'a mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>,
    ) -> impl FnMut(&mut dyn std::io::Write) -> std::io::Result<()> + 'a {
        move |w| {
            fill(w)?;
            self.check(path).map_err(std::io::Error::other)
        }
    }

    /// Runs `write`, which writes the file at `path`, with [`Self::check`] once more just before the
    /// writer replaces the file: the bytes are flushed to the disk before that, which takes a while too.
    /// Notes the version that the writer put in place, also when it failed after that.
    pub(super) fn replacing<T>(&self, path: &str, write: impl FnOnce() -> T) -> T {
        let compared = if self.unasked { self.compared(path) } else { None };
        let (out, placed) = fileio::comparing_own_file(compared, write);
        if placed.is_some() {
            self.file.set(placed);
        }
        out
    }

    /// This file once a person answered the question about replacing it.
    pub(super) fn answered(self) -> Self {
        Self { unasked: false, ..self }
    }

    /// Notes that bytes with the SHA-256 `digest` were written to the file at `path`.
    fn written(&self, path: &str, digest: impl FnOnce() -> Option<[u8; 32]>) {
        if let Some(file) = self.file_at(path)
            && let Some(digest) = digest()
        {
            self.file.set(OwnFile::just_written(file.path(), digest));
        }
    }

    /// Records a successful write or verifies the file after a writer reports an error. A write that nobody
    /// was asked about can have been refused over the same contents: [`Self::replacing`] tells whether it
    /// put the file in place.
    pub(super) fn written_after(&self, path: &str, success: bool, digest: impl FnOnce() -> Option<[u8; 32]>) {
        self.written(path, || digest().filter(|digest| success || !self.unasked && holds(path, *digest)));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn holds(path: &str, digest: [u8; 32]) -> bool {
    super::save::holds(std::path::Path::new(path), digest)
}

#[cfg(target_arch = "wasm32")]
fn holds(_: &str, _: [u8; 32]) -> bool {
    false
}

/// [`OwnTarget::of`] for an export of document `uid` to `path` that is written at once.
pub(super) fn for_export(app: &mut VectorcraftApp, uid: Option<u64>, path: &str) -> Result<OwnTarget, String> {
    let Some(uid) = uid else { return Ok(OwnTarget::default()) };
    before_write_at_once(app, uid, path, false);
    OwnTarget::of(app, uid, path, false)
}

/// Notes the versions at `files`, which the person just agreed to replace, of those that are the own file of an
/// open document. A file agreed to before keeps the version it had then.
pub(crate) fn note_approved(app: &mut VectorcraftApp, files: &[String]) {
    let own = |st: &vectorcraft_engine::DocState| st.own_file().filter(|own| files.iter().any(|file| own.is_at(file)));
    for own in app.session.documents().iter().filter_map(own).collect::<Vec<_>>() {
        app.saves.approved_own.retain(|approved| approved.path() != own.path());
        app.saves.approved_own.extend(OwnFile::now(own.path()));
    }
}

/// Whether an export of document `uid` to `path` can write the document's own file: the one at `path` or,
/// when it writes `several` files, one beside it whose name starts as `path` does.
pub(super) fn export_may_replace(app: &VectorcraftApp, uid: u64, path: &str, several: bool) -> bool {
    let stem = std::path::Path::new(path).with_extension("");
    app.session
        .documents()
        .iter()
        .filter(|st| st.uid == uid)
        .filter_map(|st| st.own_file())
        .any(|own| own.is_at(path) || several && own.path().starts_with(&*stem.to_string_lossy()))
}

/// Before an export of document `uid` to `path`, or to `several` files named after it, that does not go
/// behind the writes in the background: waits for them as [`before_engine_command`] does when it can
/// write the document's own file.
pub(super) fn before_write_at_once(app: &mut VectorcraftApp, uid: u64, path: &str, several: bool) {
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
/// and exports of the document in the background, one of which may have written it. The document in
/// front stays there.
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
        let refused = |app: &mut VectorcraftApp| crate::file_asks::as_automated(app, true, |app| OwnTarget::of(app, uid, &own, false).is_err());
        assert!(!refused(&mut app), "the app's own version");
        std::fs::write(&own, "another program's version").unwrap();
        assert!(refused(&mut app), "nobody agreed");
        note_approved(&mut app, std::slice::from_ref(&own));
        assert!(refused(&mut app), "the answer was for another export");
        app.saves.replace_files_ok.push(own.clone());
        assert!(!refused(&mut app), "the approved version");
        std::fs::write(&own, "a later version").unwrap();
        note_approved(&mut app, &[other]);
        assert!(refused(&mut app), "a version after the answer");
    }
}
