# More tints of a spot ink defined in RGB are mixed from its RGB color

The tints of a spot ink that an `.ai` file defines in RGB are mixed from that color (#15996). Some were still scaled from the CMYK values beside it. These now take the RGB color too:

- new tints of an ink whose palette entry has CMYK values alone, when the art has a tint of it with the RGB values
- new tints of an ink that the document already has in the same CMYK color, after placing an embedded file with the RGB values. An RGB color that the document's own swatch has stays.
- the stop that the editing data of a saved `.ai` has for a moved midpoint between the ink and white, or between two of its tints
- the steps of a blend between two gradients in tints of the ink

A gradient mesh keeps the tints it has, in a saved `.ai` too. A mesh in the ink's CMYK tints was written there as its drawn look when the ink had an RGB color. The file now gives the ink in RGB for a mesh in its RGB tints and in CMYK for one in its CMYK tints, so both stay meshes, whatever was placed first.

Not yet: tints in an `.ai` file saved for version 7, and the steps of a blend between a gradient and a solid color, or between two solid tints.

Tests cover each of the four, and that an RGB color of the document's own is kept.
