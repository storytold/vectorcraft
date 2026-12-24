//! The registry value that carries Preferences › File Handling › Show App Icon Instead of Artwork
//! in File Explorer (`explorerAppIcon`) from the desktop app to the thumbnail handler. The app
//! (`apps/vectorcraft/src/windows_explorer_icons.rs`, which compiles this file too) writes it, and
//! the handler, which can't read the app's preferences file, reads it on each request.

/// The key, under `HKEY_CURRENT_USER`.
pub const KEY: &str = "Software\\VectorCraft";
/// The `REG_DWORD` value's name.
pub const VALUE: &str = "ExplorerAppIcon";
/// The number the value holds while the preference is on; the app removes the value when it is
/// turned off.
pub const ON: u32 = 1;

/// Whether `value`, the number [`VALUE`] holds, turns the thumbnails off. `None` is a value that is
/// missing, has another type or can't be read. Only [`ON`] turns them off.
pub fn app_icon(value: Option<u32>) -> bool {
    value == Some(ON)
}
