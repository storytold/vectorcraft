# Small parts of a path that run in opposite directions show together

A path can hold many separate parts, and some of them can run in the opposite direction to the others. Where two such parts lay beside each other in one pixel, the canvas and the exported images painted that pixel too light or left it empty, because the two covered areas cancelled each other out. Art with parts smaller than a pixel could disappear in an image at 72 ppi.

Such a pixel now shows both parts, as it does when all parts run the same way. This holds for fills with the nonzero and the even-odd rule, for clipping paths, and for drop shadows and inner glows, with smooth and with hard edges (`parts_that_run_in_opposite_directions_paint_the_pixels_they_share` in `crates/render/src/tests/oppositeparts.rs`). The path itself and the exported vector files do not change.

Two limits stay. Contours whose boxes overlap, such as a shape and its hole, keep their directions to each other (`contours_whose_boxes_overlap_stay_one_part` in `crates/render/src/one_way.rs`). A path with so many overlapping boxes that the search for its separate parts would take too long is drawn as before (`many_parts_are_found_within_a_limit`).
