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
- Expand and Flatten Transparency report art that holds an unevenly scaled placed document when one of its
  paths keeps an effect that can't follow that scale: when the paths make more art than one file may, or the
  effect can't be applied in full. Tests: `paths_evaluated_before_placement_share_a_limit` and
  `an_effect_incomplete_before_placement_fails_an_evaluation_of_whole_effects` in
  `crates/effects/src/tests/placedfx.rs`.
- The hidden effects of a path in a placed document keep their order when Expand or Embed turns its visible
  effect into art. Test: `hidden_effects_keep_their_order_when_the_visible_one_becomes_art` in the same file.
- Pathfinder › Trap on the letters of one type object shows a spot ink of a gradient together with the process
  inks that the strip takes from the letter below it. Test:
  `a_trap_without_a_document_takes_the_color_of_a_spot_ink_from_the_stops` in `crates/effects/src/trap.rs`.
