# Long clipping paths with a fill in PDF files without soft masks

A long clipping path with a fill is now written in parts in a PDF 1.3 file and in a job printed with a transparency flattener preset, as one without a fill is (`pdf-long-clipping-path-in-parts.md`). Before, its fill kept it whole there, and a renderer that draws only a part of a long path left out some of its art.

- The fill of the clipping path is painted once below the art, in parts of its own.
- The fill of clipping type is drawn in the whole path, because it can paint outside it. So is a fill with an effect, and one with a contour gradient that goes around the path.
- The art that keeps a clipping path whole is the same as before: other gradients, patterns, type, meshes, symbols, effects and brushes, or more than 16,384 objects drawn over all the parts.

Tests: `crates/pdf/src/tests/long_clip.rs`.
