# Library tiles and fold line roles show gradients between two spot inks as they print

The tile of a gradient in a swatch library panel shows two neighboring spot inks printed over each other, as the document shows the gradient once it is added. The inks are the library's own spot swatches or, for a name the library has no global or spot color for, the active document's. A library spot swatch named like a process plate, such as Black, prints on that plate, unless the document gives the name to another swatch or a color group. The tile follows the document's color mode, its Spot Colors option and changes to those swatches.

In the Fold Lines panel, each role's thumbnail shows its swatch as the document's other paint previews do: spot inks printed over each other and, in a CMYK document, out-of-gamut colors as the nearest printable ones.

Tests cover a library that holds the inks, one saved without them, one whose swatch of an ink's name is a process color, one with a spot swatch named Black, and the role thumbnails.
