/// Held by the tests that set the Additional Plug-ins Folder preference or run `plugin.reload`:
/// the folder last loaded and its report are kept for the whole process, so another test loading
/// its own folder between two steps would change what the next step loads or lists.
pub static PREFS_FOLDER: std::sync::Mutex<()> = std::sync::Mutex::new(());
