//! What `vectorcraft-engine` and the crates split from it share: the engine's error type, the panic
//! guard, the readers of a command's params, the description of a file format, the folders automation
//! may read and write, the command lines a person copies, and the limits both use. `vectorcraft-engine`
//! re-exports them under its own name.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod error;
pub mod file_access;
mod format;
pub mod guard;
mod locked_file;
pub mod params;
pub mod paths;
pub mod session_files;
pub mod shell;

pub use error::{CHANGED_ON_DISK, EngineError, READ_ONLY_LOCATION, Result, SCRIPT_BUSY};
pub use format::{DOC_EXTS, DOCX_EXTS, Format, FormatOption, RTF_EXTS, TEXT_EXTS, extension, file_name};
pub use locked_file::LockedFile;

/// The error of command `cmd` for params it can't use.
pub fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}

/// The string `p` gives for `key`, or `None` for a value of another type or none.
pub fn str_param<'a>(p: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(serde_json::Value::as_str)
}

/// `bytes` as lower-case hexadecimal digits, two for each byte.
pub fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut digits = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(digits, "{b:02x}");
    }
    digits
}

/// Most artboards a new document can have.
pub const MAX_ARTBOARDS: u32 = 1000;

#[cfg(test)]
mod tests {
    #[test]
    fn hexadecimal_digits_keep_their_leading_zeros() {
        assert_eq!(super::to_hex(&[0, 7, 0x0a, 0x10, 0xff]), "00070a10ff");
        assert_eq!(super::to_hex(&[]), "");
    }
}
