//! What the dialogs and panels of this crate use of the app's `io`.

pub mod export;
pub mod open;
pub mod save;

pub use crate::io::export::file_url;
pub(crate) use crate::io::export::save_command_output_named;
pub use crate::io::open::EXPORT_PRESETS;
pub(crate) use crate::io::open::import_presets;
pub(crate) use crate::io::save::is_web;

/// Suggested application settings export name, using the local calendar date on desktop
/// and UTC in the browser. An explicitly chosen path still takes precedence.
pub fn dated_settings_filename(stem: &str, extension: &str) -> String {
    #[cfg(not(target_arch = "wasm32"))]
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    #[cfg(target_arch = "wasm32")]
    let date = {
        let secs = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let [year, month, day, ..] = vectorcraft_doc::metadata::civil(i64::try_from(secs).unwrap_or(i64::MAX));
        format!("{year:04}-{month:02}-{day:02}")
    };
    format!("{stem} {date}.{extension}")
}
