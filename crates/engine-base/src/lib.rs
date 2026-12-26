//! What `vectorcraft-engine` and the crates split from it share: the engine's error type, the panic
//! guard, the readers of a command's params, and the limits both use. `vectorcraft-engine` re-exports
//! them under its own name.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod error;
pub mod guard;
pub mod params;

pub use error::{EngineError, READ_ONLY_LOCATION, Result, SCRIPT_BUSY};

/// Most artboards a new document can have.
pub const MAX_ARTBOARDS: u32 = 1000;

/// The error of command `cmd` for params it can't use.
pub fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}
