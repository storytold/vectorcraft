# CSS gradients with translucent stops look like the canvas

Browsers mix the colors of a CSS gradient premultiplied by their opacity (https://www.w3.org/TR/css-images-3/#coloring-gradient-line). The canvas mixes color and opacity each on its own. A gradient from red to a clear blue was therefore redder in the browser than on the canvas, by up to 64 of 255 levels on white or black.

The CSS of objects and CSS swatch libraries now add stops between two stops that differ in both color and opacity. Between the added stops, the browser's mix stays within half a color level of the canvas, before the file rounds its colors to 8 bits. Linear, radial, conic, diamond and repeating gradients get them in fills and borders. Added stops use the room left in a budget of 16,384 total stops, and object CSS warns when that budget reduces or prevents additions. A gradient that already has more than 16,384 stops keeps them all and gets none added. A swatch library saved as CSS has no warnings. Gradients whose stops share one color or one opacity are written as before.

Tests mix the written stops as CSS does and compare the result with the canvas's colors for linear, radial, conic and mirrored conic gradients, with an opaque and a translucent fill, and for a swatch library. They also check the stop limit.
