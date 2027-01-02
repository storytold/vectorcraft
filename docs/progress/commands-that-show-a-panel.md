- A command that opens a panel to work in, such as `ui.retype`, `edit.colorSettings {}` or `window.learn {show: true}`,
  brings the panel into view also when it is open already. An open flyout that can lie over the panel closes: one over a
  floating panel, or one over a docked column between its icons and the canvas. In a narrow window, one that reaches over
  a panel docked on the other side of the canvas closes too, and one that reaches only another group of that column stays
  open. A floating panel comes in front of the others, and a group minimized to its title bar opens. Tests:
  `a_command_shows_its_floating_panel_over_an_open_flyout`, `the_flyout_closes_for_a_docked_panel_under_it`,
  `a_flyout_over_the_dock_across_a_narrow_canvas_closes`, `a_flyout_over_another_group_of_the_column_stays_open`,
  `a_flyout_across_the_canvas_closes_once_both_are_drawn` and `a_command_opens_the_minimized_group_of_its_panel` in
  `crates/ui-egui/src/panel_docking/tests/reveal.rs`.
- While Tab or Shift+Tab hides the panels, a double-click on a tool whose options are in a panel, and a link of the
  Control bar that opens a panel, show the panels again with that panel in view, and the first of the tool's options
  takes the keyboard. Focus Selection Properties (`window.focusSelectionProperties`) gives the Rotate field the keyboard
  in the same way. Tests: `double_clicking_the_corner_tool_opens_its_panel_at_the_radius` and
  `double_clicking_the_corner_tool_opens_the_flyout_that_shift_tab_closes` in
  `crates/ui-egui/src/panel_docking/tests/tool_options.rs`, and
  `a_control_bar_link_shows_its_panel_while_shift_tab_hides_the_panels` and
  `a_focus_request_waits_for_the_panel_its_command_shows` in `reveal.rs` beside it.
- In Full Screen Mode, the panels that Shift+Tab hides beside the bars count as hidden. The Window menu shows those
  panels when you select their rows, and `window.panels.peek` says that no window edge shows them there. Test:
  `a_command_shows_the_panels_that_shift_tab_hides_in_full_screen` in the same `reveal.rs`.
- Presentation Mode and Full Screen Mode stay on when such a command runs. Its panel shows when the mode ends, and in
  Full Screen Mode also once Tab shows the panels. Test:
  `a_panel_shown_in_a_full_screen_mode_is_drawn_once_the_panels_are` in the same `reveal.rs`.
- When several such commands run while the dock draws, as the steps of an action can, the panel of the last one is in
  front of its group, also when an earlier one closed that panel or minimized the group. Test:
  `the_last_command_of_a_pass_has_its_tab_in_front` in the same `reveal.rs`.
- Resetting the workspace opens the flyout that the workspace was saved with, also right after a command that shows a
  panel under the flyout. Test: `a_reset_keeps_the_flyout_it_opens` in the same `reveal.rs`.
- A click on a tab of an open flyout leaves the keyboard focus where it is, and no control of the panel that it shows
  takes the focus. Tests: `a_click_on_a_tab_of_a_flyout_leaves_the_keyboard_alone` and
  `a_click_on_a_tab_of_a_flyout_focuses_nothing_in_it` in the same `reveal.rs`.
- `ui.flattenerPreview` shows Flattener Preview also when the panel is closed, and refuses an unknown setting and one of
  the wrong type. Object › Pattern › Make and Edit Pattern, and Swatch Options of a pattern swatch, show Pattern Options
  also when it is closed. Tests: `flattener_preview_and_pattern_options_open_when_they_are_closed` in the same
  `reveal.rs`, and `a_wrong_setting_is_refused` in `crates/ui-egui/src/panels/flattener_preview.rs`.
