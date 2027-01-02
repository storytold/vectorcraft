//! Files that hold something else than the drawing: swatches and other libraries, presets, settings,
//! variables, metadata, reports and single pictures. A command that writes one to a path from its
//! params uses [`write_data_file`], which keeps the files of the open documents.

use super::{LossySource, losses_summary, write_file};
use crate::Session;
use crate::cmd::{Result, bad};

/// Writes the data files of a command. It holds the files of the open documents, so a command can
/// write while it changes another part of the session.
pub(crate) struct DataFiles<'a> {
    cmd: &'a str,
    /// The files that must stay, for each open document that has some.
    kept: Vec<LossySource>,
}

impl<'a> DataFiles<'a> {
    /// The writer of the command `cmd` in `s`.
    pub(crate) fn of(s: &Session, cmd: &'a str) -> Self {
        Self { cmd, kept: kept_files(s) }
    }

    /// The command that writes.
    pub(crate) fn cmd(&self) -> &'a str {
        self.cmd
    }

    /// Writes `bytes` to `path` unless that replaces the file of an open document ([`refusal`]). A
    /// path that the file access in force does not let the command write gets that refusal.
    pub(crate) fn write(&self, path: &str, bytes: &[u8]) -> Result<()> {
        if let Some(refusal) = refusal(&self.kept, path) {
            #[cfg(not(target_arch = "wasm32"))]
            super::may_write(path)?;
            return Err(bad(self.cmd, refusal));
        }
        write_file(path, bytes)
    }
}

/// Writes a data file of the command `cmd` to `path`, a path from its params, unless that replaces
/// the file of an open document.
pub(crate) fn write_data_file(s: &Session, path: &str, bytes: &[u8], cmd: &str) -> Result<()> {
    DataFiles::of(s, cmd).write(path, bytes)
}

/// Refuses `path` for a data file that the app writes itself when that replaces the file of a document
/// open in `s`: a link to it, or a file that reading into the document left something out of. A refused
/// path that the file access in force does not let the app write gets the refusal of the access. The
/// writer checks the access of every other path.
pub fn check_data_file(s: &Session, path: &str) -> std::result::Result<(), String> {
    let Some(refusal) = refusal(&kept_files(s), path) else { return Ok(()) };
    #[cfg(not(target_arch = "wasm32"))]
    super::may_write(path).map_err(|e| e.to_string())?;
    Err(refusal)
}

fn kept_files(s: &Session) -> Vec<LossySource> {
    s.documents().iter().filter_map(LossySource::for_data_file).collect()
}

/// Why a data file may not be written to `path`: it is another name of the file of one of the `kept`
/// documents, such as a link to it, or a file that reading into one left something out of. A
/// document's own path may be written, as an export may write it.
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
