# Long paths in PDF files

Some PDF renderers draw a path within a limit of about four million pixels along its outline and drop the end of a longer one. At high resolutions, such a renderer leaves out whole areas of a long fill or stroke, and of the art under a long clipping path. A detailed trace or a hatch can have such a path, and so can the image that Flatten Transparency makes of a detailed page.

PDF export and File › Print write a path whose outline is longer than 125,000 pt, counted across and down the page where the page shows the path, in several parts. Each part is within the limit up to 2400 dpi. Neighboring parts overlap, by at least 4 pt for fills and clipping paths, so no paper shows between them. Within the overlap, a viewer that antialiases draws the edges of the path a fraction of a pixel heavier. The lengths are VectorCraft's own.

- A fill with an opaque color, or an opaque linear or radial gradient, is painted once for each part.
- A stroke with such a paint is painted as several strokes. The outline of a stroke goes along both sides of its path. A contour that is too long for one stroke is cut into pieces that run over each other, and the joins, caps and dashes stay where they are.
- An opaque image that is alone in a clipping path is drawn once for each part of the path. When the path is short around the image, there is one part. The file holds the image once.
- Other fills and strokes are painted once, through a soft mask that holds the parts: those that would show where parts overlap (with opacity, a blend mode, a gradient with see-through stops or a pattern), and those whose gradient is drawn as art in a clipping path (a diamond, freeform or dithered gradient, or a linear or radial one that repeats or reflects).
- Other art in a clipping path is drawn once, through a soft mask of the path's parts: art with see-through pixels, opacity, a blend mode, an effect, an opacity mask or a color of its own, distorted images, several objects, and a clipping path with a fill. The clipping path of a stroke aligned to the inside or the outside of its path is written the same way.

The image can be in one more clipping path inside the first one, as when Flatten Transparency also clips an opaque image to the pixels its art paints. Each part is then in both paths, and neither is longer than the limit in it, so the gaps in the art stay open. A mask is used instead when the inner path has a fill or a stroke, or its group has opacity, a blend mode, an effect or an opacity mask, is isolated or is a knockout group.

A soft mask is transparency, so in a CMYK document a page with one is put in a page group that blends in CMYK, as a page with other transparency is.

A PDF 1.3 file has no soft masks. A job printed with a transparency flattener preset gets none for its long paths either, except on a page where the flattener leaves transparency, such as an image with see-through pixels or an overprint on a plate. Without masks, every fill and stroke is opaque there and is painted in parts, except where its gradient is drawn as art in a clipping path, which stays whole. In a clipping path, opaque images and paths that are filled and stroked with colors and plain linear or radial gradients are drawn again for each part. The fill of the clipping path is painted once below them, in parts of its own. The fill of clipping type, and one with an effect or a contour gradient that goes around the path, is drawn in the whole path, because it can paint outside it. The clipping path stays whole when it holds other gradients, patterns, type, meshes, symbols, effects or brushes, or when more than 16,384 objects would be drawn over all the parts. Long clipping paths inside one another count toward the same 16,384.

In every file, a path stays whole:

- When it needs more than 128 parts, or an area twice as wide as the overlap is still too dense to be one part.
- When a stroked contour that is too long has no segment it can be cut in.
- When a part is more than 32,767 of the page's units along or up it in a PDF 1.3, PDF 1.4 or PDF/A file (a unit is a point, or the page's `UserUnit` where it has one).
- When it is millions of points from the document's origin. A stroke is still drawn in several there when each holds whole contours.
- When it would need a mask inside a knockout group, where the mask would knock out what it hides.

The stroke of a clipping path is drawn once, over all the parts.

Tests: `crates/pdf/src/tests/long_clip.rs` and the tests of `crates/pdf/src/export/clip.rs` and `crates/pdf/src/export/long_stroke.rs`.
