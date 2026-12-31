//! Writes over the document's own file that nobody can be asked about: a save or an export that
//! automation wants leaves a version that another program wrote as it is ([`OwnFile::check`]).

use craft::platform::watch::content_digest;

use super::fileio::{OwnFile, OwnFileCell, SaveMode, one_file};
use super::{VectorcraftApp, Writer};
use crate::background::SharedStreamFn;

/// A document's own file, for a write that may replace it.
#[derive(Clone, Default)]
pub(super) struct OwnTarget {
    /// The version that the app last read or wrote, shared with the document and its other writes.
    file: OwnFileCell,
    /// Automation asked for the write and nobody answered a question about the file, so a changed one is
    /// not replaced.
    unasked: bool,
    /// The paths that led to the file, and the version it had there ([`Self::reaching`]).
    reached: Vec<Reached>,
}

/// A path that led to a document's own file, and the version the document knows of that file.
pub(super) type Reached = (String, OwnFile);

impl OwnTarget {
    /// A target that compares `file`, as for a write that automation asked for.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn unasked_for_test(file: OwnFile) -> Self {
        let target = Self { unasked: true, ..Self::default() };
        target.file.set(Some(file));
        target
    }

    /// The file of document `uid`, for a write to `path` that starts now. An error when `path` is that
    /// file and must not be replaced. `answered`: the changed file was asked about before.
    pub(super) fn of(app: &VectorcraftApp, uid: u64, path: &str, answered: bool) -> Result<Self, String> {
        let target = Self::unchecked(app, uid, path, answered);
        target.check(path).map_err(|e| e.to_string())?;
        Ok(target)
    }

    /// [`Self::of`] without the comparison.
    fn unchecked(app: &VectorcraftApp, uid: u64, path: &str, answered: bool) -> Self {
        let target = Self::of_document(app, uid, answered);
        // A write of the document still in progress may put the app's own file at `path` first.
        if app.background.writes_for(uid) { target } else { target.reaching(path) }
    }

    /// The file of document `uid`, with no path that led to it.
    fn of_document(app: &VectorcraftApp, uid: u64, answered: bool) -> Self {
        let file = app.session.documents().iter().find(|st| st.uid == uid).map(|st| st.own_file_cell()).unwrap_or_default();
        Self { file, unasked: !answered && app.automation_asked(), reached: Vec::new() }
    }

    /// The target for a write to `path` that is encoded next: when `path` leads to the document's file now,
    /// [`Self::check`] compares the file there with that version also when `path` leads to another file by
    /// then.
    pub(super) fn reaching(&self, path: &str) -> Self {
        let mut target = self.clone();
        if self.unasked
            && let Some(file) = self.file_at(path)
        {
            target.reached.retain(|(reached, _)| reached != path);
            target.reached.push((path.to_string(), file));
        }
        target
    }

    /// [`Self::reaching`] for each link to the document's file in the folders of `paths`: for an export whose
    /// files there get their names only once they are encoded.
    pub(super) fn reaching_beside<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut target = self.clone();
        if let Some(file) = self.file.get().filter(|_| self.unasked) {
            let links = file.links_beside(paths);
            target.reached.retain(|(reached, _)| !links.contains(reached));
            target.reached.extend(links.into_iter().map(|link| (link, file.clone())));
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
        self.replaceable(path).map_or(Ok(()), |file| file.check_at(path))
    }

    /// Whether [`Self::check`] compares the file at `path`.
    pub(super) fn guards(&self, path: &str) -> bool {
        self.replaceable(path).is_some()
    }

    /// The version that a write to `path` may replace. `None` when it may replace any file there.
    fn replaceable(&self, path: &str) -> Option<OwnFile> {
        if !self.unasked {
            return None;
        }
        let reached = || self.reached.iter().find(|(reached, _)| one_file(reached, path)).map(|(_, file)| file.clone());
        self.file_at(path).or_else(reached)
    }

    /// Writes `bytes` to the file at `path` after [`Self::check`], with `write`. A file that is compared is
    /// written with `stream` when the host has it, and compared again once its bytes are staged.
    pub(super) fn write_bytes(&self, path: &str, bytes: &[u8], stream: Option<&SharedStreamFn>, write: Writer) -> Result<(), String> {
        let target = self.reaching(path);
        target.check(path).map_err(|e| e.to_string())?;
        let written = match stream.filter(|_| target.guards(path)) {
            Some(stream) => {
                let mut refusal = None;
                let written = stream(path, &mut |w| {
                    w.write_all(bytes)?;
                    w.flush()?;
                    target.check(path).map_err(|e| {
                        let e = e.to_string();
                        refusal = Some(e.clone());
                        std::io::Error::other(e)
                    })
                });
                refusal.map_or(written, Err).inspect(|()| super::fileio::settle_new(path))
            }
            None => write(path, bytes),
        };
        self.written_after(path, written.is_ok(), || Some(content_digest(bytes)));
        written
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

    /// Notes that bytes with the SHA-256 `digest` were written to the file at `path`.
    pub(super) fn written(&self, path: &str, digest: impl FnOnce() -> Option<[u8; 32]>) {
        if let Some(file) = self.file_at(path)
            && let Some(digest) = digest()
        {
            self.file.set(OwnFile::just_written(file.path(), digest));
        }
    }

    /// Records a successful write or verifies the file after a writer reports an error.
    pub(super) fn written_after(&self, path: &str, success: bool, digest: impl FnOnce() -> Option<[u8; 32]>) {
        self.written(path, || digest().filter(|digest| success || holds(path, *digest)));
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
    OwnTarget::unchecked(app, uid, path, false).reached.pop()
}

/// The active document's own file, before an export is encoded that writes at once into the folders of `paths`
/// ([`OwnTarget::reaching_beside`]) and to those paths themselves. For automation it waits for the document's writes in the background.
#[cfg_attr(target_arch = "wasm32", expect(clippy::needless_pass_by_ref_mut, reason = "the web writes no files in the background"))]
pub(super) fn before_files(app: &mut VectorcraftApp, paths: &[String]) -> OwnTarget {
    let Some(uid) = app.session.active().map(|st| st.uid) else { return OwnTarget::default() };
    #[cfg(not(target_arch = "wasm32"))]
    if app.automation_asked() && app.background.writes_for(uid) {
        super::background::wait_for_files_of(app, uid);
        super::background::bring_to_front(app, uid);
    }
    let target = OwnTarget::of_document(app, uid, false).reaching_beside(paths.iter().map(String::as_str));
    paths.iter().fold(target, |target, path| target.reaching(path))
}

/// [`OwnTarget::of`] for an export of document `uid` to `path` that is written at once. `reached` comes
/// from [`before_export`]: a file that another program put at `path` during the encoding is not replaced.
pub(super) fn for_export(app: &mut VectorcraftApp, uid: Option<u64>, path: &str, reached: Option<&Reached>) -> Result<OwnTarget, String> {
    let Some(uid) = uid else { return Ok(OwnTarget::default()) };
    wait_for_own_write(app, uid);
    let mut target = OwnTarget::unchecked(app, uid, path, false);
    if target.reached.is_empty() {
        target.reached.extend(reached.cloned());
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
/// and exports of the document in the background, one of which may have written it.
#[cfg_attr(target_arch = "wasm32", expect(clippy::needless_pass_by_ref_mut, reason = "the web writes no files in the background"))]
pub(crate) fn wait_for_own_write(app: &mut VectorcraftApp, uid: u64) {
    // The comparison can read the whole file.
    if app.background.writes_for(uid) && app.session.documents().iter().any(|st| st.uid == uid && st.own_file().is_some_and(|file| file.changed())) {
        #[cfg(not(target_arch = "wasm32"))]
        super::background::wait_for_files_of(app, uid);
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
