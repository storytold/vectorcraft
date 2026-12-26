//! What `vectorcraft-engine` and the crates split from it share: the engine's error type, the panic
//! guard, the folders automation may read and write, and the limits both use. `vectorcraft-engine`
//! re-exports them under its own name.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod error;
pub mod file_access;
pub mod guard;
mod locked_file;
pub mod paths;

pub use error::{EngineError, READ_ONLY_LOCATION, Result, SCRIPT_BUSY};
pub use locked_file::LockedFile;

/// Most artboards a new document can have.
pub const MAX_ARTBOARDS: u32 = 1000;
