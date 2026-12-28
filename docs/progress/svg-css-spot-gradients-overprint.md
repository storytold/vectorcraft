# SVG and CSS exports of a gradient between two spot inks look like the canvas

Between two neighboring spot inks of a Classic gradient, the canvas shows the two inks printed over each other. SVG and CSS exports still wrote only the two stops, which a browser mixes evenly. They now add stops that follow the colors on the canvas, for linear, radial, conic and diamond gradients, in fills, strokes, type and pattern tiles, in RGB and CMYK documents. In the art of an opacity mask, the inks mix in the colors on screen in both, as the canvas takes a mask from those. A pattern tile or symbol with such a gradient that a CMYK document uses in a mask and outside one is written once for each.

The file gets only as many stops as it needs to stay within about one color level of the stops the canvas draws with. Between inks whose stops lie close together, the SVG has offsets with as many decimals as keep them apart. The midpoint between two such inks is then written as those stops, so an SVG opened again has the stops and not the midpoint. In a CMYK document whose gradient has RGB or Lab stops, that goes for its other midpoints too.

Not yet: Expand and transparency flattening mix the display colors evenly. In a CMYK document, a gradient with a process color at one end still mixes in RGB in the SVG and in inks on the canvas.

Tests compare each gradient kind on the canvas with the SVG opened again, in both color modes and with a moved midpoint, and check that few stops are added. For masks in a CMYK document they also cover gradients along a stroke and written as images, and a tile and a symbol shared with other art.
