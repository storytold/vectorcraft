# Plates of a cut gradient mesh in effect images, flattened art and symbols

These rules apply to the flat pieces that [a geometry effect cuts a gradient mesh into](cut-mesh-separation-plates.md).

When a raster effect such as Gaussian Blur makes an image of the pieces, the image keeps their spot inks, also in in-RIP separations. This needs Preserve Spot Colors on and the document's color model in the raster effects settings. Art in such an image prints `[Registration]` on every plate, and a spot swatch named `Cyan`, `Magenta`, `Yellow` or `Black` by its tint on the plate of that ink. When the job converts such a swatch to process, its display color is separated instead. In an RGB document, the other colors of an image with these inks are separated by the document's CMYK settings.

A flattener preset keeps the spot inks of pieces under transparent art on their plates in a CMYK document, and of pieces that hide the art below them in every document.

These pieces are separated by the color they show, with a warning about the inks they leave out:

- Pieces that a 3D effect shades.
- Pieces in the image of a raster effect that does not keep spot inks, such as Gaussian Blur in linear light.
- Pieces that a flattener preset mixes with transparent art in an RGB document, and flattened pieces that mix Registration with another color.
- The pieces of a mesh in in-RIP separations and in EPS export.

The fill of a symbol instance colors a gradient mesh in the symbol as it colors solid fills, so the pieces of that mesh are separated by the stained color they show.

Tests: `crates/pdf/src/tests/mesh_plates.rs`, `crates/doc/src/live.rs`, and `rastersettings.rs` and `printplates.rs` in `crates/engine-tests-files/src/tests`.
