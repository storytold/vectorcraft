# Strokes in a pattern that an envelope bends scale with the pattern

An envelope with Distort Pattern Fills bends a scaled pattern as the canvas draws the same pattern without the envelope. The strokes, dashes and effects in the tile scale with it, a tile stretched in one direction stretches its strokes and round corners, and patterns inside the tile move and scale with it. This also applies to brushed strokes, to strokes in opacity masks, and to the art of symbols in the tile. Type in the tile keeps live strokes, at the scaled weight, unless the tile is stretched or sheared. Not yet: in a tile stretched in one direction, raster effects and brushed strokes, and strokes with a gradient along or across them under an envelope with effects of its own, scale by the mean of the two scales.

Tests cover solid and dashed strokes, brushed strokes and type, uniform and uneven scales, opacity masks, nested patterns, live corners, and the precision of outlines in a much enlarged tile.
