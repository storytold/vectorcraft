# `.ai` save writes overlapping, brick and hexagon patterns once

A `.ai` save writes a pattern whose tiles are bricks or hexagons, or whose art reaches past the tile, as one definition
that holds one repeat of its tiling, cut at its edge (#13939). The fill opens as a live grid pattern that draws the
same, and the save adds a warning. Opaque copies of the art that lie exactly under another copy are left out. A pattern
fill in another pattern's tile, and a pattern whose repeat holds more than 20,000 objects (VectorCraft's own limit), are
still written as their tiles cut to the shape.

Copies of images that would bring the image data of the editing copy past 512 MB (VectorCraft's own limit) are left out
with a warning. The first copy of each image is always written, and so is the first use of an image with a live Warp, with
its drawn pieces and its own pixels. A later image with a live Warp is written whole or left out,
and a pattern definition is not written with some of its images missing: its fills are mid gray.
In opacity masks and pattern tiles, the pieces of a warped or distorted image are written as on the layers: the image
whole once, then the part of it that each piece shows.

Tests: `ai_editing::tests::a_pattern_with_images_past_its_tile_is_defined_once`,
`hex_and_brick_patterns_are_defined_by_one_repeat`, `copies_of_images_past_the_image_data_limit_are_left_out` and
`the_pieces_of_a_distorted_image_on_hidden_lines_are_the_parts_they_show`.
