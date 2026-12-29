# Images in SVG and version 7 .ai files of a CMYK document have the colors of the canvas

The canvas of a CMYK document draws a Gray, RGB or Lab color in the inks it separates into. The image that SVG export writes for a freeform gradient, and the RGB image that version 7 .ai export writes for a colorized image, had the colors themselves. A blue freeform gradient or colorized photo had another blue in the file than on the canvas.

- SVG: the image of a freeform gradient takes the inks of each pixel's color. Points in different color models mix in inks. Lab colors are separated in cells, at most 64 a side, and their inks are smoothed between the cells. Past the gradient's box, where a stroke can reach, the colors of the outer cells mix in inks.
- Version 7 .ai: a colorized image that is written as RGB pixels has the color that its inks show, and each tint of an opaque one is separated by itself. A partly clear pixel has that share of the inks on the paper.

Fills with a freeform gradient between CMYK colors, Gray 100% and files from RGB documents are written as before, and so is the art of opacity masks in SVG, which the canvas draws in screen colors. A pattern or symbol with a freeform gradient of Gray, RGB or Lab colors gets one definition for masks and one for other art when both use it.

EMF export draws freeform gradients with the same function as SVG export. Its Lab gradients are separated in cells over the gradient's box and no longer in cells over the part that the image shows.

The pixels of a partly clear gradient hold the color of its inks and its opacity, so an SVG or EMF viewer mixes them with the art below in RGB, while the canvas mixes inks.

Tests compare the SVG opened again with the canvas for RGB, Gray, Lab and mixed points, and check a symbol used in an opacity mask and outside it, and the pixels of a colorized image in Gray, RGB and Lab.
