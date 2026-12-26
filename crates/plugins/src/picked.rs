//! The files a person picks for one run of a plug-in, which the run reads with the host import
//! `vc_file_read` ([`crate::host::IMPORTS`]).
//!
//! The host opens the files and checks them; this module only holds the open files. A run is given
//! each file's handle, name and size, never where the file is. A handle is a number that means
//! something in that run alone: it names one of the files picked for the run, and it stops working
//! when the run ends or when the plug-in is removed or replaced while the run goes on. The files are
//! open for reading only, and a run reads at most [`MAX_FILE_BYTES`] of them.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::manifest::ParamSpec;
use crate::{Error, Manifest, Plugin, Result, permissions};

/// Most files one run is given.
pub const MAX_FILES: usize = 32;

/// Most bytes one `vc_file_read` call reads. A longer file is read in parts.
pub const MAX_FILE_READ: usize = 16 << 20;

/// Most bytes one run reads from its files, all together.
pub const MAX_FILE_BYTES: usize = 64 << 20;

/// Longest file name a run is given, in characters.
pub const MAX_FILE_NAME: usize = 255;

/// Bytes read between two checks of Cancel and the run's deadline.
pub(crate) const FILE_SLICE: usize = 1 << 20;

/// The name a run and the plug-in's dialog show for a file: `raw` without its control,
/// bidirectional formatting and line separator characters, at most [`MAX_FILE_NAME`] characters,
/// and `file` when nothing is left.
pub fn shown_name(raw: &str) -> String {
    let name: String = raw.chars().filter(|c| !c.is_control() && !permissions::is_bidi_or_separator(*c)).take(MAX_FILE_NAME).collect();
    if name.trim().is_empty() { "file".to_string() } else { name }
}

/// One file a person picked, open for reading.
pub struct PickedFile {
    name: String,
    size: u64,
    file: Mutex<File>,
}

impl PickedFile {
    /// The open `file`, shown as `name` ([`shown_name`]). Its size is the one it has now: a run
    /// reads nothing that is added to the file later.
    pub fn new(name: &str, file: File) -> std::io::Result<Self> {
        let size = file.metadata()?.len();
        Ok(PickedFile { name: shown_name(name), size, file: Mutex::new(file) })
    }

    /// The name the plug-in is given.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its size in bytes when it was picked.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Fills `out` with the bytes from `offset` on. Fewer bytes there than `out` holds is an error.
    pub(crate) fn read_at(&self, offset: u64, out: &mut [u8]) -> std::io::Result<()> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(out)
    }
}

/// The files a person picked for one run of one installed plug-in, by parameter.
pub struct PickedFiles {
    /// The installation of the plug-in they were picked for ([`Plugin::serial`]).
    serial: u64,
    /// Each file with the name of its parameter. A file's handle is its place here, counted from 1.
    files: Vec<(String, Arc<PickedFile>)>,
}

impl PickedFiles {
    /// The files picked for a run of `plugin` whose dialog shows `manifest`'s parameters (a
    /// command's come from [`Manifest::for_command`]), each with the name of its parameter. A name
    /// that is not a `file` parameter, and more files than the parameter holds, are errors.
    pub fn new(plugin: &Plugin, manifest: &Manifest, files: Vec<(String, Arc<PickedFile>)>) -> Result<Self> {
        if files.len() > MAX_FILES {
            return Err(Error::Limit(format!("picked files (at most {MAX_FILES} per run)")));
        }
        for (key, _) in &files {
            let max = manifest.params.iter().find(|(k, _)| k == key).and_then(|(_, p)| match p.spec {
                ParamSpec::File { max_files, .. } => Some(max_files),
                _ => None,
            });
            let Some(max) = max else { return Err(Error::Params(format!("`{key}` is not a file parameter"))) };
            if files.iter().filter(|(k, _)| k == key).count() > max {
                return Err(Error::Params(format!("`{key}` holds at most {max} files")));
            }
        }
        Ok(PickedFiles { serial: plugin.serial(), files })
    }

    /// The installation of the plug-in they were picked for ([`Plugin::serial`]).
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// What the run is given for parameter `key`: `[{"handle", "name", "size"}]`.
    pub fn param(&self, key: &str) -> Value {
        let given = self.files.iter().zip(1i32..).filter(|((k, _), _)| k == key);
        Value::Array(given.map(|((_, f), handle)| json!({"handle": handle, "name": f.name, "size": f.size})).collect())
    }

    /// The file with handle `handle`.
    pub(crate) fn get(&self, handle: i32) -> Option<&PickedFile> {
        let at = usize::try_from(handle).ok()?.checked_sub(1)?;
        self.files.get(at).map(|(_, f)| f.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name can't hide its end or run into the text around it, and always says something.
    #[test]
    fn a_shown_name_has_no_hidden_characters_and_is_capped() {
        assert_eq!(shown_name("art\u{202E}gvs.\u{0007}exe\n"), "artgvs.exe");
        assert_eq!(shown_name("Größe 1.svg"), "Größe 1.svg");
        assert_eq!(shown_name("\u{2067}\u{2028} "), "file");
        assert_eq!(shown_name(&"é".repeat(MAX_FILE_NAME + 9)).chars().count(), MAX_FILE_NAME);
    }
}
