//! What `vectorcraft-engine` and the crates split from it share: the engine's error type, the panic
//! guard, the readers of a command's params, the description of a file format, the folders automation
//! may read and write, and the limits both use. `vectorcraft-engine` re-exports them under its own name.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod error;
pub mod file_access;
mod format;
pub mod guard;
mod locked_file;
pub mod params;
pub mod paths;

pub use error::{EngineError, READ_ONLY_LOCATION, Result, SCRIPT_BUSY};
pub use format::{DOC_EXTS, DOCX_EXTS, Format, FormatOption, RTF_EXTS, TEXT_EXTS, extension, file_name};
pub use locked_file::LockedFile;

/// Most artboards a new document can have.
pub const MAX_ARTBOARDS: u32 = 1000;

/// The error of command `cmd` for params it can't use.
pub fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}
