# EMF, WMF, PICT, DXF, DWG, HP-GL and CMX exports of a CMYK document have the colors of the canvas

The canvas of a CMYK document draws a Gray, RGB or Lab color in the inks it separates into. These exports wrote the color itself, so Gray 50% was #949494 on the canvas and #808080 in the file. They now write the color that the inks show, as SVG and CSS exports do.

- EMF, WMF and PICT: fills, strokes, type, colorized images, and gradients written as one color.
- EMF: the images of gradients mix in the document's inks. Those of freeform gradients take the inks of each pixel's color; between Lab points they are worked out in at most 64 cells a side and smoothed.
- DXF, DWG and HP-GL: solid colors, the average of a gradient, the one color of a pattern, and in HP-GL the average of a gradient mesh.
- CMX: Lab colors, the one color of a gradient or pattern, and the look of a spot color. Gray and RGB colors stay in their own model, which the file holds.

Gray 100% stays #000000. RGB documents are written as before.

Tests compare fills, strokes and gradient images with the canvas, and check colorized images, averages, swatches, DXF colors and HP-GL pens.
