# Images and patterns keep their inks under raster effects and opacity masks

An image with spot plates, such as a placed DCS file, keeps them under a raster effect like Feather or Gaussian Blur when the document has a spot swatch of the same name and Preserve Spot Colors When Possible is on. PDF, EPS and `.ai` export, composite prints and Expand Appearance drew it in its composite colors before. Each plate becomes an image colorized with its swatch, multiplied over an image of the process plates, as [Effects](https://helpx.adobe.com/illustrator/using/effects.html) describes for art in a spot ink. An image whose plates can't be read is still drawn in its composite colors.

A PDF file writes such an image in its process inks and spot inks also when it has an opacity mask that is a grayscale image on the same pixels. It lost the spot plates there before, with a warning. Resampling weighs the plates by the mask, as it does the process inks. In the art of an opacity mask the image is in its composite colors, under raster effects too, since their brightness masks. An image that can't be decoded at all is left out of PDF and PostScript with one warning. It gave a second one about its spot plates before.

EMF, WMF and PICT files have no blend modes, so the raster effects of art in a spot ink are one image there. They were an image for each ink, drawn over each other without mixing.

A pattern with more tiles than a file holds, or nested too deep, is written in one color of its art. That color is now the one that the art has without its raster effects. It was gray when an effect had turned the art into an image. Separations put the color on the plates of its inks, including those that a gradient stop mixes.

In `.ai` files, a pattern used first by deeply nested art keeps the opacity masks and live objects of its tile.

A print job with separations warns about a raster effect image that a size limit made coarser also when only an opacity mask shows the symbol, pattern or placed file that holds the object. It gave no warning there before.

Where the images in an opacity mask differ from those on the page, the mask shows a copy of its own of a placed file. The copy uses the file as it was read for the page. It was read again before, and the copy was lost when that failed. The files placed in it count once toward the 256 that an export reads inside placed files. They counted twice before, so the page or the mask could show saved previews in place of some of them.

Tests are in `crates/engine-tests-files/src/tests/rastersettings.rs`, `crates/engine-tests-files/src/cmd/fileio/tests_metafile.rs`, `crates/engine/src/cmd/rasterfx/spots_tests.rs`, `crates/engine/src/cmd/rasterfx/report.rs`, `crates/pdf/src/tests/cmykimages.rs`, `crates/pdf/src/export/covered_spots.rs`, `crates/pdf/src/export/images.rs`, `crates/pdf/src/images.rs`, `crates/pdf/src/print/plates.rs`, `crates/eps/src/print/tests.rs`, `crates/eps/src/ai_editing/writer/paints.rs`, `crates/doc/src/pattern.rs`, `crates/doc/src/placed_document.rs` and `crates/doc/src/node/tests.rs`.
