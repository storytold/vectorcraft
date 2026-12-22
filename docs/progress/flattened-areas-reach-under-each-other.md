# Edges between flattened areas

Flatten Transparency, and the exports and prints that flatten, extend each region and the image up to 1 pt under the opaque regions painted over them. A region stops 0.25 pt inside the outer edge of those over it, and the image a quarter point or one of its pixels inside, whichever is more. A viewer that antialiases each area then shows no light line along the edges the areas share. Regions that overprint or keep alpha have nothing extended under them, type over several lines keeps each line's regions apart, and Flattener Preview still outlines the areas themselves. The distances are VectorCraft's own.

Tests: `flattened_areas_that_meet_inside_a_pixel_show_no_paper` and the tests of `crates/engine/src/cmd/flatten/underlap.rs`.
