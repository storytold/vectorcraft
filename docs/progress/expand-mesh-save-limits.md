Object › Expand and Expand Gradient Mesh no longer limit the objects and anchor points of the whole document on the desktop, where a native file may hold 4,194,304 objects and 33,554,432 anchor points for each 64 MB of its JSON. One command makes at most 4,000,000 objects and 33,554,432 anchor points from gradient meshes. In the web build, expansion still keeps the document within 524,288 objects and 4,194,304 anchor points, the most a file saved there may have, and counts the document as a save does.

A `.cdr` or `.cmx` drawing past what a saved file may have opens with a warning in the web build. On the desktop such a drawing can be saved, and it opens without that warning.

Tests include `meshes_expand_in_a_document_longer_than_one_chunk_of_a_file` and `expansion_is_undone_when_text_wraps_take_the_document_past_the_save_limits` in `crates/engine/src/cmd/live/mesh.rs`, and `a_drawing_past_what_a_saved_document_may_hold_is_too_large_to_save` in `crates/import/src/cdr/room.rs`.
