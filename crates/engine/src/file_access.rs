//! The folders automation may read and write, as [`vectorcraft_engine_base::file_access`] holds
//! them, and which of a command's params name a file.

use std::path::{Path, PathBuf};

#[cfg(unix)]
pub(crate) use vectorcraft_engine_base::file_access::check_write_real;
pub use vectorcraft_engine_base::file_access::{
    Access, AutomationRoots, ScopeHandle, check_read, check_write, confine, confine_process, current, unconfined, written_elsewhere,
};
pub(crate) use vectorcraft_engine_base::file_access::{
    LinkedFiles, ScriptGate, app_folder_read, check_write_unrecorded, finish_recording_writes, in_script_command, is_device_name, resolve,
    start_recording_writes, with_script_gate, with_write_guard,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use vectorcraft_engine_base::file_access::{
    WriteGuard, WriteRecord, check_write_unguarded, forget_overwritten, is_writing_again, note_contents, note_written, same_folder, same_path,
    with_write_record, with_written_contents, writes_checked, writing_again, wrote_contents,
};
#[cfg(any(unix, windows))]
pub(crate) use vectorcraft_engine_base::file_access::{check_read_real, check_read_unnamed};

#[cfg(test)]
pub(crate) use vectorcraft_engine_base::file_access::{ScriptScope, script_probes, take_lookups};

/// The real path of the file at `path`, its links followed, for [`check_read_opened`] of the bytes
/// read from it: on Windows it keeps the `\\?\` prefix, as the roots it is compared with do. `None`
/// when the caller may not read `path` or the system doesn't give a real path.
pub fn real_path(path: &str) -> Option<PathBuf> {
    check_read(path).ok()?;
    std::fs::canonicalize(path).ok()
}

/// May the caller have what was read from the file whose real path was `real` when it was read? What
/// is at the path it was read by now doesn't matter. A file whose real path isn't known (`None`) is
/// refused wherever reads are checked. A refusal names the file by its file name.
pub fn check_read_opened(real: Option<&Path>) -> Result<(), String> {
    #[cfg(any(unix, windows))]
    return match real {
        Some(real) => check_read_real(real).map_err(|e| crate::cmd::fileio::naming_refused(crate::EngineError::Other(e), real).to_string()),
        None => check_read_unnamed(),
    };
    #[cfg(not(any(unix, windows)))]
    {
        let _ = real;
        Ok(())
    }
}

/// Does a command param named `key` hold a file or folder path in a command that gives it no other
/// meaning ([`crate::cmd::key_location`]: `path`, `file`, `diffPath`, `destinationFolder` and the
/// like)? [`crate::cmd::ParamsPlace`] tells what it holds in a given command.
pub fn is_path_key(key: &str) -> bool {
    crate::cmd::key_location(key).is_some()
}
