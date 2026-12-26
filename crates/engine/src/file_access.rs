//! The folders automation may read and write, as [`vectorcraft_engine_base::file_access`] holds
//! them, and which of a command's params name a file.

pub use vectorcraft_engine_base::file_access::{
    Access, AutomationRoots, ScopeHandle, check_read, check_write, confine, confine_process, current, unconfined, written_elsewhere,
};
pub(crate) use vectorcraft_engine_base::file_access::{
    LinkedFiles, ScriptGate, WriteGuard, WriteRecord, app_folder_read, check_read_real, check_read_unnamed, check_write_real, check_write_unguarded,
    check_write_unrecorded, finish_recording_writes, forget_overwritten, in_script_command, is_device_name, is_writing_again, note_contents,
    note_written, resolve, same_folder, same_path, start_recording_writes, with_script_gate, with_write_guard, with_write_record,
    with_written_contents, writes_checked, writing_again, wrote_contents,
};

#[cfg(test)]
pub(crate) use vectorcraft_engine_base::file_access::{ScriptScope, script_probes, take_lookups};

/// Does a command param named `key` hold a file or folder path in a command that gives it no other
/// meaning ([`crate::cmd::key_location`]: `path`, `file`, `diffPath`, `destinationFolder` and the
/// like)? [`crate::cmd::ParamsPlace`] tells what it holds in a given command.
pub fn is_path_key(key: &str) -> bool {
    crate::cmd::key_location(key).is_some()
}
