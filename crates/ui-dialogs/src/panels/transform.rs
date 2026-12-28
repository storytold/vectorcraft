//! What the dialogs and panels of this crate use of the app's `panels::transform`.

use crate::VectorcraftApp;

/// View › Keep Bounding Box Square to the Page (`boundingBoxStaysSquare`).
pub const SQUARE_BOX: &str = "view.boundingBoxStaysSquare";

/// `params` of a transform of the selection by the box the canvas and the panels show, with `drawn` set when a blend
/// draws a selected object away from where it is stored. A preview runs on the document and the selection its
/// interaction began with, so those decide.
pub(crate) fn on_canvas(app: &VectorcraftApp, params: serde_json::Value) -> serde_json::Value {
    app.panels_transform_on_canvas(params)
}
