- A fill or stroke that is set to overprint and draws nothing, at 0% opacity or in a gradient whose stops are
  all clear, is not written as overprinting, also in type. A print job or a flattened copy of such a document
  converts its colors as one without overprinting does. Brush art on such a gradient stroke has colors of its
  own and still overprints. Tests: `flattening_gets_the_answer_of_a_job_with_overprinting_rows_that_paint_nothing`
  and `flattening_gets_the_answer_of_a_job_with_overprinting_type_that_paints_nothing` in
  `crates/pdf/src/tests/printadvanced.rs`.
- Type with a Rasterize effect in a group with effects is drawn without the place of its image when the art
  with that place does not fit in a limit on generated art and the art without it does. Test:
  `type_past_the_placement_limit_leaves_its_room_to_the_art_without_places` in
  `crates/effects/src/member_images.rs`.
- A placed document that is turned or scaled unevenly counts as not drawn in full when one of its paths keeps
  an effect that can't follow that placement: when the paths make more art than one file may, or the effect
  can't be applied in full. An edit that evaluates the document as part of a group and needs all of its art
  then fails, as it does for an effect of the group's own art. Tests:
  `paths_evaluated_before_placement_share_a_limit` and
  `an_effect_incomplete_before_placement_fails_an_evaluation_of_whole_effects` in
  `crates/effects/src/tests/placedfx.rs`.
- The hidden effects of a path in a placed document keep their order when Expand or Embed turns its visible
  effect into art. Test: `hidden_effects_keep_their_order_when_the_visible_one_becomes_art` in the same file.
- Pathfinder › Trap on the letters of one type object shows a spot ink of a gradient together with the process
  inks that the strip takes from the letter below it. Test:
  `a_trap_without_a_document_takes_the_color_of_a_spot_ink_from_the_stops` in `crates/effects/src/trap.rs`.
- A clip group that is flattened apart from its layer keeps the knockout that the page, the layer and the
  groups around it give it: the copies of its strokes beside the clipping path hide the art below them where
  they did, and nowhere else. Tests: `flattened_clip_groups_keep_the_knockout_around_them` in
  `crates/engine-tests-files/src/tests/flatten.rs` and `copies_of_edited_mask_art_take_no_knockout_from_the_page`
  in `crates/flatten/src/apply.rs`.
- Art in Registration keeps its spot plates in a rasterized or flattened image when the document or the print
  job has another spot color whose name is longer than 255 bytes. Only that plate goes without it, and a print
  job that makes the plate reports it, with a flattener preset and without one, when the Registration prints:
  hidden Registration and Registration behind other art give no report. Tests:
  `a_name_too_long_for_a_plate_leaves_registration_the_other_plates` and
  `flattened_registration_goes_without_a_plate_whose_name_is_too_long` in
  `crates/engine/src/cmd/rasterfx/spots_tests.rs`, and
  `print_warns_of_the_plate_that_registration_in_an_image_lacks` and
  `print_warns_of_a_lacked_plate_only_for_registration_that_prints` in `crates/engine/src/tests/pdfraster.rs`.
- A gradient whose aspect ratio is past what an edit can set, as stretched art or a file can have one, keeps it
  when the gradient is dragged onto other art or made into a swatch. The edits of a gradient hold the ratio to
  0.5% to 32,767%, and a whole gradient holds it to ratios from 1e-12 to 1e12. A radial gradient is drawn with a
  ratio held to 0.001 to 10,000 in every way to draw it, and its focal point keeps its place in the ellipse. The
  color tables of a font have that ellipse too. A focal point is set in the ellipse that is drawn, for scaled type
  in the type's own space. The ratio that it has on the art or in a swatch stays. The map that places a radial gradient has finite numbers at
  any ratio. The editing data for other apps in an `.ai` file holds the ratio of the art, and a gradient too flat
  for its written numbers is its average color there, with a warning. Tests:
  `a_stack_with_a_gradient_too_small_to_place_is_its_drawn_look` and
  `gradients_that_cant_be_placed_are_reported_as_such` in `crates/eps/src/ai_editing/tests.rs`, `an_aspect_past_the_limits_of_an_edit_round_trips_through_params` and
  `the_params_of_a_radial_have_the_aspect_and_focal_point_it_is_drawn_with` in
  `crates/engine-tests-paint/src/tests/focal.rs`, `a_swatch_keeps_a_radial_aspect_past_the_edit_range` and
  `a_focal_point_is_set_in_the_ellipse_that_is_drawn` in `crates/engine/src/cmd/gradient.rs`,
  `a_radial_gradient_exports_the_ellipse_that_is_drawn` in `crates/font/src/gradients.rs`, and
  `a_radial_is_squashed_by_finite_numbers_at_any_aspect`,
  `a_radial_is_drawn_with_one_aspect_by_its_squash_and_by_point` and
  `a_radial_keeps_an_aspect_past_those_it_is_drawn_with` in `crates/color/src/gradient/tests.rs`.
- Update Link for all modified links, as from a menu or a shortcut, leaves an image as it is that was linked to
  another file while the files were read, also when that file changed after the relink. An update of named
  images does the same for an image in a symbol, a pattern or an opacity mask, named or not, whose new file
  another image of the update shows. Tests:
  `an_update_leaves_an_image_that_was_relinked_while_its_files_were_read` and
  `an_update_has_no_targets_once_every_image_lost_its_link` in
  `crates/engine-tests-files/src/tests/links.rs`, and
  `an_update_leaves_an_image_that_was_relinked_while_its_file_was_read` in
  `crates/ui-egui/src/placing/tests.rs`.
