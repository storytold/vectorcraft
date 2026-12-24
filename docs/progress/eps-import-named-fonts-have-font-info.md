# EPS import: fonts the file only names have a FontInfo

Some programs read `UnderlinePosition` and `UnderlineThickness` from a font's `FontInfo` to underline type. A font that an EPS only names had none, so the import stopped there and left out what followed (#14528).

Such a font now has a `FontInfo` with its names and the underline, slant and pitch of the font its type is set in, installed or standing in for it. PostScript gives the middle of the underline, so the top that font files give is moved down by half its thickness. A font without an underline of its own gets the one of the standard fonts.
