- Retype keeps the fonts a letter of an image's other ink matched first when their
  comparisons run out before all the fonts are compared again. A command that searches
  the installed fonts doesn't take the result of a search without them, nor the other
  way around. Tests: `a_letter_keeps_its_earlier_matches_after_those_of_other_fonts` in
  `crates/engine/src/cmd/retype_inks_tests.rs` and
  `traced_image_cache_is_single_use_and_rejects_changed_inputs` in
  `crates/engine/src/cmd/retype_tests.rs`.
