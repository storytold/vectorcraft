//! What the dialogs and panels of this crate use of the app's `dialogs::text_export`.

use crate::VectorcraftApp;
use vectorcraft_doc::NodeId;

/// The drawing and selected objects a Selection Only export started with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionSource {
    drawing: (u64, u64),
    /// The selected objects, sorted.
    pub objects: Vec<NodeId>,
}

impl SelectionSource {
    /// The active drawing and its selection.
    pub fn of(app: &VectorcraftApp) -> Option<Self> {
        let state = app.session().active()?;
        let mut objects = state.selection.objects.clone();
        objects.sort_unstable();
        Some(Self { drawing: (state.uid, state.reverts), objects })
    }
}
