//! What `vectorcraft-engine` and the crates split from it share: the engine's error type, the panic
//! guard, the description of a file format, and the limits both use. `vectorcraft-engine` re-exports
//! them under its own name.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod error;
mod format;
pub mod guard;

pub use error::{EngineError, READ_ONLY_LOCATION, Result, SCRIPT_BUSY};
pub use format::{DOC_EXTS, DOCX_EXTS, Format, FormatOption, RTF_EXTS, TEXT_EXTS, extension, file_name};

/// Most artboards a new document can have.
pub const MAX_ARTBOARDS: u32 = 1000;

/// The error of command `cmd` for params it can't use.
pub fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}
