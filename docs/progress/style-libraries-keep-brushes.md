# Graphic style libraries keep the brushes their styles use

- `graphicStyle.saveLibrary` writes the brushes the saved styles' strokes use into the `.vcstyles` file, in an optional `brushes` list. Their art is unlinked from swatches and graphic styles, as the styles are. Files without the list open as before.
- `graphicStyle.addFromLibrary` and a click in a library panel bring the brushes along with the styles in the same undo step. A brush the document already has, under any name, is used as it is, and a name another brush has gets a number. A style the document already has, with the same brush, is not added again.
- A style whose brush is in neither the library nor the document is still added. The status bar and the result's `warning` name the missing brush.
- A style whose brush art holds an object other than a path, compound path or group (an image, type or a gradient mesh, for example), or uses a symbol, a pattern or another brush is refused by the save. A document loaded as a library leaves such a brush out.
- The thumbnails in a library panel draw the library's brushes.
- A stroke that a Shaper group's edit sets on a hidden edge counts as a use of its brush: `brush.unused` leaves the brush out, renaming or deleting the brush changes the stroke, and a library brush doesn't take the name of a missing brush it uses. Painting or erasing an edge again replaces its earlier edits, also after its source moved.
- These rules are VectorCraft's own.
- Tests: `tests::stylelib_brushes`, `a_shaper_edit_of_a_hidden_edge_follows_its_brush`, `a_shaper_look_that_never_draws_does_not_use_its_brush` and `a_shaper_edge_edited_again_after_its_source_moved_drops_its_old_brush` in the engine, `a_library_thumbnail_draws_the_librarys_brush` in `crates/ui-egui/src/panels/graphic_styles.rs` and `adding_a_style_without_its_brush_names_the_brush_in_the_status_bar` in `crates/ui-egui/src/panels/tests_style_libraries.rs`.
