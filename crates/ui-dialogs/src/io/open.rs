//! What the dialogs and panels of this crate use of the app's `io::open`.

use crate::VectorcraftApp;
use serde_json::Value;

/// What the status bar calls the presets of an export presets file.
pub const EXPORT_PRESETS: &str = "export presets";

/// Run presets command `import` with `p` (the file) and say in the status bar which presets
/// (`what`) it added → its result.
pub(crate) fn import_presets(app: &mut VectorcraftApp, import: &str, what: &str, p: Value) -> Result<Value, String> {
    app.io_open_import_presets(import, what, p)
}
