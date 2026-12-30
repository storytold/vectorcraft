# Expanded gradients keep their spot inks

Object › Expand of a gradient, and Outline Stroke of one along or across a stroke, leave its spot inks on their plates. The shapes and mesh points used to be plain colors without a link to a swatch, so they printed in cyan, magenta, yellow and black, and between two inks they showed other colors than the gradient.

- Between tints of one swatch, and between a tint and paper white, each shape or mesh point is a tint of that swatch. A global process swatch keeps its link only where the tint has the color of the gradient, within a color level. A Perceptual gradient or a Lab color that fades on screen has other colors in between, and they are kept without the link.
- Between two spot inks, each ink has its own part (steps or a mesh) in the clip group, and the upper part multiplies over the lower one. This shows the inks printed over each other, as the canvas shows the gradient, and each ink prints on its own plate. Translucent stops become an opacity mask over the parts, and over a mesh of a spot ink.
- Between a spot ink and process colors, a step is filled with a gradient that has the same stop at both ends, as Flatten Transparency does, since only a gradient's stop holds a spot ink with process inks. Expand counts such a fill as a flat color.
- A mesh point holds one ink or process colors. A mesh that needs a point with both, as with a moved midpoint, translucent stops or in a radial gradient, gets two parts. The colors in between then look a little different, and Expand warns. It warns the same way for the spot inks of a Perceptual gradient, whose steps are tints, and for an ink that fades on screen in other colors than its tints, such as one defined in Lab, whose tints mix in Lab. Two inks that mix on screen in other colors than printed over each other, such as two Lab inks, give that warning too.
- The steps of a gradient that overprints lie side by side where the inks change, so the ink of one doesn't show through the next. Where the next step prints the same inks, a step goes on 1 pt under it, so the art below doesn't show at their edges. It isn't more because a plate keeps the darker of two overprinting tints. One that prints nothing, as where an ink has faded out, still lets the inks below it print: it is a gradient of 0% of a swatch, since Discard White Overprint makes paper white knock out. PostScript plates leave it out, so the same ink below it stays too. Where two inks mix over one of the same inks, the upper part adds its ink to that below, where the gradient replaces it.
- Freeform gradients, gradients mixed around the hue wheel and those that mix Registration with other colors become process colors as before, now with a warning.

Midpoints mix the inks: half of each at the midpoint.

Flatten Transparency with Convert All Strokes to Outlines, and an export that flattens with it, keep one opaque set of meshes in the colors the canvas shows, since nothing flattens the outlines after that. Two inks become process colors there, with a warning, in an export only for a stroke on its pages. Expand Appearance and Flatten Transparency give the same ink warnings as Expand.

Not yet: Create Gradient Mesh and the live Outline Stroke effect mix the display colors between two inks. In an RGB document, PDF/X-1a and EPS export turn the multiplied parts into process colors, with a warning, because flattening keeps no two spot inks in one area there.

Tests: `crates/engine-tests-files/src/tests/printplates.rs` and `crates/color/src/gradient/links.rs`.
