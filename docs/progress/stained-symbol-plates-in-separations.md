# Separation plates of a stained symbol

The visible fill of a symbol instance stains the solid paints of its symbol. The art prints on the plates of the paint it shows, whether the instance stays an instance, is placed for printing, or is reshaped by an effect. One function decides that paint, `symbol_overrides::stained_paint` in `crates/doc/src/symbol_overrides.rs`:

- A full stain (100% opacity) gives the art its own paint, with its color model and swatch link. A stain in a spot ink prints on the plate of that ink alone, and a stain in black ink alone overprints with Overprint Black.
- A partial stain mixes the two colors in the color model they share, or in RGB when the models differ. The mix prints in process inks, and no spot plate holds a part of it. Black over black stays black ink alone.
- Two tints of one swatch mix into a tint of that swatch.

The mix is made from the art's own colors before a plate separates them. Separations, Separations Preview and the spot ink images of raster effects all do this. A tint that an instance gives one object of a dynamic symbol follows the same rule. A step of a blend that is a copy of an instance takes the fill of the other key as its stain, with that fill's opacity. Separations, Separations Preview and the spot ink images of raster effects therefore make the steps of a blend that holds an instance and a solid fill before they separate them.

An image of a raster effect copies the symbols of stained instances, and makes the steps of blends with them, up to a limit of 200,000 objects for the copies and as many for the steps. An instance or blend past the limit mixes the amounts of each ink on the plate. PDF export and print warn when a page shows an image in which a partial stain mixes two inks so, as a spot ink can then print where the mixed color has none. When an instance past that limit has a fill in a spot swatch named like a process ink and its symbol has art that overprints, all of that fill overprints. Every other instance overprints only with the objects of its symbol that overprint. The color that a copy in a Repeater samples replaces the stain.

Tests: `crates/doc/src/symbol_overrides.rs`, `crates/pdf/src/tests/mesh_plates.rs`, `crates/engine-tests-files/src/tests/overprint.rs`, `crates/flatten/src/spots/repainted.rs`, `crates/engine/src/cmd/rasterfx/spots_tests.rs` and `crates/engine/src/tests/pdfraster.rs`.
