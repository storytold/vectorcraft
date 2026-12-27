# EPS import: fonts the file only names list their glyphs

MATLAB's older EPS files look a letter up in the `CharStrings` of each font before they set any type, to find the fonts that take a Latin encoding. A font that an EPS only names had no `CharStrings`, so the import stopped at the first label and left out the curves, labels and titles after it (#14324).

Such a font now has the entry, with the names of the characters that the font its type is set in has. Fonts named Symbol list only the Symbol font's own characters, Zapf Dingbats its ornaments, and other dingbats fonts only the space, also when a Latin font stands in for them. A name the import can't set type by isn't listed. The entries are empty strings, not glyph programs.

Programs that find a glyph in the list may then show it by name. `glyphshow` now sets the character that the name says (`/Agrave` is À, and `/alpha` in Symbol is α) or, in a font the file carries, that font's glyph of the name. It set such names as two or three wrong characters.
