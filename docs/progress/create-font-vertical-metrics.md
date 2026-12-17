# Create Font vertical metrics

Create Font edits font ascender, descender, line gap, cap height, x-height,
and space advance. It displays the resulting line height and saves these
settings with the drawing. An unset cap height or x-height takes the top of
the `H` or `x` glyph in binary fonts.
Binary fonts give regular and nonbreaking spaces the same advance, and Suggest
Kerning does not report either space as unmapped.
UFOZ omits Windows ascent or descent when the value exceeds 65,535 font units.
Create Font reports the omission in the status bar and in the panel of the
drawing that was exported.
