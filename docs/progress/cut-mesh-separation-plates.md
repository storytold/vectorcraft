# Separation plates of a gradient mesh that a geometry effect cuts

A geometry effect such as Offset Path or Warp cuts a gradient mesh into flat pieces. In separations each plate has the amounts of its ink that the mesh prints without the effect, also in the pieces that mix a spot ink or `[Registration]` with another color. Two spot inks of the same color print on their own plates. A spot ink that prints as process, and a mesh without a spot ink or Registration, print as before.

When a raster effect such as Gaussian Blur makes an image of the pieces, the image keeps their spot inks. Registration, and a spot swatch named `Cyan`, `Magenta`, `Yellow` or `Black`, are in the process colors they show in such an image, as in other art.

These pieces are separated by the color they show: pieces that an effect recolors, such as the shading of a 3D effect, and the pieces of a mesh in in-RIP separations and in EPS export, which warn about the inks they leave out.

The current rules for images of effects, flattened art and symbols are in [plates of a cut gradient mesh in effect images, flattened art and symbols](cut-mesh-plates-in-effect-images.md).

Two spot inks of the same color need more pieces than the composite page does. Offset Path with a negative offset insets each piece, so it leaves gaps between them on the plates.

Tests: `crates/pdf/src/tests/mesh_plates.rs`, `crates/doc/src/live.rs` and `crates/engine-tests-files/src/tests/rastersettings.rs`.
