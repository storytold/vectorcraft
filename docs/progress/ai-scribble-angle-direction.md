A Scribble in `.ai` and EPS editing data opens with its lines sloping as in the file's drawn look. The file counts the angle counterclockwise from level and the effect counts it clockwise, so a saved 30° opens as -30° and its lines rise to the right. Before, it opened as 30° and its lines fell to the right.

Saving writes the angle counterclockwise too, and a header comment, `%%VectorCraftScribbleAngles: Counterclockwise`, says so. Editing data that VectorCraft wrote before has no such comment and has the angle clockwise: its Scribbles open with the angle they were saved with. The Scribble effect itself draws as before.

Tests

- `crates/eps-read/src/import/ai/tests.rs`: `a_scribbles_lines_rise_to_the_right_at_a_positive_angle`
- `crates/eps-read/src/import/ai/style/tests.rs`: `a_scribble_reads_its_settings`
- `crates/eps/src/ai_editing/tests.rs`: `a_scribbles_angle_is_written_counterclockwise_and_earlier_data_keeps_its_own`

Headline numbers unchanged.
