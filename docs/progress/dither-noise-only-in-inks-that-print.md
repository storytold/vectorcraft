# Dithered gradients: noise only where there is ink

The noise of a dithered gradient fill leaves a channel alone where it has no ink: at full red, green or blue in an RGB image, and at zero in an ink image. White pixels of a dithered gradient stay white on the canvas and in PDF, SVG and PostScript files, and where the canvas draws the inks of a CMYK document, the noise adds none that the gradient does not have. Before, about one white pixel in eight was a level darker in each channel, and those pixels could get a faint ink when the image was converted to CMYK.
