# Vector Halftone and 3D effects on beveled objects

- A Vector Halftone on an object with a Vector Bevel makes the dots of the beveled object, whichever of the two effects is listed first. Its color adjustments recolor the shaded facets before the dots are made, also inside Crop Marks. The dots of a group cover the bevels to the outside of its members, also when the group has color adjustments. Beveled template sublayers make no dots.
- The facets that the bevel of a layer makes of a template sublayer, or of a sublayer that does not print, stay in a layer with the same options, so exports leave them out as they leave out the sublayer.
- A 3D effect listed after a Vector Bevel builds its solid from the facets, and the geometry effects listed after the 3D effect act on that solid. Facets that are too many for a solid are drawn flat.
- The canvas, the exports and Expand Appearance draw the same art.
- Tests: `crates/engine-tests-paint/src/tests/effect_art_pairs.rs`.
