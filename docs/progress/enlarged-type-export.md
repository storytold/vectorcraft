# Enlarged type keeps its shape in PDF, EPS and SVG export

Type set at a tiny size and enlarged by its transform is written for the size it is shown at. EPS writes the fills, strokes, gradients and images of its characters with enough decimals for the page. SVG samples the images of contour, freeform and other pixel gradients on type for the shown size. PDF outlines a pattern stroke of enlarged type at that size, and keeps a tiling pattern a tiling pattern. A tile object that PDF can hold only once it is placed has its strokes and effects scaled by the placement. The effects in the art of a symbol in such a tile keep their size.

A contour gradient on a tiny or thin shape resolves the shape's overlaps enlarged, so the shape stays in the gradient on the canvas and in export.

Tests cover the fills, strokes and contour images of tiny type in EPS, gradient images on type in SVG, pattern strokes and placed tiles in PDF, and contour gradients on tiny and thin shapes.
