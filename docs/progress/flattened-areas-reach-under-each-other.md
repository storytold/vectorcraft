# Edges between flattened areas

Flatten Transparency, and the exports and prints that flatten, extend each region and the image up to 1 pt under the opaque regions painted over them. A region stops 0.25 pt inside the outer edge of those over it, and the image a quarter point or one of its pixels inside, whichever is more. The extended area covers the pixels along the shared edges in a viewer that antialiases each area. Where two objects meet inside a pixel of the image, on an edge it shares with an opaque region, the paper that antialiasing each of them leaves in the pixel is taken out. Flattener Preview still outlines the areas themselves. The distances are VectorCraft's own.

Where nothing is extended, such a viewer can still show a light line along a shared edge:

- Nothing is extended under a region that overprints or keeps alpha, or into that margin.
- Type over several lines keeps each line's regions apart, so no region reaches under another line's.
- With Clip Complex Regions off, the image is extended only when no region painted over it overprints or keeps alpha.
- An area keeps its own outline when a spread gradient would exceed the output limits over the larger area, or when the work limit for the group is reached. The limit is about a billion comparisons with a line or with the bounds of a region, and the regions with the fewest anchor points are extended first. A region gets at most an eighth of the work that is left, or more when fewer than eight regions are left. The outlines are made into about two million straight lines at most, starting with the regions that have the fewest anchor points. A region that needs more lines than are left keeps its outline and uses none of them.

Under other areas, the extended outline is made of straight lines. The part of an outline that stays visible keeps its curves. A hole up to 2 pt wide that opaque regions painted over the area fill completely closes, and the extended outline has no points for it. Gaps up to 0.04 pt wide between two areas count as closed, so an area that reaches under both also fills the part of the gap next to it. An opening of that width in one area counts as closed as well. Two gaps less than 1/8 pt apart can count as one wider gap, and the edge beside them then stays where it is. A region up to 0.025 pt wide between two others is no wider than their outlines can be off, so the ones beside it can cover it.

Tests: `flattened_areas_that_meet_inside_a_pixel_show_no_paper` and the tests of `reach.rs` and `underlap.rs` in `crates/flatten/src`.
