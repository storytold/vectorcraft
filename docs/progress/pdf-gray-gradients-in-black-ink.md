# PDF export: more gradients keep their grays in black ink

- In an RGB document whose colors are converted to a CMYK destination, as PDF/X-1a converts them, a gradient between a gray and another color keeps the gray in black ink alone. A CMYK stop has the inks it has as a solid color, and in a fill a moved midpoint between a gray and a CMYK color mixes their inks, as in a CMYK document. Before, such a gradient went through RGB, which gave the gray four inks.
- A dithered gradient between grays, a Contour one too, is written as a gray image in every PDF. Before, it was one only in PDF/X-3 and PDF/X-4 files with plain CMYK colors, and an RGB image in others, because dither's noise differed between red, green and blue. The gray levels are those of solid grays, also when colors are converted to an RGB destination. A file that tags grays with a profile, as PDF/A does, tags this image too.

Opacity mask art is written as before. A gradient between a gray and another color that is drawn as an image, as a Contour one or one with Dither is, is still written in RGB and separated from there, unless one with Dither overprints.

Tests cover the stops, a moved midpoint, a repeating gradient, an opacity mask, and dithered linear and Contour gradients in both color modes.
