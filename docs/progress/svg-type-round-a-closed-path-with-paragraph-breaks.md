# Type round a closed path with paragraph breaks in SVG

SVG export writes type once round a closed path as outlines, with a warning, when a paragraph break has type after it, or when the line is centered or right-aligned and a break ends the text. A `<textPath>` writes the break as a space, for which type on a path leaves no room, so the type would move. Left-aligned type that only ends in a break stays text, and so does type with paragraph breaks on an open path. Test: `text_of_two_paragraphs_once_round_a_closed_path_is_outlined` in `crates/svg/tests/it/roundtrip.rs`.
