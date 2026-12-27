//! What the dialogs and panels of this crate use of the app's `panels::artboards`.

use crate::VectorcraftApp;

/// The selected artboards (of `n`): while the Artboard tool is in use, those it has selected
/// (Shift-click, #1139), else the active one.
pub(crate) fn picked(app: &VectorcraftApp, n: usize) -> Vec<usize> {
    app.panels_artboards_picked(n)
}
