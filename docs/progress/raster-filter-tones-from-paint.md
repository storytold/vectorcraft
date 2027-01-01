Raster filters take an object's tones, edges, light and paper from the box of what it paints. The room for longer miters and group members that paint nothing do not count.

- Any miter limit that draws the same corners gives a path the same picture. Fresco on a square with a 6 pt stroke was lighter at a limit of 1.5 and black at 20, because the empty room counted as white paper among the tones.
- A path with a Transform effect that copies it after the filter draws its original as it does without the copy.
- A filter on a group or layer draws the same with and without members that are hidden, at 0% opacity or without paint, and with a clip that is larger than the art. What a clip hides does not count. A layer with its Preview off draws outlines, so its members count without paint. Guides and template layers count as large as they are, on screen and in an export. Radial Blur's Blur Center stays a place in the box of all members.
- Stained Glass draws its lead along the sides of the paint, and Ocean Ripple, Plastic Wrap, Glowing Edges and Diffuse Glow go by those sides too. Photocopy, Chrome, Stamp, Plaster, Water Paper, Craquelure and Diffuse Glow do not change along the sides of the art with the empty room around it.

Art without a stroke and without such members draws as before. A pattern such as the cells of Crystallize still lies about the center of the box with its room for miters, so another miter limit can move it in a group whose strokes lie on one side.

Tests

- `crates/render/src/fx/painted/tests.rs`, with every effect of the catalog that works on the pixels of an object, which Gaussian Blur, Feather, the shadows and the glows do not: `a_filter_draws_a_path_the_same_with_any_miter_limit`, `a_filter_on_a_group_draws_it_the_same_with_any_miter_limit`, `a_filter_beside_a_shadow_draws_a_path_the_same_with_any_miter_limit`, `a_filter_on_a_fill_or_a_stroke_draws_it_the_same_with_any_miter_limit`, `a_filter_draws_type_the_same_with_any_miter_limit`, `a_filter_draws_the_original_of_a_transform_copy_as_the_path_alone`, `a_filter_draws_clipped_art_the_same_with_a_larger_clip`, `a_filter_draws_a_part_of_the_page_and_its_tiles_as_the_whole_page`, without Radial Blur `a_filter_draws_a_group_the_same_with_members_that_paint_nothing`, and without the sketch filters `a_filter_draws_art_beside_a_guide_or_a_template_as_an_export_does`
- The box and the room in the same file: `a_filter_runs_on_the_box_of_the_paint_and_on_the_paint_past_it`, `the_box_of_clipped_art_leaves_out_what_the_clips_hide`, `brush_art_counts_as_far_as_a_clip_shows_it`, `a_layer_that_draws_outlines_stays_without_paint`

Headline numbers unchanged.
