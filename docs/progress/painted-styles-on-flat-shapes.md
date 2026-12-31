The built-in painted graphic styles keep the color of their fill, or draw strokes, on a square, a circle and a star.

- Charcoal Shade draws black diagonal strokes over the whole shape (Graphic Pen on a gray fill). It drew a white shape with a gray rim.
- Wet Ink is a dark slate fill with fine smudged strokes (Smudge Stick) inside the shape. It painted a light 8 pt frame around it.
- Files and `.vcstyles` libraries from VectorCraft 0.27 or earlier: an appearance that is exactly that release's Washed Blue, Bristle Ochre, Charcoal Shade, Ink Contour, Wet Ink or Damp Paper takes the style's current look when the file opens, in the art, symbols, patterns, graph designs, opacity masks, Shaper edits, type paths, graphic styles and brushes. The filters those styles used draw a shape of one color black, white or flat now. An object or style with another color, stroke or setting opens as it was saved.

The raster filters draw as before. With their defaults, Fresco and Glowing Edges turn a light blue square and circle black, and Watercolor the circle. Charcoal, Stamp and Torn Edges turn both white, and Photocopy the square.

Tests

- `crates/doc/src/painted_styles.rs`: `earlier_painted_styles_take_their_looks_of_today_everywhere`, `earlier_painted_styles_change_in_edits_type_paths_and_definitions`, `a_brush_keeps_its_other_members`, `painted_styles_stay_in_a_document_a_later_app_saved`, `only_the_exact_look_of_a_painted_style_changes`, `a_library_file_before_version_3_takes_the_looks_of_today`
- `crates/format/src/lib.rs`: `painted_styles_of_an_earlier_app_open_with_their_looks_of_today`
- `crates/effects/src/pixel/tests_flat.rs`: `few_filters_turn_a_shape_of_one_color_black_or_white`
- `crates/engine-tests-paint/src/tests/stylelib.rs`: `painted_and_textured_styles_keep_their_colors_on_any_shape`

Headline numbers unchanged.
