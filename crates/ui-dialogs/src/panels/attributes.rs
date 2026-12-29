//! What the dialogs and panels of this crate use of the app's `panels::attributes`.

/// The name a framework label shows for a catalog string written with a trailing colon: the
/// framework draws the colon itself.
pub fn side_name(label: &str) -> String {
    label.trim_end().trim_end_matches([':', '：']).trim_end().to_owned()
}
