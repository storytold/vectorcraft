//! What the dialogs and panels of this crate use of the app's `dialogs::save_pdf`.

use crate::VectorcraftApp;
use vectorcraft_engine::cmd::FlattenOptions;

/// What the Save PDF dialog was opened for; the preset editor has none.
pub struct SavePdfJob {
    /// The drawing this job reads and writes.
    pub document: u64,
    /// The file the PDF goes to; none: the write asks.
    pub path: Option<String>,
    /// The save command (`file.saveAs`, `file.saveCopy`) this PDF finishes; none: a plain PDF copy.
    pub save_mode: Option<String>,
    /// The name Save counted up from, when this dialog continues a suggested web save.
    pub suggested_from: Option<String>,
    /// The Custom… flattener options over the settings' flattener preset.
    pub flattener: Option<FlattenOptions>,
    /// Write a tagged PDF (`tagged`, which the dialog has no control for). The Summary's check and OK refuse settings
    /// that can't have tags.
    pub tagged: bool,
    /// Opened from Export Selection: the page is the selection's crop.
    pub selection: bool,
    /// The Export As run that opened it.
    pub export_as_scope: Option<super::export_as::Scope>,
    // PLAN: the passwords live in the dialog's settings (a preset change clears them there), so the job holds no copy.
}

/// Open the preset editor on the saved preset `name`, or on a new preset starting from `preset`
/// (default: the app default).
pub(crate) fn open_preset(app: &mut VectorcraftApp, params: &serde_json::Value) -> Result<serde_json::Value, String> {
    app.save_pdf_open_preset(params)
}
