A save as version 5 or lower warns when the document has settings that VectorCraft 0.27 and earlier do not know.

- The settings of type are a fill or stroke opacity below 100% that the characters draw with, and Line Breaking Options of Warichu that are not the default.
- The other settings are gradients with a Smooth midpoint off center, brushes that follow the width profile of their stroke, envelopes that bend their art and keep their stroke weight, blends with Fill to Stroke as Rings or Blend Stroke Edges, Repeaters and Repeater styles with a hex grid, mockups, paragraph styles with character attributes, and character styles that set an opacity, a Line Breaking Option or a PostScript font name. Each kind has a warning of its own.
- Every file version keeps the settings. VectorCraft 0.27 and earlier open the file without them and can drop them when they save it.
- `.ai` saves, packages, exports that carry the editing data, and saved symbol and brush libraries return the same warnings when that data is version 5 or lower. A linked document that a package writes again is named in its warning. The Package dialog puts the warnings in the status bar.
- The settings are found in the art, symbols, patterns, graph designs, graph labels, opacity masks and brushes. Type in a dynamic symbol also counts with the fill and stroke that an instance gives it. Gradients are also found in swatches and in graphic, character and paragraph styles.
- A test reads the names of the saved settings of objects, type, fills, strokes, gradients, blends, envelopes, Repeaters, graphs and text styles. It fails for a name that 0.27 does not know and that has neither a warning nor a written reason.

Tests

- `crates/format/src/lib.rs`: `late_character_settings_stay_in_version_5_and_are_reported`, `late_values_stay_in_version_5_and_are_reported`
- `crates/doc/src/late_fields.rs`: `every_setting_newer_than_0_27_is_reported_or_has_a_reason`
- `crates/doc/src/late_type.rs`: `type_counts_when_it_draws_with_a_late_setting`, `late_type_is_found_wherever_a_file_holds_type`, `type_counts_with_the_paint_a_symbol_instance_gives_it`
- `crates/doc/src/late_values.rs`: `an_object_counts_when_it_draws_with_a_late_setting`, `a_smooth_midpoint_is_found_wherever_a_document_holds_a_paint`, `a_style_counts_with_settings_of_its_own`
- `crates/engine-tests-files/src/tests/nativefile.rs`: `a_save_warns_of_type_opacity_that_earlier_apps_drop`, `a_save_warns_of_warichu_options_that_earlier_apps_drop`, `a_save_warns_of_see_through_type_in_a_stored_brush`, `a_save_warns_of_each_kind_of_setting_that_earlier_apps_drop`
- `crates/engine-tests-files/src/tests/package.rs`: `a_relinked_document_with_see_through_type_warns`
- `crates/engine-tests-draw/src/tests/mockup.rs`: `a_save_for_earlier_apps_warns_of_a_mockup`
- `crates/engine-tests-paint/src/tests/symbollib.rs`: `a_saved_library_warns_of_settings_that_earlier_apps_drop`
- `crates/engine-tests-paint/src/tests/brushlib.rs`: `a_saved_library_warns_of_a_smooth_midpoint_in_a_brush`
- `crates/ui-egui-tests-dialogs/src/dialogs/tests_package.rs`: `a_package_shows_the_warnings_of_its_document`
