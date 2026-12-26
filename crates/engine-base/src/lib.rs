//! What `vectorcraft-engine` and the crates split from it share: the engine's error type, the panic
//! guard, and the limits both use. `vectorcraft-engine` re-exports them under its own name.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod error;
pub mod guard;

pub use error::{EngineError, READ_ONLY_LOCATION, Result, SCRIPT_BUSY};

/// The error of command `cmd` for params it can't use.
pub fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}

/// The string `p` gives for `key`, or `None` for a value of another type or none.
pub fn str_param<'a>(p: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(serde_json::Value::as_str)
}

/// Most artboards a new document can have.
pub const MAX_ARTBOARDS: u32 = 1000;
