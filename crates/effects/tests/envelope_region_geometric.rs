//! The region an envelope clips to before effects measures type by its glyph outlines, without an
//! engine session. One test in its own process, so nothing else has registered the measure.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod envelope_region;

#[test]
fn the_first_geometric_region_of_warped_type_is_mapped_from_its_glyphs() {
    envelope_region::same_before_and_after_the_measure(|warp| warp, vectorcraft_effects::geometric_clip_outline);
}
