//! What the dialogs and panels of this crate use of the app's `dialogs::three_d`.

use super::revolve::BevelChoice;
use crate::VectorcraftApp;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use std::sync::Arc;
use vectorcraft_doc::{Document, Unit};
use vectorcraft_effects::MapSurface;

/// The app facts the 3D dialog and panel read.
#[derive(Clone)]
pub struct Data {
    /// The effect the rows are for.
    pub effect: Option<String>,
    /// The general unit lengths are shown in.
    pub unit: Unit,
    /// Numbers Without Units Are Points.
    pub bare_points: bool,
    /// The Bevel Shape entries.
    pub bevels: Vec<BevelChoice>,
    /// Whether a bevels file is open (Edit Bevels… needs it). PLAN: not in the contract's `Data`.
    pub bevels_file: bool,
    /// The active document, for the symbol pictures.
    pub doc: Option<Arc<Document>>,
    /// The opening document generation while it can still supply artwork to the Graphics drop target.
    pub document: Option<(u64, u64)>,
    /// The active document's version.
    pub revision: u64,
    /// Whether the active document has a selection.
    pub selected: bool,
    /// The numbered surfaces Map Art shows; set only while its page shows.
    pub surfaces: Option<Arc<Vec<MapSurface>>>,
    /// Why the surfaces could not be listed, when the effect reports an error.
    pub surface_error: Option<String>,
}

/// Whether the active canvas should give its selection marks to the 3D dialog.
pub(crate) fn editing_current_drawing(app: &VectorcraftApp) -> bool {
    app.three_d_editing_current_drawing()
}

/// Whether the artboard shows the rotation and light gizmos.
pub(crate) fn gizmo_shown(app: &VectorcraftApp) -> bool {
    app.three_d_gizmo_shown()
}

/// Runs `f` on the open 3D dialog, `None` when it is closed.
pub(crate) fn with_fields<R>(app: &mut VectorcraftApp, f: impl FnOnce(&mut HostedParamDialog) -> R) -> Option<R> {
    let (mut f, mut answer) = (Some(f), None);
    app.with_three_d_fields(&mut |dialog| answer = f.take().map(|f| f(dialog)));
    answer
}
