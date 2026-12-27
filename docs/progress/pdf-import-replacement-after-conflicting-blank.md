- PDF import keeps the replacement text of a span on its invisible glyph when a painted
  blank before the visible glyph conflicts with a character the kept font already holds.
  The text was lost where the visible glyph has the place of the invisible one. Test:
  `a_conflicting_visible_glyph_leaves_the_replacement_in_invisible_type` in
  `crates/pdf/src/tests/actual_text.rs`.
