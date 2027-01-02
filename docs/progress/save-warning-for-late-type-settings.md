A save as version 5 or lower warns when the document has type with settings that VectorCraft 0.27 and earlier do not know.

- The settings are a fill or stroke opacity below 100% that the characters draw with, and Line Breaking Options of Warichu that are not the default. Every file version keeps them. VectorCraft 0.27 and earlier open the file without them and can drop them when they save it.
- `.ai` saves, packages and exports that carry the editing data return the same warnings when that data is version 5 or lower. A linked document that a package writes again is named in its warning.
- The type is found in the art, symbols, patterns, graph designs, graph labels, opacity masks and brushes, and in dynamic symbols with the fill and stroke that an instance gives them.

Tests

- `crates/format/src/lib.rs`: `late_character_settings_stay_in_version_5_and_are_reported`
- `crates/doc/src/late_type.rs`: `every_character_setting_newer_than_0_27_is_reported_or_has_a_reason`, `type_counts_when_it_draws_with_a_late_setting`, `late_type_is_found_wherever_a_file_holds_type`, `type_counts_with_the_paint_a_symbol_instance_gives_it`
- `crates/engine-tests-files/src/tests/nativefile.rs`: `a_save_warns_of_type_opacity_that_earlier_apps_drop`, `a_save_warns_of_warichu_options_that_earlier_apps_drop`, `a_save_warns_of_see_through_type_in_a_stored_brush`
- `crates/engine-tests-files/src/tests/package.rs`: `a_relinked_document_with_see_through_type_warns`
