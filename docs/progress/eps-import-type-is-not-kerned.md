# EPS import: type is as wide as in the file

PostScript's `show` moves by each character's width and never kerns. The import set type in a font the EPS only names with that font's kerning, so lines came out shorter than in the file, and text measured with `stringwidth` or followed by more text was off (#14328).

Such type now takes a Kerning of 0 when its font would kern any of it, and `stringwidth`, `charpath` and the current point use the same plain widths. Type that its font has no kerning for stays automatic, as in PDF import. Letters that the file places one by one stand where they did: those placed as the font kerns them keep the automatic kerning, with no tracking.

Fonts that the file carries already used their own widths.
