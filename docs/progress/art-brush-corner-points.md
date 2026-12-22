# Art brushes run to a point at a corner

- At a corner of the path, the outer edges of an Art brush's art run on until they meet, instead of being cut off by a straight line between them (#13733). The canvas, exports and expanded brushes all draw it this way.
- There is no point where the two edges draw away from each other or double back by more than 170°, or where art with a kink of its own at the corner would send it past the room left for brush art.
- Smooth bends, corners of 30° or less, the inside of a turn, and the corner where a closed path starts are drawn as before. So are art with Overlap and the other kinds of brush.
- Culling, redraws, masked objects, symbol instances and the exports leave room for the point: the room for brush art grows with the sharpest corner a brushed stroke turns at, and is as before on paths without one. A symbol with 9-slice guides and brushed art gets the most a corner can take, as the guides can turn a straight path.
- Evidence: `art_brush_runs_to_a_point_at_a_corner`, `art_brush_runs_to_a_point_at_a_closed_paths_corners` and `art_brush_draws_no_point_on_a_tight_smooth_bend` in `crates/brush/src/tests.rs`, and `moving_a_brushed_corner_changes_as_far_as_its_point_reaches` in `crates/render/src/tests/changed.rs`.
