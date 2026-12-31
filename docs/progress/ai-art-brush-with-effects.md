A path or compound path with an Art brush and live effects opens with both in `.ai` and EPS editing data when the brush, drawn along the outline the effects leave, matches the stored look. Otherwise the stored look stays. With a visible effect, a look that consists only of images goes straight to pixel comparison for its colors, including images in a clipping group whose clipping path and other members have no vector paint. In Tints and Shades, vector paint must match the brush's colors, and clipping groups with vector paint keep their stored look. Pixel comparisons include shadows, glows, feathers and blurs when the look contains a visible image. Paths with a Calligraphic brush under Zig Zag or Pucker & Bloat are compared the same way. An import compares at most 256 brushed paths, subject to its drawing work limits. A path with a visible Scribble on its path is compared as well, unless another reshaping effect follows the Scribble or drawing its lines passes the work limits. A visible Feather or Inner Glow, or a Transform that makes copies, keeps the drawn look when the brush needs this comparison, as does a Scribble that works on what the strokes draw (`onArt`). `effect.apply` and the Effect menu turn `onArt` on for a new Scribble on a path, so only a Scribble with `onArt` off opens with its brush.

Saving keeps eligible Art brushes and effects live and writes the brush art as the drawn look when the reader's checks cannot preserve the live stroke. A path or compound path with a brushed stroke can keep a standard Gaussian Blur in its own style. Linear-light Gaussian Blur stays on its existing fallback because the format's blur settings carry only the radius. A path with Feather or Inner Glow is saved with both in its live style, and a warning says that its drawn look, which VectorCraft opens, leaves the two effects out.

[Distort and transform effects](https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/distort-and-transform-effects-in-illustrator.html) and [Art brush options](https://web.archive.org/web/20220911143322/https://helpx.adobe.com/pdf/cs6/illustrator_reference.pdf) (printed pages 192 and 193) describe the effects and the brush. The comparison is VectorCraft's own rule.

Tests in `crates/eps-read/src/import/ai/tests.rs`

- `an_art_brushed_path_opens_with_its_effects_where_they_draw_its_look`
- `an_art_brush_in_tints_and_shades_opens_with_effects_where_its_look_has_its_colors`
- `an_art_brushed_path_whose_look_has_an_image_of_its_shadow_opens_where_they_match`
- `an_art_brushed_path_with_blur_opens_when_its_image_only_look_matches`
- `an_art_brushed_path_uses_raster_settings_that_follow_its_drawn_look`
- `a_calligraphic_brushed_path_opens_with_zig_zag_where_the_brush_draws_its_look`
- `art_brushed_paths_with_effects_past_the_checks_keep_the_look`
- `art_brushed_paths_over_the_reshaping_limit_leave_work_for_later_paths`

Tests in `crates/eps-read/src/import/ai`

- `comparison_document_uses_the_shared_raster_effects_resolution`
- `refused_brush_effects_leave_checks_for_later_paths`

Tests in `crates/eps/src/ai_editing/tests.rs`

- `art_brushed_paths_with_effects_come_back_with_both`
- `art_brushed_paths_with_scribble_come_back_with_both`
- `a_calligraphic_brushed_path_with_zig_zag_comes_back_with_both`
- `art_brushed_paths_with_effects_past_the_readers_checks_are_written_as_art`
- `a_ribbon_keeps_its_live_fade_and_warns_that_its_drawn_look_loses_it`
- `refused_ribbon_fades_leave_checks_for_a_later_live_style`

Headline numbers unchanged.
