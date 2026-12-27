More effects in `.ai` editing data open live instead of as their stored look:

- A stroked path or compound path with a Warp or Twist on the whole object. The stored look can be made from the bounds of the path with its strokes, so the import compares both and sets the new `strokeBounds` parameter of Warp and Twist where the bounds with the strokes are closer. The effect then has to draw as the stored look, as before.
- A stroked path or compound path with a Transform that scales or turns and makes copies, where the copies draw as the stored look.
- Zig Zag on a closed path whose stored look has its last ridge almost flat.
- Drop Shadow and Outer Glow without a color, which are black, and Inner Glow without one, which is white. An Inner Glow without a color on a stroked object keeps its stored look, because VectorCraft's glow stays inside the outline.
- Crop Marks with the plain marks, and Rasterize in the document's color mode with a transparent background, as the object's only effect.

`strokeBounds` is off by default, so new and existing effects draw as before. An effect that is on one fill or stroke uses that stroke alone. A saved file has no setting for it; the import finds it again from the stored look.

Roughen and a Tweak that moves points keep the stored look, because their result is random and the file holds no seed. A stroked path with a Twist is still saved as its drawn look.

[Distort and transform effects](https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/distort-and-transform-effects-in-illustrator.html) describes the effects. The comparison is VectorCraft's own rule.

Tests in `crates/eps-read/src/import/ai/tests.rs`

- `a_twist_or_warp_on_a_stroked_path_is_measured_as_its_look_shows`
- `a_transform_with_copies_is_live_where_it_draws_as_the_drawn_look`
- `a_path_with_zig_zag_comes_in_as_itself_where_its_look_has_that_outline`

Tests in `crates/eps-read/src/import/ai/style/tests.rs`

- `a_shadow_or_glow_without_a_color_takes_the_effects_own`
- `an_inner_glow_without_a_color_on_a_stroke_keeps_the_drawn_look`
- `crop_marks_and_rasterize_are_read_as_an_objects_only_effect`

Tests in other files

- `a_warp_or_twist_can_measure_the_path_with_its_strokes` in `crates/effects/src/tests.rs`
- `an_effect_parameter_without_a_default_is_held_to_its_type` in `crates/engine/src/tests/params.rs`
- `a_warped_stroked_path_keeps_the_bounds_it_is_measured_from` in `crates/eps/src/ai_editing/tests.rs`

Headline numbers unchanged.
