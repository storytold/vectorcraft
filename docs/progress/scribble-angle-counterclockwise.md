The Scribble effect's angle turns counterclockwise from level, as Rotate, the Transform effect and the gradient angle do. A new Scribble at the default 30° draws lines that rise to the right; before, they fell to the right. The Settings presets keep their angles, so their lines slope the other way too. The built-in graphic styles Scribble Fill and Crosshatch draw as before.

Art from before draws the same lines, with the angle's sign changed in the dialog:

- Documents, templates, libraries, the clipboard and recovery files: document version 5. An earlier document's angles are negated when it opens, in its layers, symbols, patterns, graph designs, opacity masks, Shaper edits, type paths, Repeaters, graphic styles and brushes.
- Graphic style libraries (`.vcstyles`): file version 4. A library is saved as version 2, with its angles clockwise, unless it has a Pucker & Bloat amount past 100% either way.
- Actions in action set files and the preferences: a step that applies a Scribble is saved with its angle clockwise, as earlier versions play it, and negated when it is read. An `effect.setParams` step from before gets `scribbleAngle: "clockwise"`, which turns the angle when the effect it changes is a Scribble.
- `.ai` and EPS editing data: the file's angle now counts the same way as the effect, so 30° there opens as 30° and is saved as 30°. Data VectorCraft wrote without the `%%VectorCraftScribbleAngles` comment has the angle clockwise and opens with it negated.

A file saved as file version 5 or earlier holds the angle clockwise, so an earlier VectorCraft draws the same lines. It refuses a version 6 file. It also refuses an action set file with an `effect.setParams` step recorded here that gives an angle. It slopes the lines the other way when it reads a version 4 `.vcstyles` file saved here, or plays such a step from the preferences.

Tests

- `crates/effects/src/tests.rs`: `scribble_lines_turn_counterclockwise`
- `crates/doc/src/scribble.rs`: `angles_are_read_as_the_effect_reads_them`, `documents_before_version_5_are_turned_and_turned_back`, `style_libraries_before_version_4_are_turned`
- `crates/format/src/lib.rs`: `scribble_angles_follow_the_document_version`
- `crates/engine-tests-paint/src/cmd/effectcmd/tests.rs`: `an_angle_given_clockwise_is_turned_for_a_scribble_only`
- `crates/engine-tests-paint/src/tests/effectedit.rs`: `a_batch_checks_scribble_angle_before_saving`, `a_saved_scribble_step_plays_with_a_key_no_command_reads`
- `crates/eps-read/src/import/ai/style/tests.rs`: `a_scribble_reads_its_settings`
- `crates/ui-egui/src/panels/actions/effect_values.rs`: `an_action_set_from_before_keeps_its_lines`, `a_saved_action_set_reads_back_with_its_angles`, `an_edit_that_gives_the_word_as_null_keeps_it`, `scribble_angles_in_batch_previews_and_nested_actions_turn_both_ways`, `preferences_keep_the_angles_and_read_those_from_before`

Headline numbers unchanged.
