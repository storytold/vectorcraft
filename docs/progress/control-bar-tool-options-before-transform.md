Dock to Top and Dock to Bottom in the Control bar's panel menu move the bar to that edge (#16854). A workspace picked in the app bar also puts the bar where the workspace has it.

A Control bar short of room keeps the tool's options over the selected object's inline Transform fields in two cases (#16853):

- While the Character, Paragraph or vertical alignment controls show (type is selected or a Type tool is in use), the reference point, then X and Y, then W and H leave before the tool's options menu or settings.
- While a shape tool is in use with the bar's Tool Options on and no type controls show, they leave in the same order after Opacity and before the tool's fields.

The Transform link stays in both cases and opens the panel that has all of these fields. Other selections and tools keep the earlier order, in which the tool's options menu or settings leave before X, Y, W and H. Regression tests: `the_selection_options_menu_outlasts_the_transform_fields_of_selected_type` and `the_transform_fields_leave_a_narrow_bar_before_a_shape_tool_s_fields` in `crates/ui-egui-tests-canvas/src/chrome/tests.rs`, and `crates/ui-egui/src/panel_docking/tests/control_bar_place.rs`.
