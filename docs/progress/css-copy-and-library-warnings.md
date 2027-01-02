# Copied CSS and CSS swatch libraries report their warnings

Copy Selected Style in the CSS Properties panel (`css.copy`) returns the `warnings` and the `skipped` count of the CSS it copies. When there are warnings, the status bar shows the first one and how many there are, as it does after an export. Before, only the panel, `css.selection`, `css.generate` and `css.export` gave them. A copy whose rules refer to pictures of rasterized art also warns that only an export writes those pictures.

A swatch library saved as CSS holds at most 16,384 stops for a gradient, or as many as the gradient has of its own. When a gradient needs more for its midpoints, its Perceptual or hue curve, its overprinted spot inks, its translucent stops or its repeats, `swatch.library.save` names the swatch in `warnings`. The status bar shows the warning when the CSS is saved to a file or into the user library folder, through the command or the Save Swatch Library dialog. The CSS of objects now also warns when the repeats of a conic gradient leave out stops. An object that is written as a picture no longer adds warnings about the CSS it would have had.

Tests cover each cause of the swatch library warning, a gradient that stays within the limit, the status bar after a copy and after both ways to save a library, and the conic warning.
