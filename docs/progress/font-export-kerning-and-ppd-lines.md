# Font kerning, CFF bearings and PPD line ends

Exporting a font skips the kerning check for glyph families that miss an artboard. A CFF font from which an empty contour is removed on import keeps its ink at the same place. In a printer's PPD file, a Windows line end counts as one line.
