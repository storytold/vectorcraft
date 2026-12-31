# Strokes beside characters in symbols and envelopes, in .ai and EPS

The editing data for other apps writes an eligible solid stroke inside or outside characters as a stroke of the type object. This applies to symbol definitions, instances written as art on the layers, and live envelope contents. The rules for eligible type are those of type on the layers (`ai-save-single-stroke-alignment.md`).

A scaled instance draws the stroke at its scaled width. A color adjustment that expands an instance keeps the stroke on its side in the adjusted color. A dynamic instance that changes or removes such a stroke is written as art, with the warning about symbols. An instance that changes only the fill, opacity or blending mode stays live.

When the art style has no room or another object in the same symbol definition or envelope contents shares the type's ID, type that can be written without an art style keeps a centered stroke on its characters and gives a warning. Type that needs an art style is written as outlines, and an envelope containing it is written as its distorted art. An envelope that maps from stroked bounds moves the strokes of each member of its contents that keeps the source box. A symbol with 9-slice guides moves the strokes in its art only when the box of the art with its strokes stays the same, because the file measures the guides from that box. If the moved strokes put the envelope over a limit on the file's art, the writer retries without moving them. Envelopes on a large canvas keep the strokes on the characters. A symbol definition writes type as outlines when an effect changes its outlines. An envelope in a symbol definition that holds type is written as art.

Tests in `crates/eps/src/ai_editing/tests.rs` cover definition strokes, repeated ids with and without a mask, scaled and color-adjusted instances, and dynamic instances that change or remove a stroke. Envelope tests cover round trips, the object limit in both Edit Contents modes, source-box preservation with inside and outside strokes, and text variable bindings.

- `a_stroke_beside_characters_in_a_symbols_art_stays_on_its_side`
- `a_stroke_beside_characters_in_a_symbols_art_without_room_for_its_style_stays_on_them`
- `a_stroke_beside_characters_leaves_the_guides_of_a_nine_slice_symbol`
- `repeated_ids_in_a_symbol_do_not_share_type_strokes`
- `a_stroke_beside_characters_in_an_instance_written_as_its_art_stays_on_its_side`
- `type_in_an_instance_written_as_its_art_without_room_for_its_style_stays_type`
- `a_color_adjustment_keeps_a_stroke_beside_the_characters_of_expanded_type`
- `an_instance_that_changes_a_stroke_beside_characters_is_written_as_its_art`
- `a_stroke_beside_characters_in_an_envelope_stays_on_its_side`
- `repeated_ids_in_an_envelope_do_not_share_type_strokes`
- `an_envelope_retries_with_character_strokes_at_the_object_limit`
- `an_envelope_moves_only_strokes_that_keep_its_source_box`
- `a_stroke_beside_characters_stays_on_them_in_an_envelope_mapping_from_a_box_it_would_change`
- `a_stroke_beside_characters_in_an_envelope_on_a_large_canvas_stays_on_them`
- `type_with_a_stroke_beside_its_characters_in_an_envelope_keeps_its_text_variable`
