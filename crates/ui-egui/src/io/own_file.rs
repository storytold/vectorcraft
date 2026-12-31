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
    /// A path that led to the file, and the version it had there ([`Self::reaching`]).
    reached: Option<Reached>,
}

/// A path that led to a document's own file, and the version the document knows of that file.
pub(super) type Reached = (String, OwnFile);

impl OwnTarget {
    /// The file of document `uid`, for a write to `path` that starts now. An error when `path` is that
    /// file and must not be replaced. `answered`: the changed file was asked about before.
    pub(super) fn of(app: &VectorcraftApp, uid: u64, path: &str, answered: bool) -> Result<Self, String> {
        let target = Self::unchecked(app, uid, path, answered);
        target.check(path).map_err(|e| e.to_string())?;
        Ok(target)
    }

    /// [`Self::of`] without the comparison.
    fn unchecked(app: &VectorcraftApp, uid: u64, path: &str, answered: bool) -> Self {
        let file = app.session.documents().iter().find(|st| st.uid == uid).map(|st| st.own_file_cell()).unwrap_or_default();
        let target = Self { file, unasked: !answered && app.automation_asked(), reached: None };
        // A write of the document still in progress may put the app's own file at `path` first.
        if app.background.writes_for(uid) { target } else { target.reaching(path) }
    }

    /// The target for a write to `path` that is encoded next: when `path` leads to the document's file now,
    /// [`Self::check`] compares the file there with that version also when `path` leads to another file by
    /// then.
    pub(super) fn reaching(&self, path: &str) -> Self {
        let mut target = self.clone();
        if self.unasked
            && let Some(file) = self.file_at(path)
        {
            target.reached = Some((path.to_string(), file));
        }
        target
    }

    fn file_at(&self, path: &str) -> Option<OwnFile> {
        self.file.get().filter(|file| file.is_at(path))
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
    /// earlier ([`Self::reaching`]), and nobody was asked about it.
    fn compared_at(&self, path: &str) -> Option<OwnFile> {
        let reached = || self.reached.as_ref().filter(|(reached, _)| reached == path).map(|(_, file)| file.clone());
        if self.unasked { self.file_at(path).or_else(reached) } else { None }
    }

    /// `fill`, which encodes into the file at `path`, with [`Self::check`] once it is encoded: that takes a
    /// while, and another program may have written the file meanwhile, or put another one at `path`.
    pub(super) fn checking_fill<'a>(
        &self,
        path: &'a str,
        fill: &'a mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>,
    ) -> impl FnMut(&mut dyn std::io::Write) -> std::io::Result<()> + 'a {
        let target = self.reaching(path);
        move |w| {
            fill(w)?;
            target.check(path).map_err(std::io::Error::other)
        }
    }

    /// Runs `write`, which writes the file at `path`, with [`Self::check`] once more just before the
    /// writer replaces the file: the bytes are flushed to the disk before that, which takes a while too.
    /// Notes the version that the writer put in place, also when it failed after that.
    pub(super) fn replacing<T>(&self, path: &str, write: impl FnOnce() -> T) -> T {
        let (out, placed) = fileio::comparing_own_file(self.compared_at(path), path, write);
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

/// What [`for_export`] needs to know before the export of document `uid` to a given `path` is encoded. When
/// `path` leads to the document's file, waits for the document's writes in the background, one of which
/// may write there.
#[cfg_attr(target_arch = "wasm32", expect(clippy::needless_pass_by_ref_mut, reason = "the web writes no files in the background"))]
pub(super) fn before_export(app: &mut VectorcraftApp, uid: Option<u64>, path: Option<&str>) -> Option<Reached> {
    let (uid, path) = uid.zip(path)?;
    #[cfg(not(target_arch = "wasm32"))]
    if app.automation_asked()
        && app.background.writes_for(uid)
        && app.session.documents().iter().any(|st| st.uid == uid && st.own_file_at(path).is_some())
    {
        super::background::wait_for_files_of(app, uid);
        // Queued work of another document can bring that one to the front.
        super::background::bring_to_front(app, uid);
    }
    OwnTarget::unchecked(app, uid, path, false).reached
}

/// [`OwnTarget::of`] for an export of document `uid` to `path` that is written at once. `reached` comes
/// from [`before_export`]: a file that another program put at `path` during the encoding is not replaced.
pub(super) fn for_export(app: &mut VectorcraftApp, uid: Option<u64>, path: &str, reached: Option<&Reached>) -> Result<OwnTarget, String> {
    let Some(uid) = uid else { return Ok(OwnTarget::default()) };
    wait_for_own_write(app, uid);
    let mut target = OwnTarget::unchecked(app, uid, path, false);
    if target.reached.is_none() {
        target.reached = reached.cloned();
    }
    target.check(path).map_err(|e| e.to_string())?;
    Ok(target)
}

/// Whether the engine command `id` can write the document's own file.
fn may_write_own_file(id: &str) -> bool {
    SaveMode::of(id).is_some() || id.starts_with("document.export") || matches!(id, "file.print" | "command.batch" | "action.batch" | "script.run")
}

/// Waits for the save of the active document that is still written in the background, before the
/// engine command `id` compares the document's file ([`wait_for_own_write`]).
pub(crate) fn before_engine_command(app: &mut VectorcraftApp, id: &str) {
    if may_write_own_file(id)
        && let Some(uid) = app.session.active().map(|st| st.uid)
    {
        wait_for_own_write(app, uid);
    }
}

/// When the file of document `uid` is another version than the document knows, waits for the saves
/// and exports of the document in the background, one of which may have written it. The document in front
/// is in front again afterwards, also when the queued work of another document asks something.
#[cfg_attr(target_arch = "wasm32", expect(clippy::needless_pass_by_ref_mut, reason = "the web writes no files in the background"))]
pub(crate) fn wait_for_own_write(app: &mut VectorcraftApp, uid: u64) {
    // The comparison can read the whole file.
    if app.background.writes_for(uid) && app.session.documents().iter().any(|st| st.uid == uid && st.own_file().is_some_and(|file| file.changed())) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let front = app.session.active().map(|st| st.uid);
            super::background::wait_for_files_of(app, uid);
            if let Some(front) = front {
                super::background::bring_to_front(app, front);
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use serde_json::json;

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
            let target = crate::file_asks::as_automated(&mut app, automated, |app| OwnTarget::of(app, uid, &path, false)).unwrap();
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
            assert!(for_export(app, Some(uid), &path, reached.as_ref()).is_ok(), "the second export is allowed");
        });
    }
}
