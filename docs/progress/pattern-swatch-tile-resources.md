# Pattern swatch tiles follow the swatches, patterns and symbols their art uses

The Swatches panel draws a pattern swatch's tile again when something the pattern's art uses changes while the art itself stays as it is: a swatch that becomes or stops being a spot ink (a gradient between two spot inks shows them printed over each other), another pattern, a symbol, a symbol's 9-slice guides, a brush or an image. A change of a swatch the pattern does not use keeps the tile.

Tests cover a gradient in the pattern's own art, in a nested pattern and in a symbol, and the panel after Swatch Options turns a spot color into a process color.
