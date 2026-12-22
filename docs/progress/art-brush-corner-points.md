# Art brushes run to a point at a corner

- At a corner of the path, the outer edges of an Art brush's art run on until they meet, instead of being cut off by a straight line between them (#13733). The canvas, exports and expanded brushes all draw it this way.
- There is no point where the two edges draw away from each other or double back by more than 170°.
- Smooth bends, corners of 30° or less, the inside of a turn, and the corner where a closed path starts are drawn as before. So are art with Overlap and the other kinds of brush.
- Evidence: `art_brush_runs_to_a_point_at_a_corner`, `art_brush_runs_to_a_point_at_a_closed_paths_corners` and `art_brush_draws_no_point_on_a_tight_smooth_bend` in `crates/brush/src/tests.rs`.
