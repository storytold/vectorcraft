# Library graphics keep the document's stacking order

- `library.add {kind: "graphic", ids}` stacks the objects as they are in the document, each once, whatever the order of `ids`. Art dragged onto the Libraries panel is added this way, so selecting the front object first no longer puts it at the back of the graphic, and type still flows around a wrap object that was listed before it.
- The message about what a text item does not keep names the flow around wrap objects also when a wrap object only pushes words of threaded text into the next frame.
- Tests: `a_graphic_added_by_ids_is_stacked_as_in_the_document` and `a_graphic_added_by_ids_keeps_type_flowing_around_its_wrap_object` in `crates/engine-tests-session/src/tests/library.rs`, and `a_text_item_names_flow_that_pushes_words_into_the_next_frame`, `a_text_item_does_not_name_a_files_own_split_as_flow` and `a_text_item_names_flow_beside_a_files_own_split` in `crates/engine/src/tests/library_text.rs`.
