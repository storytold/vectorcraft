`.ai` import: a path or compound path with an effect that reshapes one of its fills or strokes (https://helpx.adobe.com/illustrator/desktop/special-effects-styles/apply-graphic-styles/appearance-attributes-in-illustrator.html) opens as that object with the effect live, where it draws as the art saved with it. Before, only Warp effects were read there, and every other effect opened the saved art as plain paths.

- The effects are Offset Path, Outline Object, Outline Stroke, Round Corners, Scribble, Pucker & Bloat, Twist, Zig Zag, Transform and Free Distort to a parallelogram (https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/distort-and-transform-effects-in-illustrator.html), 32 on one object with its Warps. Convert to Shape, Roughen and Tweak on a fill or stroke still open the saved art.
- A Transform that makes copies is read on a fill or stroke that has only Offset Path and Transforms. The saved art must paint each fill and stroke as often as the copies repeat it, because copies less than a pixel apart look the same with one missing.
- A pattern, a brush, a gradient on a stroke, a freeform gradient or a centered variable width on any fill or stroke of the path still opens the saved art.
- The path takes one of the 256 checks that envelopes, images, paths and type share. A path with copies also takes one of the 256 checks for copies, which share a limit of 1,000,000 on what the copies paint: outline points, dashes and arrowhead points. A compound path whose parts have saved art of their own takes the checks of each part, and more when it paints them together.
- In a brush's art the saved art stays.

Saving such a path to `.ai` writes its drawn look, as before.

Which effects open live and how the art is compared are VectorCraft's own rules.

Tests are in `crates/eps-read/src/import/ai/tests.rs` (`a_path_whose_fills_have_their_own_offset_and_transform_opens_live`, `a_path_whose_look_lacks_a_copy_of_its_fill_keeps_the_look`) and `crates/eps-read/src/import/ai/style/tests.rs` (`a_path_takes_a_style_with_effects_that_reshape_its_fills`).
