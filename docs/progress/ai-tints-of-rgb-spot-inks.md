# Tints of a spot ink defined in RGB open in the right color

A CMYK `.ai` file can hold spot inks defined in RGB, with CMYK values beside them. Such an ink opens in the CMYK values (#13740). Its tints were scaled from them too, so a blue went through lavender and black through a gray that is too dark. A tint is now the ink's RGB color mixed with white. A gradient from such an ink to white, to another tint of it or over another such ink goes through those tints, and its ends keep the inks' CMYK values.

The CMYK values that an `.ai` file writes beside a tint are the tint's own, not the ink's. They were read as the ink's and then scaled again, which made a flat tint far too light, and could give the swatch the tint's color.

How this is known: in the files I could check, the CMYK values beside each flat tint are those of the RGB mix, and the preview images stored in the files show the RGB mix along gradients to white and between two inks.

Not yet: a tint made after opening, and the tints of images and gradient meshes in such an ink and of a global process color defined in RGB, are still scaled from the CMYK values. The editing data of a saved `.ai` file holds only the CMYK color of such an ink. A gradient from such an ink to a process color other than white mixes in CMYK as before. PDF and EPS files still give the ink a CMYK alternate color, so a viewer shows its tints scaled from that. The plates are right.

Tests cover a tint before and after the ink in full and alone in the file, gradients to white, to a white ink and over a second ink, and the mix itself with a stop whose color was changed.
