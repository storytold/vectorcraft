//! What the dialogs and panels of this crate use of the app's `panels::svg_interactivity`.

/// A side label's text without its colon: the label draws the colon itself
/// (`CommonWords::caption`), so the catalog's "Event:" keeps its translation here.
// PLAN: the catalog keys carry the colon the side label now adds; strip it where a label is given.
pub fn caption(label: &'static str) -> &'static str {
    crate::i18n::t(label).trim_end_matches(':')
}
