# SVG and CSS exports of the solid colors of a CMYK document look like the canvas

The canvas of a CMYK document draws a solid Gray, RGB or Lab color in the inks it separates into. SVG and CSS exports wrote the color itself, so Gray 50% was #949494 on the canvas and #808080 in the file (#16262). They now write the color that the inks show, as they do for the stops of a gradient.

SVG does it for fills, strokes, type, pattern tiles, symbols, the pieces of gradient meshes and 3D objects, colorized images, and the colors of shadows and glows. CSS does it for backgrounds, borders, the color and outline of type, and shadows and glows.

Gray 100% stays #000000. RGB documents are written as before, and so is the art of opacity masks, which the canvas draws in display colors. A pattern or symbol with such a color gets one definition for masks and one for other art when both use it.

When an SVG saved without Preserve Editing opens again, these colors are the RGB colors that the canvas showed.

Tests compare the canvas with the SVG opened again for Gray, RGB and Lab fills, strokes and shadows, and for a pattern and a symbol used in an opacity mask and outside it. Others check type, a gradient mesh, colorized images and each CSS property.
