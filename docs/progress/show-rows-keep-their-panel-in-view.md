- `window.panel {panel, toggle: false}` brings a panel into view and never hides it. More Options › Show Properties Panel
  in the Contextual Task Bar, the More Character, More Paragraph and More Pathfinder options buttons of the Properties
  panel, and `ui.set {panel}` run it, so a floating panel and an open flyout stay open. The items of Object › Plug-ins
  that are named after a panel show it and hide it (`toggle: true`). The tests include
  `a_show_command_never_hides_its_panel` and `an_add_on_row_shows_and_hides_its_panel` in
  `crates/ui-egui/src/panel_docking/tests/reveal.rs`, `more_options_shows_the_properties_panel` in
  `crates/ui-egui/src/tests/taskbar.rs`, `more_options_never_hides_its_panel` in
  `crates/ui-egui/src/panels/properties/type_sections.rs`, `more_pathfinder_options_never_hides_its_panel` in
  `crates/ui-egui/src/panels/properties/tests.rs` and `ui_set_never_hides_the_panel_it_names` in
  `crates/ui-egui/src/control/tests.rs`.
- `ui.set` refuses an unknown name and a value of the wrong type before it sets anything, and it ends with the error of the
  first value that the app refuses, such as an unknown panel. `closePanel` closes an open flyout only when it is true.
  `ui_set_ends_at_the_first_value_it_refuses` in `crates/ui-egui/src/control/tests.rs` covers these cases.
- Marking a tool with `learn.locateTool`, and showing, making, copying, docking or floating a toolbar, leave the panels
  hidden while Shift+Tab hides them outside Full Screen Mode, since the toolbars and the strips torn off them stay on the
  screen. In Full Screen Mode Shift+Tab hides the floating ones too, and showing one of them shows the panels again.
  The tests include `learn_locate_tool_leaves_the_panels_hidden_by_shift_tab` in
  `crates/ui-egui/src/panels/learn/tests.rs`, `a_covered_strip_comes_to_the_front_while_shift_tab_hides_the_panels` and
  `a_strip_that_shift_tab_hides_in_full_screen_shows_with_the_panels` in
  `crates/ui-egui/src/panel_docking/tests/reveal.rs`, and `a_toolbar_shows_while_shift_tab_hides_the_panels` in
  `crates/ui-egui/src/custom_toolbars.rs`.
- Show or Hide Panels and Show or Hide Panels Except Tools, picked from a menu or the Command Palette, take effect in the next
  frame. A command that shows a panel before that frame keeps the panels in view. A command that shows a toolbar before it
  keeps them in view after Show or Hide Panels, which would hide the toolbar too. The tests are
  `a_show_command_cancels_a_hide_picked_from_a_menu` in
  `crates/ui-egui/src/panel_docking/tests/reveal.rs` and `showing_a_toolbar_cancels_a_queued_tab` in
  `crates/ui-egui/src/custom_toolbars.rs`.
