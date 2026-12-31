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
}

impl OwnTarget {
    /// The file of document `uid`, for a write to `path` that starts now. An error when `path` is that
    /// file and must not be replaced. `answered`: the changed file was asked about before.
    pub(super) fn of(app: &VectorcraftApp, uid: u64, path: &str, answered: bool) -> Result<Self, String> {
        let file = app.session.documents().iter().find(|st| st.uid == uid).map(|st| st.own_file_cell()).unwrap_or_default();
        let target = Self { file, unasked: !answered && app.automation_asked() };
        target.check(path).map_err(|e| e.to_string())?;
        Ok(target)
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
        if !self.unasked {
            return Ok(());
        }
        self.file_at(path).map_or(Ok(()), |file| file.check())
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
        let (out, placed) = fileio::comparing_own_file(self.file_at(path).filter(|_| self.unasked), write);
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
    wait_for_own_write(app, uid);
    OwnTarget::of(app, uid, path, false)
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
