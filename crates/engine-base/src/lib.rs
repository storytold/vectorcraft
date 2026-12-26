//! What `vectorcraft-engine` and the crates split from it share: the engine's error type.
//! `vectorcraft-engine` re-exports it under its own name.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod error;

pub use error::{EngineError, READ_ONLY_LOCATION, Result, SCRIPT_BUSY};
