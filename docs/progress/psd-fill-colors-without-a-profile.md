# Fill colors of PSD files without a profile, canceled embeds and narrowing frames

- **Fill colors:** in an RGB PSD or PSB file with 8 or 16 bits per channel and no profile, a fill layer or a solid color shape in a CMYK, Lab or Grayscale color keeps its sRGB color. `file.place` with `layers: true` into a document with another RGB profile does not change it, and neither does `document.open` with an assigned profile. Layers that are merged with such a fill keep their sRGB colors with it. A file with only such colors has no question about its profile.
- **Canceled embeds:** `links.embed` that is canceled while it reads or writes the plates of an image changes nothing, and every object stays linked.
- **Narrowing frames:** the empty line after a forced line break stays in a frame that gets narrower to a point when the lines are aligned to the center or the bottom.
- **Merge:** a gradient in a group with Merge is pinned at the place of its own shape, also when two shapes with other gradients have the same box.
- Tests: `tests_psdlayers.rs` in `crates/import/src/` and in `crates/engine/src/cmd/fileio/`, `crates/engine/src/cmd/fileio/tests_psdread.rs`, `crates/text/src/tests/typo.rs` and `crates/effects/src/pinned_art/tests.rs`.
