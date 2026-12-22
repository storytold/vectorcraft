# Long clipping paths in PDF files

Some PDF renderers draw a path within a limit of about four million pixels along its outline and drop the end of a longer one. At high resolutions, such a renderer leaves out whole areas of the art under a long clipping path. The image that Flatten Transparency makes of a detailed page can have such a path.

PDF export and File › Print write an opaque image that is alone in a clipping path longer than 125,000 pt, counted across and down the page where the page shows the path, once for each of several parts of the path. When the path is short around the image, there is one part. Each part is within the limit up to 2400 dpi. Neighboring parts overlap by at least 4 pt, so no paper shows between them. Within the overlap, a viewer that antialiases draws the edges of the path a fraction of a pixel heavier. The file holds the image once. The lengths are VectorCraft's own.

The image can be in one more clipping path inside that one, as when Flatten Transparency also clips an opaque image to the pixels its art paints. Each part is then in both paths, and neither is longer than the limit in it, so the gaps in the art stay open. The outer path stays whole when the inner one has a fill or a stroke, or its group has opacity, a blend mode, an effect or an opacity mask, is isolated or is a knockout group.

A clipping path stays whole when what it holds is not one opaque image: art with see-through pixels, opacity, a blend mode, an effect, an opacity mask or a color of its own, distorted images, several objects, and a clipping path with a fill. It also stays whole when it needs more than 128 parts, when an area twice as wide as the overlap is still too dense to be one part, when a part is more than 32,767 pt along or up the page in a PDF 1.3, PDF 1.4 or PDF/A file, when the image is millions of points from the document's origin, and when the image can't be decoded. The stroke of a clipping path is drawn once, over all the parts. Paths that are filled or stroked as art are not divided.

Tests: `crates/pdf/src/tests/long_clip.rs` and the tests of `crates/pdf/src/export/clip.rs`.
