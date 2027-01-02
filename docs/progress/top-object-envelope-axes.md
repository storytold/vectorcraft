An envelope made with a top object that has no axes, as in an older file, gets them from the edits that turn the envelope itself: the transform commands, Step and Repeat, Free Distort, Puppet Warp, perspective edits, Replace Art, Global Edit, and edits that turn an object with the envelope in its linked mask. Until then it keeps its look. An envelope read from an `.ai` file has axes from the start.

Stored corners follow their anchors without axes. With axes, the contents also keep their places along a side of several segments through a shear, and stay turned when the anchor at a corner is removed. What the axes are for is described in [the contents of an envelope turn with it](top-object-envelopes-turn.md).

Tests: `an_older_top_object_envelopes_contents_turn_with_every_edit_that_turns_it` and `an_envelope_with_stored_corners_goes_with_a_shear_and_stays_turned_without_a_corner_anchor` in `crates/engine-tests-paint/src/tests/envelope_edit.rs`.
