//! The region an envelope clips to before effects measures type by its glyph outlines, without an
//! engine session. The test runs in a process of its own, so nothing else has registered the measure.

use crate::envelope_region;
use crate::own_process::in_own_process;

#[test]
fn the_first_geometric_region_of_warped_type_is_mapped_from_its_glyphs() {
    if !in_own_process("envelope_region_geometric::the_first_geometric_region_of_warped_type_is_mapped_from_its_glyphs") {
        return;
    }
    envelope_region::same_before_and_after_the_measure(|warp| warp, vectorcraft_effects::geometric_clip_outline);
}
