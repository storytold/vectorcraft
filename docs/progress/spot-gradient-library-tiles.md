# Library tiles, graphic style thumbnails and fold line roles show gradients between two spot inks as they print

The tile of a gradient in a swatch library panel shows two neighboring spot inks printed over each other, as the document shows the gradient once it is added. The inks are the library's own spot swatches or, for a name the library has no global or spot color for, the active document's. A library spot swatch named like a process plate, such as Black, prints on that plate, unless the document gives the name to another swatch or a color group, or holds a numbered copy of the ink, such as Black 2, and nothing named Black. The tile is drawn again when the document's color mode, its Spot Colors option or those swatches change. The stops keep the colors stored in the library, as they do in the added gradient.

The tile shows the gradient as a click on it adds it, without the library's other swatches. In a document that holds a copy such as Black 2 and nothing named Black, the gradient links to the copy. A gradient whose two swatches become one ink of the document that way shows an even mix. Adding the library's Black together with the gradient gives the document a swatch named Black, and that gradient prints on the black plate.

In the Graphic Styles panel, the thumbnail and the large preview of a document's style show a gradient between two of the document's spot inks printed over each other. This covers the style's fills and strokes and the art of the patterns and brushes it paints with. The thumbnail is drawn again when the document's spot inks or its Spot Colors option change.

In the Fold Lines panel, each role's thumbnail shows its swatch as the document's other paint previews do: spot inks printed over each other and, in a CMYK document, out-of-gamut colors as the nearest printable ones.

Tests cover a library that holds the inks, one saved without them, one whose swatch of an ink's name is a process color, one with a spot swatch named Black, graphic styles in RGB and CMYK documents, and the role thumbnails.
