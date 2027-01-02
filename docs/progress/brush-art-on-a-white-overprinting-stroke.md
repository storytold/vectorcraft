# The art of a brush decides what overprints on a white stroke

With Discard White Overprint on, the art that a brush has of its own decides what an overprinting stroke in paper white knocks out: the colors of the art leave the inks below them, and its whites knock out. This adds to `overprinting-brush-art-previews.md` and `white-in-overprinting-brush-art.md`. Before, all of the art knocked out with such a stroke in PDF files, in Overprint Preview, in Separations Preview and in composite print with Overprints set to Simulate. Printed separations went by the art already.

- Art that draws only solid paper-white fills and strokes, such as tints of the stroke's paint, knocks out with the stroke. So does a calligraphic or bristle brush, which draws in the paint of the stroke.
- The steps of a blend in the art count as they are drawn, also those between a white object and one that is hidden or fully transparent.
- Composite print with Overprints set to Simulate darkens each fill and stroke of the art by itself, as the previews do, so a white in it covers what is below it. Type that holds such a white becomes outlines there, also in the tiles of a pattern, so that each of its colors darkens by itself. Before, that print darkened the art as one picture, and the white was not there at all. The white of a gradient leaves what is below it there, as in Overprint Preview.
- The art of a stroke with a visible effect of its own still darkens as one picture in such a print, and in the previews where the effect makes pixels of it, such as Gaussian Blur. A white in that art can leave the ink below it.

A white in the art of a brush on an overprinting stroke also knocks out in PDF/A files, as it does in PDF and PDF/X files.

- White in CMYK and 0% of a spot ink are written as 0% of the `/All` colorant in any file. In PDF/A, where a process color clears every process plate, a CMYK white would still leave the spot inks below it, and 0% of a spot ink the other inks.
- White in RGB and Gray is written that way where the file blends in CMYK or the document has a spot color. In another RGB document, such a white clears every plate as it is.
- A contour gradient that can't be drawn as an image takes the color of its first stop, and a white first stop knocks out the same way.

Tests: `the_marks_of_a_brush_on_a_white_stroke_decide_what_knocks_out`, `the_tiles_along_a_compound_path_decide_what_a_white_stroke_knocks_out`, `a_changed_brush_decides_again_what_a_white_stroke_knocks_out`, `dont_fill_open_paths_decides_again_what_a_white_stroke_knocks_out`, `an_added_font_prepares_the_overprint_proof_of_a_brushed_file_again`, `simulated_overprints_darken_the_marks_of_a_brush`.
