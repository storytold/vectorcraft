# Aligned lines count the spaces typed at their end

Spaces typed before a paragraph's end or a forced line break now count in the width a centred or right-aligned line is aligned by, less the tracking after the last one. A centred line sits half their width left of where it did, and a right-aligned one ends them on its anchor or frame edge (`LineInfo::trailing` is then usually negative). The page of users' `.ai` files (used locally, never committed) sets them so: two centred headlines of point type that end with a space sat right of the page by half the space's advance (12.6 pt against 12.4 pt, and 21.0 pt against 21.0 pt). Area type and forced line breaks take the rule unverified. In area type the spaces count only as far as the frame has room.

Spaces at a wrap still hang past the line. A line of only spaces, a line with a tab among its typed spaces, a line whose last character hangs, justified, vertical and right-to-left lines and type on a path are unchanged. Desired word spacing scales a space's tracking with its advance.

Turning on Block keeps such type where it was, with any word gap. Convert To Point Type keeps each line where it was, though area type and point type count the spaces differently: the type moves by what the frame left out, or each paragraph's right indent takes it when the lines differ.

Tests: `tests::an_aligned_line_counts_the_spaces_typed_at_its_end`, and the engine's `point_type_that_ends_in_spaces_turns_into_block_where_it_was` and `area_type_whose_frame_cut_its_typed_spaces_short_converts_to_point_type_in_place`. Scores and estimates unchanged. (#13190)
