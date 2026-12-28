# SVG and CSS exports of a gradient between two spot inks look like the canvas

Between two neighboring spot inks of a Classic gradient, the canvas shows the two inks printed over each other. SVG and CSS exports still wrote only the two stops, which a browser mixes evenly. They now add stops that follow the colors on the canvas, for linear, radial, conic and diamond gradients, in fills, strokes, type and pattern tiles, in RGB and CMYK documents.

The file gets only as many stops as it needs to stay within about one color level of the stops the canvas draws with. The midpoint between two such inks is then written as those stops, so an SVG opened again has the stops and not the midpoint. A midpoint elsewhere in the gradient still opens as a midpoint.

The canvas takes an opacity mask from the colors on screen, so two inks in a mask overlap in RGB in a CMYK document too. The SVG export writes a mask's gradient in those colors, and defines a pattern or symbol with such a gradient twice when it is used both inside and outside a mask.

Not yet: Expand and transparency flattening mix the display colors evenly. In a CMYK document, a gradient with a process color at one end still mixes in RGB in the SVG and in inks on the canvas.

Tests compare each gradient kind on the canvas with the SVG opened again, in both color modes and with a moved midpoint, and check that few stops are added. Others cover a mask in a CMYK document, a pattern and a symbol used inside and outside a mask, a mirrored stroke, stops close together and a midpoint beside the two inks.
