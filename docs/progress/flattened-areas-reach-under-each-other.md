# Edges between flattened areas

Flatten Transparency, and the exports and prints that flatten, extend each region and the image up to 1 pt under the opaque regions painted over them. A region stops 0.25 pt inside the outer edge of those over it, and the image a quarter point or one of its pixels inside, whichever is more. The extended area covers the pixels along the shared edges in a viewer that antialiases each area. Where two objects meet inside a pixel of the image, on an edge it shares with an opaque region, the paper that antialiasing each of them leaves in the pixel is taken out. Flattener Preview still outlines the areas themselves. The distances are VectorCraft's own.

Where nothing is extended, such a viewer can still show a light line along a shared edge:

- Nothing is extended under a region that overprints or keeps alpha, or into that margin.
- Type over several lines keeps each line's regions apart, so no region reaches under another line's.
- With Clip Complex Regions off, the image is extended only when no region painted over it overprints or keeps alpha.
- An area keeps its own outline when the extended outline cannot be resolved, when a spread gradient would exceed the output limits over the larger area, or when it needs more work than is left of the limit for the group. That limit is about a million path segments, counting only the part of each neighbor beside the area. The regions with the most anchor points come first.

Tests: `flattened_areas_that_meet_inside_a_pixel_show_no_paper` and the tests of `crates/engine/src/cmd/flatten/underlap.rs`.
