# Tints of a spot ink defined in RGB open in the right color

A CMYK `.ai` file can hold spot inks defined in RGB, with CMYK values beside them. Such an ink opens in the CMYK values (#13740). Its tints were scaled from them too, so a blue went through lavender and black through a gray that is too dark. A tint is now the ink's RGB color mixed with white, in art, type, gradient stops and gradient mesh points. A gradient from such an ink to white, to another tint of it or over another such ink goes through those tints, and its ends keep the inks' CMYK values.

The document keeps the ink's RGB color with its swatch, so a tint made after opening is mixed from it too: in the Color panel, Swatch Options, the Gradient panel, a merged, renamed or copied swatch, and art pasted into another CMYK document or placed there from an embedded file. The RGB color no longer counts once the swatch gets another color, is no longer a spot color or is in an RGB document.

The editing data of a saved `.ai` file now holds the RGB values of an ink whose tints are mixed from them, so the tints open again as they were. A gradient mesh whose points hold CMYK tints of such an ink is written there as its drawn look, with a warning, as its points would open in the RGB tints.

The CMYK values that an `.ai` file writes beside a tint are the tint's own, not the ink's. They were read as the ink's and then scaled again, which made a flat tint far too light, and could give the swatch the tint's color.

How this is known: in the files checked, the CMYK values beside each flat tint are those of the RGB mix, and the preview images stored in the files show the RGB mix along gradients to white and between two inks.

Not yet: the tints of images colored with such an ink, those that Recolor Artwork makes, and those of a global process color defined in RGB are still scaled from the CMYK values. So are new tints of a swatch that comes from an `.ai` file opened as a library, or with a linked file that is expanded or embedded later, the steps of a blend between two gradients, tints in an `.ai` file saved for version 7, and the midpoint of a gradient with a moved midpoint in the editing data. A gradient from such an ink to a process color other than white mixes in CMYK as before. PDF and EPS files still give the ink a CMYK alternate color, so a viewer shows its tints scaled from that. The plates are right.

Tests cover a tint before and after the ink in full and alone in the file, gradients to white, to a white ink and over a second ink, the mix itself with a stop whose color was changed, mesh points, tints chosen after opening, moved stops, renamed, copied, merged, pasted and placed swatches, graphic styles and paths with several fills, and a file saved and opened twice.
