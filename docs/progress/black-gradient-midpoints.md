# A moved gradient midpoint between two blacks stays black ink

A Classic gradient between two grays, or between two CMYK colors of black ink alone, now has half of each one's black at a moved midpoint. PDF, `.ai` and EPS files and In-RIP Separations write it on the Black plate only, as Separations Preview and the printed plates show it. Before, the middle was mixed as a display color and separated into cyan, magenta, yellow and black (#15140).

CMYK documents draw the same middle on the canvas and in raster exports, and the Eyedropper, Expand and Flatten Transparency give it. In a PDF of a CMYK document, a gray stop next to a CMYK or RGB stop is black ink too, unless the file converts colors to RGB.

Midpoints between colors with other inks came later ([in inks too](cmyk-gradient-midpoints.md)). RGB gradients, Perceptual gradients and hue gradients are written and drawn as before. RGB documents draw as before on the canvas.

Not yet: a dithered gray gradient is still written to a PDF as an RGB image.

Tests cover the midpoint colors in both models, the gradients that stay as they were, the PDF and EPS shadings, the canvas of a CMYK document, the Eyedropper, Expand and Flatten Transparency.
