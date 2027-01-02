//! Files that hold something else than the drawing: swatches and other libraries, presets, settings,
//! variables, metadata, reports and single pictures. A command that writes one to a path from its
//! params uses [`write_data_file`], which keeps the files of the open documents.

use super::{LossySource, OwnFile, OwnFileCell, comparing_own_file, losses_summary, write_file};
use crate::cmd::{Result, bad};
use crate::{DocState, EngineError, Session};

/// The own files of the open documents, for a command that writes another kind of file to a path from its
/// params. The documents share the versions they know of their files with it, so a command can write
/// while it changes another part of the session.
#[derive(Default)]
pub(crate) struct OwnFiles(Vec<OwnFileCell>);

impl OwnFiles {
    /// The own files of the documents open in `s`.
    pub(crate) fn of(s: &Session) -> Self {
        Self(s.documents().iter().filter(|st| st.own_file().is_some()).map(DocState::own_file_cell).collect())
    }

    /// The documents whose own file `path` leads to, each with the version it knows.
    fn at(&self, path: &str) -> Vec<(&OwnFileCell, OwnFile)> {
        self.0.iter().filter_map(|cell| Some((cell, cell.get().filter(|file| file.is_at(path))?))).collect()
    }

    /// Refuses `path` when it leads to the own file of an open document and another program changed that file since
    /// the app read or wrote it: no document knows the version that is there.
    pub(crate) fn check(&self, path: &str) -> Result<()> {
        let own = self.at(path);
        if own.is_empty() || own.iter().any(|(_, file)| file.check_at(path).is_ok()) { Ok(()) } else { Err(EngineError::ChangedOnDisk) }
    }

    /// Runs `write`, which writes the file at `path`. When `path` leads to the own file of an open document, the
    /// writers of this module compare that file just before they replace it, and refuse when another
    /// program changed it since the app read or wrote it ([`comparing_own_file`]). Every document whose own file
    /// `path` leads to after the write then knows the version written, so its next save replaces it, and
    /// [`Session::take_data_files`] lists that version for a frontend that watches the file. A document
    /// whose file was another hard link to the replaced one keeps the version it knows: the write leaves that
    /// file as it is.
    pub(crate) fn replacing<T>(&self, path: &str, write: impl FnOnce() -> T) -> T {
        let own = self.at(path);
        // Documents can share a file, and one of them can have written it since another one read it.
        let known = if own.len() > 1 { own.iter().position(|(_, file)| file.check_at(path).is_ok()) } else { None };
        let Some((_, file)) = own.get(known.unwrap_or(0)) else { return write() };
        // Compared as the file at `path`, the version written comes back whichever document the file is from.
        let (out, written) = comparing_own_file(Some(file.named(path)), path, write);
        if let Some(written) = written {
            for (cell, file) in own.iter().filter(|(_, file)| file.is_at(path)) {
                cell.set_data_file(written.named(file.path()));
            }
        }
        out
    }
}

/// Writes the data files of a command. It holds the files of the open documents, so a command can
/// write while it changes another part of the session.
pub(crate) struct DataFiles<'a> {
    cmd: &'a str,
    /// The files that must stay, for each open document that has some.
    kept: Vec<LossySource>,
    own: OwnFiles,
}

impl<'a> DataFiles<'a> {
    /// The writer of the command `cmd` in `s`.
    pub(crate) fn of(s: &Session, cmd: &'a str) -> Self {
        Self { cmd, kept: kept_files(s), own: OwnFiles::of(s) }
    }

    /// The command that writes.
    pub(crate) fn cmd(&self) -> &'a str {
        self.cmd
    }

    /// Writes `bytes` to `path` unless that replaces the file of an open document ([`refusal`]), or a version
    /// of it that another program wrote ([`OwnFiles::replacing`]). A path that the file access in force does
    /// not let the command write gets that refusal.
    pub(crate) fn write(&self, path: &str, bytes: &[u8]) -> Result<()> {
        if let Some(refusal) = refusal(&self.kept, path) {
            #[cfg(not(target_arch = "wasm32"))]
            super::may_write(path)?;
            return Err(bad(self.cmd, refusal));
        }
        self.own.replacing(path, || write_file(path, bytes))
    }
}

/// Writes a data file of the command `cmd` to `path`, a path from its params, unless that replaces
/// the file of an open document.
pub(crate) fn write_data_file(s: &Session, path: &str, bytes: &[u8], cmd: &str) -> Result<()> {
    DataFiles::of(s, cmd).write(path, bytes)
}

/// Runs `write`, the app's own writer of a data file to `path`, unless that replaces the file of a
/// document open in `s`: a link to it, a file that reading into the document left something out of, or a
/// version of its file that another program wrote since the app read or wrote it. A refused path that the file
/// access in force does not let the app write gets the refusal of the access. The writer checks the access of
/// every other path. With a writer of this module the document then knows the version written.
pub fn write_data_file_with(s: &Session, path: &str, write: impl FnOnce() -> std::result::Result<(), String>) -> std::result::Result<(), String> {
    if let Some(refusal) = refusal(&kept_files(s), path) {
        #[cfg(not(target_arch = "wasm32"))]
        super::may_write(path).map_err(|e| e.to_string())?;
        return Err(refusal);
    }
    let own = OwnFiles::of(s);
    // The writer of an app can be one that does not compare the file itself.
    own.check(path).map_err(|e| e.to_string())?;
    own.replacing(path, write)
}

fn kept_files(s: &Session) -> Vec<LossySource> {
    s.documents().iter().filter_map(LossySource::for_data_file).collect()
}

/// Why a data file may not be written to `path`: it is another name of the file of one of the `kept`
/// documents, such as a link to it, or a file that reading into one left something out of. A
/// document's own path may be written, as an export may write it, unless another program changed the file
/// ([`OwnFiles`]).
fn refusal(kept: &[LossySource], path: &str) -> Option<String> {
    kept.iter().find_map(|source| {
        if let Some(losses) = source.losses(path) {
            let what = losses_summary(losses);
            return Some(format!(
                "{path} is a file that an open document was read from, and reading it left things out ({what}): writing over it would lose them for good. Write another file instead"
            ));
        }
        let replaces = source.check_drawing(path).is_err();
        replaces
            .then(|| format!("{path} leads to the file of an open document, and writing it would replace the drawing. Write another file instead"))
    })
}
