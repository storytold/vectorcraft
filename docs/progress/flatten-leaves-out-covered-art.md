# Art under an opaque fill

Flatten Transparency, and the exports and prints that flatten, leave out an object that lies wholly under one opaque solid or gradient fill of its group. The outline of such an object no longer cuts the art over it into separate regions, so no trace of it shows in the file and the group has fewer regions for the raster/vector balance to count.

An object that only several fills together cover, or that lies under a pattern, an image or an overprinting fill, still divides the art over it. So does one that the work limit for the group leaves unchecked.

Tests: `art_wholly_under_an_opaque_fill_has_no_outline` in `crates/engine/src/cmd/flatten/compose.rs` and `covered_art_does_not_divide_what_covers_it` in `crates/engine-tests-files/src/tests/flatten.rs`.
