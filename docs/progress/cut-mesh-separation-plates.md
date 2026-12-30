# Separation plates of a gradient mesh that a geometry effect cuts

A geometry effect such as Offset Path or Warp cuts a gradient mesh into flat pieces. In separations each plate has the amounts of its ink that the mesh prints without the effect, also in the pieces that mix a spot ink or `[Registration]` with another color. Two spot inks of the same color print on their own plates. A spot ink that prints as process, and a mesh without a spot ink or Registration, print as before.

When a raster effect such as Gaussian Blur makes an image of the pieces, the image keeps their spot inks, also in in-RIP separations. Art in such an image prints `[Registration]` on every plate, and a spot swatch named `Cyan`, `Magenta`, `Yellow` or `Black` by its tint on the plate of that ink. When the job converts such a swatch to process, its display color is separated instead. In an RGB document, the other colors of an image with these inks are separated by the document's CMYK settings.

A flattener preset keeps the spot inks of pieces under transparent art on their plates in a CMYK document, and of pieces that hide the art below them in every document.

These pieces are separated by the color they show, with a warning about the inks they leave out:

- Pieces that a 3D effect shades.
- Pieces in the image of a raster effect that does not keep spot inks, such as Gaussian Blur in linear light.
- Pieces that a flattener preset mixes with transparent art in an RGB document, and flattened pieces that mix Registration with another color.
- The pieces of a mesh in in-RIP separations and in EPS export.

The fill of a symbol instance colors a gradient mesh in the symbol as it colors solid fills, so the pieces of that mesh are separated by the stained color they show.

Two spot inks of the same color need more pieces than the composite page does. Offset Path with a negative offset insets each piece, so it leaves gaps between them on the plates.

Tests: `crates/pdf/src/tests/mesh_plates.rs`, `crates/doc/src/live.rs`, and `rastersettings.rs` and `printplates.rs` in `crates/engine-tests-files/src/tests`.
