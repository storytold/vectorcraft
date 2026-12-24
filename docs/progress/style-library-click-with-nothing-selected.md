# Graphic style library clicks with nothing selected

- Clicking a style in a graphic style library panel with nothing selected adds it to the document and sets it for the next object drawn, as a click in the Graphic Styles panel does. With Alt, its fills, strokes and effects go on top of what the next object would have. This is VectorCraft's own rule.
- `graphicStyle.addFromLibrary` with `apply` returns `newArt: true` in that case. The add is one undo step, and a style the document already has is set without one.
- A style added with Alt and nothing selected, in either panel, keeps its own fill and stroke on top and leaves the fill and stroke new art had under them (`tests::newart::a_style_added_to_new_art_keeps_the_paints_under_it_and_its_own`).
- With `apply`, an empty `ids` list or a library without styles is refused before anything is added.
- Tests: `a_loaded_library_adds_its_styles_by_click_and_footer_button` in `crates/ui-egui/src/panels/tests_style_libraries.rs`, and `tests::stylelib::add_with_apply_and_nothing_selected_styles_the_next_object` and `tests::stylelib::add_with_null_or_empty_ids_is_refused_and_adds_nothing` in the engine.
