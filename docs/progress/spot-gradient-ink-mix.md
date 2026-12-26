# Gradients between two spot inks show the inks printed over each other

A Classic gradient between two stops linked to different spot swatches now shows the first ink fading out under the second fading in, as the PDF export prints it. Halfway from an orange ink to a black ink, half of each covers the page. Before, the canvas mixed the two display colors evenly, which gave a darker and more saturated middle than the PDF.

In each channel, the light the two inks let through is multiplied. An RGB document multiplies display RGB, or CMYK amounts when both stops are CMYK or gray. A CMYK document works in its CMYK inks. Process plates printed with a stop mix evenly. Midpoints and opacity work as before.

The mix shows on the canvas and in raster exports for linear, radial, conic, diamond, contour and dithered gradients, gradients along and across strokes, pattern tiles, Separations Preview, the Eyedropper, and the gradient previews in the panels and in Swatch Options. A stop added between the two inks takes the color shown there. Gradients with a process color, an unlinked stop or one ink at both ends, and Freeform, Perceptual and hue gradients, draw as before. So do gradients between two spot swatches when one is named `Cyan`, `Magenta`, `Yellow` or `Black`, like a process plate. The gradients written to PDF and EPS files do not change. An image that a raster effect makes for such a file shows the mix, unless it keeps each spot ink on a plate of its own.

Not yet: SVG, CSS and metafile exports, Expand, transparency flattening, and mesh points with different spot inks mix the display colors evenly. So does an image that SVG, PDF, EPS and metafile exports write for the gradient itself, such as an SVG export's image of a dithered fill.

Tests cover the ink formula, the midpoint, opacity and process plates, the gradients that stay as they were, each gradient kind, CMYK ink planes, Separations Preview, kept art after a swatch's spot flag changes, the Eyedropper, added stops and the panel previews.
