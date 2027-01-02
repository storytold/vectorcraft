# Picks and drags keep their target

- Direct Selection: a Shift-click on a corner or an edge of an area type's frame that adds the type to other selected objects now joins the mesh points picked before to the selection, as a Shift-click on any other art does. A later drag of the selection moves those points and leaves the rest of the mesh.
- Eyedropper: arming `paint` or `freeformPoint` ends a pick for Key Color in Brush Options or for Ignore Color in Image Trace, so the next click goes to the pick armed last.
- Backquote that goes down in the frame a drag would leave for another app, or show the document of the tab it rests on, keeps the move of the patterns in its document.
- The notes of a drag into another app no longer replace a status message set while the drag ran.
- Tool plug-ins: the state a `hoverEnd` returns after a stopped tool is chosen again reaches the next press.

Tests: `a_shift_click_on_a_type_frame_joins_the_mesh_points_when_it_adds_the_type`, `a_paint_pick_replaces_the_key_color_pick`, `a_paint_pick_replaces_the_sampler_and_takes_the_next_press`, `the_paint_option_samples_one_color_then_switches_back`, `backquote_in_the_frame_the_system_takes_the_art_keeps_the_move`, `a_pattern_move_over_a_tab_does_not_show_its_document`, `the_notes_of_a_dropped_drag_show_in_the_status_bar` and `a_hover_end_of_a_restarted_tool_keeps_its_state_for_the_press`.
