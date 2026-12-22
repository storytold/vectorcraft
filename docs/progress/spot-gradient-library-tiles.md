# Library tiles, graphic style thumbnails and fold line roles show gradients between two spot inks as they print

The tile of a gradient in a swatch library panel shows two neighboring spot inks printed over each other, as the document shows the gradient once it is added. The inks are the library's own spot swatches or, for a name the library has no global or spot color for, the active document's. A library spot swatch named like a process plate, such as Black, prints on that plate, unless the document gives the name to another swatch or a color group. The tile is drawn again when the document's color mode, its Spot Colors option or those swatches change. The stops keep the colors stored in the library, as they do in the added gradient.

One case differs from the added gradient: the document holds a numbered copy of the library's ink, such as Black 2, but nothing named Black. Adding the gradient alone links it to the copy, and the tile shows it as added together with the library's Black.

In the Graphic Styles panel, the thumbnail and the large preview of a document's style show a gradient between two of the document's spot inks printed over each other. This covers the style's fills and strokes and the art of the patterns and brushes it paints with. The thumbnail is drawn again when the document's spot inks or its Spot Colors option change.

In the Fold Lines panel, each role's thumbnail shows its swatch as the document's other paint previews do: spot inks printed over each other and, in a CMYK document, out-of-gamut colors as the nearest printable ones.

Tests cover a library that holds the inks, one saved without them, one whose swatch of an ink's name is a process color, one with a spot swatch named Black, graphic styles in RGB and CMYK documents, and the role thumbnails.
