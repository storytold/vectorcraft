//! The region where the members of a clipping path overlap measures the type of an envelope among them
//! by its glyph outlines, without an engine session. One test in its own process, so nothing else has
//! registered the measure.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use craft_geom::{Rect, shapes};
use vectorcraft_doc::{Appearance, Node, NodeId};

mod envelope_region;

#[test]
fn the_first_overlap_region_of_warped_type_is_mapped_from_its_glyphs() {
    let overlap = |warp: Node| {
        let around = Node::path(NodeId(3), shapes::rectangle(Rect::new(-500.0, -500.0, 500.0, 500.0)), Appearance::default());
        let mut clip = Node::group(NodeId(4), vec![Arc::new(warp), Arc::new(around)]);
        clip.extras_mut().clip_intersect = true;
        clip
    };
    envelope_region::same_before_and_after_the_measure(overlap, |clip| {
        vectorcraft_effects::reshaped_clip_outline(clip).expect("the overlap is measured apart from the geometric region")
    });
}
