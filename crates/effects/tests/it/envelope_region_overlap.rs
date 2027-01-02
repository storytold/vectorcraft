//! The region where the members of a clipping path overlap measures the type of an envelope among them
//! by its glyph outlines, without an engine session. The test runs in a process of its own, so nothing else has
//! registered the measure.

use std::sync::Arc;

use craft_geom::{Rect, shapes};
use vectorcraft_doc::{Appearance, Node, NodeId};

use crate::envelope_region;
use crate::own_process::in_own_process;

#[test]
fn the_first_overlap_region_of_warped_type_is_mapped_from_its_glyphs() {
    if !in_own_process("envelope_region_overlap::the_first_overlap_region_of_warped_type_is_mapped_from_its_glyphs") {
        return;
    }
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
