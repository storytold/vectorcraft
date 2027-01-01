- AppleScript commands and agents' requests open, save, export and close documents while the Update available or the Check
  for Updates dialog is open. The dialog stays open for the person. AppleScript commands that open, write, close or
  change to a document still fail while any other dialog or popup is open. Tests:
  `documents_open_save_and_close_behind_the_update_notice` and `a_dialog_beside_the_update_notice_stops_commands` in
  `crates/ui-egui/src/apple_events/tests.rs`,
  `a_program_shows_an_open_file_and_reopens_a_closed_one_behind_the_update_notice` in `crates/ui-egui/src/tests/home.rs`, and
  `only_a_requests_files_open_behind_the_update_notice` in `crates/ui-egui/src/opening/tests.rs`.
- When the settings no longer let agents control the window, a running script that an agent or an AppleScript command started
  stops at its next step, and the documents go back to their state before it. A script that the person started goes on. Tests:
  `turning_agent_control_off_stops_the_scripts_that_an_agent_started` in `crates/ui-egui/src/agents/tests.rs` and
  `a_running_script_stops_when_other_programs_may_no_longer_use_the_window` in `crates/ui-egui/src/apple_events/tests.rs`.
- At most 100 AppleScript commands wait for an app that is not ready. The ones that come after those fail with an error that
  says to send them again later. Test: `a_fixed_number_of_events_wait_for_the_app` in `crates/ui-egui/src/apple_events/tests.rs`.
- Under automation read roots, an error that echoes an unreadable folder supplied to `prefs.set` shows only its last
  component. A JavaScript Files dialog reply shows an unreadable selected file by its file name. Errors also show only
  the file name when they echo an unreadable path sent with surrounding spaces or, on Windows, with colon separators. Tests:
  `a_refused_folder_preference_is_named_by_its_last_part`, `a_file_selected_in_javascript_files_is_a_sent_path` and
  `an_error_hides_the_folders_of_a_sent_path_however_it_is_written` in `crates/ui-egui/src/control/tests.rs`.
- Headline numbers unchanged.
