//! What the dialogs and panels of this crate use of the app's `doc_windows::views`.

use crate::VectorcraftApp;

/// A window: an open document's index and its view's number (1 for a document's first view).
pub type Win = (usize, u32);

/// The current window: the current document's shown view.
pub(crate) fn current(app: &VectorcraftApp) -> Option<crate::doc_windows::views::Win> {
    app.doc_windows_views_current()
}
