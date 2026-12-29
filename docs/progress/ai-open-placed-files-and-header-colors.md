When an `.ai` file or an EPS with a placed file in a group opens, and the page draws that file in its other possible box outside the group, the group takes that page art too. It does so only when the file's own box holds no page art, and never for a file that is hidden or clipped. These are VectorCraft's own rules. Test: `a_group_takes_page_art_from_the_other_box_of_its_placed_file`.

Blank type in a static symbol keeps its place as an empty group when an instance has overrides, which name the symbol's objects by their places. Test: `blank_type_keeps_its_place_in_a_static_symbol_with_overrides`.

A custom color in the file's header whose name no line ends is left out alone, and the colors in the `%%+` lines after it are read. Test: `header_strings_without_an_end_are_left_out`.
