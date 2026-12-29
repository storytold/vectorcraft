# SVG and CSS exports of the gradients of a CMYK document look like the canvas

The canvas of a CMYK document mixes the inks between the stops of a gradient. SVG and CSS exports wrote the stops alone, which a browser mixes in RGB, so the middle of a gradient between two process colors, or from a color to white, was often tens of levels off. They now add stops that follow the mixed inks, with the code that does this for two spot inks. SVG does it for linear, radial, conic and diamond gradients in fills, strokes, type and pattern tiles, along and across strokes, and in the images it writes for the other gradient methods, dither and contour gradients.

The exports add only as many stops as keep the colors within about one level. Where a straight mix of the display colors is that close already, the gradient is written as before. RGB documents are written as before too, and so is the art of opacity masks, which the canvas draws in display colors.

When an SVG opens again, a moved midpoint that got such stops beside it is ordinary stops, which look as on the canvas. The other midpoints open as midpoints.

Not yet: solid Gray and RGB colors of a CMYK document are written without the separation that the canvas shows them through (#16262), so a gradient that ends in such a color can show an edge beside a solid of it. A fade to transparent mixes with the art below in inks on the canvas and in RGB in a browser, as all transparency in a CMYK document does. On type, SVG writes conic gradients as linear gradients and diamond gradients as radial gradients.

Tests compare the canvas with the SVG opened again for process colors, tints, grays, rich black, paper white and an RGB color, with centered and moved midpoints, in each gradient kind and method, along and across strokes and in an opacity mask.
