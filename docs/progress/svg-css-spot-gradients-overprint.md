# SVG and CSS exports of a gradient between two spot inks look like the canvas

Between two neighboring spot inks of a Classic gradient, the canvas shows the two inks printed over each other. SVG and CSS exports still wrote only the two stops, which a browser mixes evenly. They now add stops that follow the colors on the canvas in RGB and CMYK documents. SVG does this for linear, radial, conic and diamond gradients in fills, strokes, type and pattern tiles. CSS adds the stops to the gradients it exports and writes diamond gradients as radial gradients. Gradient paints on type and in pattern tiles are SVG only.

The exports add only as many stops as needed to stay within about one color level of the canvas. Between inks whose stops lie close together, the SVG has offsets with as many decimals as keep them apart, up to nine. When an SVG opens again, the added stops stand in for the midpoint between the inks. Midpoints elsewhere in the gradient still open as midpoints.

The canvas takes an opacity mask from the colors on screen, so two inks in a mask overlap in RGB in a CMYK document too. The SVG export writes a mask's gradient in those colors, and defines a pattern or symbol with such a gradient twice when it is used both inside and outside a mask.

Not yet: On type, SVG writes conic gradients as linear gradients and diamond gradients as radial gradients. Expand and transparency flattening mix the display colors evenly. In a CMYK document, a gradient with a process color at one end still mixes in RGB in the SVG and in inks on the canvas.

Tests compare each gradient kind on the canvas with the SVG opened again, in both color modes and with a moved midpoint, and check that few stops are added. For masks in a CMYK document they also cover gradients along a stroke and written as images, and a tile and a symbol shared with other art. Others cover a mirrored stroke, stops close together and a midpoint beside the two inks.
