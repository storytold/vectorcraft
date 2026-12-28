# A moved gradient midpoint between CMYK colors mixes their inks

A Classic gradient between two CMYK colors, or between a gray and a CMYK color, now has half of each one's inks at a moved midpoint, as it has with the midpoint in the center (#16173). Before, the middle was mixed as a display color and separated: from C 100 to Y 100 it was C 50 Y 50 with the midpoint at 50%, and C 56 Y 82 at 49%.

PDF, `.ai` and EPS files, In-RIP Separations and the canvas of a CMYK document now show the amounts that Separations Preview and the printed plates already had. Flatten Transparency, Expand and the Eyedropper give them too. It covers fills, strokes with the gradient within them, and gradients with more than two stops. Freeform gradients have no midpoints.

Midpoints next to an RGB or Lab color stay a display mix, and so do Perceptual and hue gradients. So does the art of an opacity mask, which the canvas draws in screen colors. The canvas of an RGB document draws as before. Its PDF mixes the inks between CMYK colors, and mixes as the canvas where the gradient also has a gray or a color of another model. Gradients along or across a stroke are written and drawn in slices, which still mix as display colors, with any midpoint. SVG export still writes RGB stops.
