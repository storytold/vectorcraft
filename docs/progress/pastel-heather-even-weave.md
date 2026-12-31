The built-in graphic style Pastel Heather draws an even weave of small squares on a square, a circle and a star.

- The style is Texturizer with Burlap at 60 %, relief 4 and light from the top left, on the same fill. With Rough Pastels, its weave faded to white dots toward the upper left of a circle or a star and got dark at the lower right, because that filter drags in the white paper beside the object. The filter draws as before.
- Files and `.vcstyles` libraries from VectorCraft 0.27 or earlier: an appearance that is exactly that release's Pastel Heather (Rough Pastels with relief 5) takes the new look when the file opens, as the other changed painted styles do. An object or style with another color, stroke or setting opens as it was saved.

Tests

- `crates/engine-tests-paint/src/tests/stylelib.rs`: `pastel_heather_weaves_evenly_across_any_shape`
- `crates/doc/src/painted_styles.rs`: `earlier_painted_styles_take_their_looks_of_today_everywhere`
- `crates/format/src/lib.rs`: `painted_styles_of_an_earlier_app_open_with_their_looks_of_today`
- `crates/effects/src/pixel/tests_drawn.rs`: `rough_pastels_show_a_deep_canvas_on_flat_color`

Headline numbers unchanged.
