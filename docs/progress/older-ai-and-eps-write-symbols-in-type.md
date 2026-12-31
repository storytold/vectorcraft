# Symbols in type in older `.ai` files and EPS

- Saving an older-version `.ai` and exporting EPS write the symbols that type shows as inline graphics: their art is in the file where the type places it, on layers and in pattern tiles. When that art exceeds the object limit or is nested more than four levels deep, the symbols of that type are left out with a warning.
- The warning for symbols written as their art now also counts those in type and those in the tiles that fill the pieces of a clipping path.
- The warnings for hidden objects left out of an older-version `.ai` now also count the patterns that only the art of a brush or of an inline graphic paints with, and the symbols that only a hidden or transparent key of a blend shows.
