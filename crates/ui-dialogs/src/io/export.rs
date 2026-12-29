//! What the dialogs and panels of this crate use of the app's `io::export`.

use crate::VectorcraftApp;
use serde_json::Value;

/// `path` with `/` between its names. Only Windows writes `\` between them: on other systems it is a
/// character of a name.
pub(crate) fn with_slashes(path: String) -> String {
    if cfg!(windows) { path.replace('\\', "/") } else { path }
}

/// `path` as an absolute `file://` URL for the system opener (bytes other than letters, digits and
/// `/-._~:` percent-encoded).
pub fn file_url(path: &str) -> String {
    let abs = with_slashes(std::path::absolute(path).map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned()));
    let mut url = String::from(if abs.starts_with('/') { "file://" } else { "file:///" });
    for b in abs.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            url.push(char::from(b));
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

/// The picture half of an asset export: the command that writes it (`assets.export` or `document.exportForScreens`)
/// and its params.
pub type PictureExport = (&'static str, Value);

/// Export for Screens' export of 3D assets alone into a folder (`params` of `assets.export3D`, with `openLocation`). Once
/// the files are written, after the exports and saves started before it, the document remembers the folder and Open Location.
pub(crate) fn export_screen_meshes(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    app.io_export_export_screen_meshes(params)
}

/// [`save_command_output`] with the file name `name` suggested.
pub(crate) fn save_command_output_named(
    app: &mut VectorcraftApp,
    id: &str,
    name: &str,
    params: Value,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    app.save_command_output_named_then(id, name, params, Box::new(then))
}
