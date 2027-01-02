//! A helper that the tests of the 3D effects share.

use vectorcraft_doc::{Document, Node};

/// The shaded faces or the edges that hit testing and snapping use for `n`, also for an object that is drawn as an image.
pub(super) fn faces_of(doc: &Document, n: &Node) -> Node {
    crate::revolve_art_in(Some(doc), n).or_else(|| crate::solid_art_in(Some(doc), n)).unwrap_or_else(|| panic!("no art for {n:?}"))
}
