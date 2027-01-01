SVG import turns an Inner Glow or a Feather that was written from the outline of its art back into a live effect only when that art is as it was written: its shapes, the symbols, gradients, clip paths, masks and filters it links to, the style rules that apply to it, and the properties it inherits from the groups around it. The mark on the group of the effect (`data-vc-outlined`) holds a hash of these. The effect of art that another program moved or reshaped keeps its silhouette, its mask and its filters, and so does an effect in a file whose mark has no such hash.

A clip path on a `<use>` of a symbol stays unless its shapes together cover the whole box that the symbol's art paints in. That box takes in the shadows, glows and blurs in the art and in the symbols it shows. A hole, a notch or a gap between two shapes keeps the art clipped, and the art is then no symbol instance.

The region of a filter or an opacity mask cuts the shadows, glows and blurs of every object in the group and in the symbols it shows, at any depth up to a clip group. An object in a group with a filter keeps its full shadow when the region has room for it.

A filter in a nested `<svg>` without a size, or in any element whose `style` sets only `display`, stays a live SVG filter on the art that uses it. Any other style around the filter leaves it out with a warning.

A group in an SVG image is not taken for a layer of the file that has the same id, and ruler guides stay on the layer of the file.

SVG export with Include Variable Data writes a text variable without an object when its type has no characters, so that nothing of it is in the file.

DXF R12 export cuts a line of a filled path that encloses no area where it crosses the outline of the filled area, and writes the parts outside. A part that lies on the outline is left out, because the outline is in the file already. A line that is too complex to cut is written or left out as a whole, with a warning.

Evidence: `a_changed_outlined_group_is_not_reopened`, `a_changed_symbol_keeps_the_outlined_effect_of_its_instance` and `an_outlined_effect_leaves_the_editing_data_intact` in `crates/svg/tests/it/outlined_effects.rs`; `a_clip_path_on_a_use_stays_when_it_cuts_the_art_between_its_corners`, `a_clip_path_on_a_use_stays_when_it_cuts_a_shadow_in_the_art`, `an_outer_filter_region_clips_the_shadows_of_opaque_objects` and `a_filter_from_a_zero_size_svg_is_kept` in `crates/svg/tests/it/import_live.rs`; `a_guide_stays_on_its_layer_beside_an_svg_image_with_the_same_id` in `crates/svg/tests/it/guides_units.rs`; `a_variable_of_type_that_is_left_out_names_no_element` in `crates/svg/tests/it/options.rs`; `r12_cuts_a_thin_subpath_where_it_crosses_the_united_fill` and `r12_reports_a_thin_subpath_that_is_too_complex_to_cut` in `crates/cad/src/tests.rs`.
