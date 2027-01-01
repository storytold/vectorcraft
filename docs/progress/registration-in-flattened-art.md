# Registration in flattened art and in nested raster effects

In separations, art that a flattener preset flattens prints `[Registration]` on every plate, also on the plates of spot inks that the art does not have. Where the art mixes Registration with another color, the document has to be in CMYK. Flatten Transparency, composite jobs and the files whose transparency is flattened keep `[Registration]` in its swatch where no other ink prints.

An image with spot plates of its own keeps them in the image of a raster effect on it or on its group when the job prints those inks on plates of their own. This holds for a placed image, and for the image that Rasterize makes and a Transform effect moves. It needs Preserve Spot Colors and the document's color model in the Document Raster Effects Settings.

Flattened art has these limits:

- Art in an RGB document that mixes Registration with another color where it is flattened, or that the flattener draws as an image, prints by the color it shows. The job warns when it has a spot plate.
- An image in which more than 28 spot plates print, or whose objects print on more than 128, prints by the color it shows, with a warning.
- Where two placed files define a spot swatch of one name differently and the document has none, Registration that mixes with another ink or is flattened into an image leaves out the plate of that name. The job warns where that Registration shows.

With Preserve CMYK Numbers off, the job converts the process inks of an image that the flattener makes, those of Registration included. The spot plates of that image keep the amount of Registration.

Tests: `printplates.rs` and `rastersettings.rs` in `crates/engine-tests-files/src/tests`, and `crates/engine/src/cmd/rasterfx/spots_tests.rs`.
