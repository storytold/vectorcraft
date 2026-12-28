- With `textAs: "outlines"`, type that only clips in a clip group within a painted clipping path becomes outlines at any depth.
- A copy of a named instance of a variable font whose `OS/2` table is missing or too short gets the weight, bold and italic style and average width of that instance.
- A joiner after a letter that the font draws composed with its accent shows no box. Missing glyph protection counts the marks that follow a changed mark.
- A document that is saved refreshes only the placements whose own link leads to it, also in symbols, and on Windows in any letter case.
- A document cut out for export keeps every swatch and pattern when an installed plug-in effect returns its own paints, and the packaging roles of a spot swatch that stays for a linked image's preview.
- Hidden guides of an imported `.cdr` drawing leave the room and the number of guides to what is shown.
- The raised copy of a blend too large to compare is not matched to another blend. An operation then raises none of the members of that group.
- Saved options written as a list, and choices written as an object, are reported as unread.

Tests: `stroked_type_that_only_clips_in_a_layer_painted_whole_becomes_outlines`, `a_named_instance_without_an_os2_table_is_embedded_with_its_own_weight`, `a_joiner_after_a_composed_letter_shows_no_box`, `a_mark_changed_before_another_joins_the_letter_that_has_both`, `a_save_refreshes_only_the_symbols_whose_link_leads_to_the_saved_file`, `a_plug_in_effect_that_paints_keeps_every_swatch_and_pattern`, `hidden_guides_leave_the_room_to_the_shapes_shown`, `a_hidden_guide_path_without_room_leaves_its_place_to_a_ruler_guide`, `a_blend_too_large_to_compare_refuses_the_copies_of_all_members`, `a_blend_too_large_to_compare_leaves_a_group_its_copy`, `saved_options_in_a_list_and_choices_in_an_object_are_not_read`.
