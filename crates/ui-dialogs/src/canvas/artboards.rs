//! What the dialogs and panels of this crate use of the app's `canvas::artboards`.

/// The transparency grid covers the artboards of document `st`: it is shown, and the Background
/// Contents are transparent.
pub fn shows_transparency_grid(st: &vectorcraft_engine::DocState, default: bool) -> bool {
    st.transparency_grid_enabled(default) && st.doc.setup.background == vectorcraft_doc::Background::Transparent
}
