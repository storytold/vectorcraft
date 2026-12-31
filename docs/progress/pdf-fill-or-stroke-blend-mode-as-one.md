# PDF: the blend mode of one fill or stroke applies to it as one

PDF export draws a fill or stroke that has a blend mode of its own and is written in several pieces as one transparency group at 100% opacity, as the canvas does. Before, each piece took the blend mode, so overlapping pieces of one stroke blended with each other.

- It applies to brush art, the slices of a gradient along or across a stroke, the tiles of a pattern drawn tile by tile, and the four parts of a diamond gradient.
- The group isolates, so a blend mode in the brush art or the tiles no longer reaches the art below the stroke or fill.
- The group of a fill or stroke that overprints does not isolate, so the inks below it stay as they were, except where its brush art has a blend mode of its own. The tiles of a blending fill never overprint, so their group isolates. So does every group in a file that discards overprints.
- A fill or stroke below 100% opacity is in the group of its opacity already.
- On separation plates, a Darken that stands for the overprint of a brush stroke still applies to each piece.
- PDF 1.3 and flattened files hold no transparency groups and are written as before.

Tests: `crates/pdf/src/tests/object_blend.rs`, `gradient_overprint.rs` and `long_clip.rs` (vectorcraft-pdf).
