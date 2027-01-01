# Mirrored copies leave no hole in the fill

A Transform effect with Reflect X or Reflect Y makes copies of a path that run the other way around. Where such a copy overlapped another one, the fill had a hole, because the two cancelled each other out under the non-zero fill rule. Expand Appearance made an object of each copy, so its art had no hole. The fill now covers the whole area of the copies on the canvas, in exports and in expanded art. The same holds for the fill's own Transform effect, for a later Offset Path effect, and for the area that a clipping path, a compound shape or the fill of a group takes from the copies (`crates/effects/src/tests/mirrored.rs`, `overlapping_transform_copies_are_offset_together` in `crates/effects/src/tests/offsetfx.rs`, `mirrored_copies_leave_no_hole_in_what_takes_them_as_one_area` in `crates/engine-tests-paint/src/tests/expand_copies.rs`).

A mirrored copy still runs the other way where its direction shows: along dashes, arrowheads, a width profile, a brush and a gradient (`a_mirrored_copy_keeps_its_direction_where_it_shows`).

Each copy of an object with a stroke aligned to the inside or the outside has a stroke of its own, as it has after Expand Appearance. An inside stroke used to be twice as wide where two copies overlapped, and an outside stroke was missing there (`overlapping_copies_look_like_objects_in_their_places`).

These rules are VectorCraft's own. A fill or stroke that uses the even-odd rule and has a Transform effect with copies of its own still has holes where the copies overlap, on the canvas and in expanded art alike.
