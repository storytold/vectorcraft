# Expanding an object in a Pathfinder group keeps what the group draws

Expand Appearance and Object > Expand used to take the members of a group with a live Pathfinder effect or Vector Bevel apart. A red square with a blue stroke in front in an Add group became a fill and a stroke, so the group then drew the stroke alone over the whole area. Exclude, Intersect, Minus Back, Divide, Trim, Merge, Crop, Outline and Vector Bevel changed in the same way.

Such an object now stays as it is, with a warning, or with an error when nothing else expands. The same holds for an object that would become an image, for one with a brush, a color adjustment or fills and strokes of its own as a group, and for a symbol instance or placed document whose art has such an object. An object expands when the group draws the same from its art: a path with a Transform effect, a nested group with an Add effect, an object with a shadow, every object but the one at the back in a Subtract group, and a path with one fill and a stroke in a Hard Mix or Soft Mix group (`crates/engine-tests-paint/src/tests/expand_group_paint.rs`).

Object > Expand also keeps the strokes, gradient fills and pattern fills in such a group while the effect stays live, and the Expand dialog does not offer Fill or Stroke for them (`expand_info_leaves_out_what_the_effect_around_a_path_keeps`). Expanding the group itself makes objects of the shapes that its effect draws, as before.

An image takes no part in the shapes of such a group, so an image with a color adjustment expands there (`a_recolored_image_expands_beside_the_paths_that_an_effect_takes`).

These rules are VectorCraft's own. Outline Stroke still makes an outline of a stroke in such a group, and the outline takes part in the effect as an object of its own.
