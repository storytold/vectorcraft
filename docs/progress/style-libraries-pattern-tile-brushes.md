# Graphic style libraries keep the brushes their pattern tiles use

- `graphicStyle.saveLibrary` and a document loaded as a library keep the brushes that the strokes in a style's pattern tiles use, as well as those its own strokes use. The save refuses such a brush on the same terms as a brush the style's own stroke uses, and names the style.
- `graphicStyle.addFromLibrary` brings those brushes along in the same undo step. A tile that comes in names each brush as the document does, so a brush that gets a number is the one its tile strokes draw with.
- Tiles and styles the document already has are reused when the brushes their tiles use draw the same as the library's under any name, or are missing so that the add restores them. Among the document's matching tiles, one that needs no brush restored is used before one that does. A tile brush the library doesn't hold matches only by name. The missing brush warning also names brushes that pattern tiles use.
- A tile stroke that uses a brush the document doesn't have still stops the save. A `.ai` or EPS file with such a tile loads as a library, and adding its style gives the missing brush warning. A brush named only by a Shaper look that is never drawn (a face's, or an edge's that a later edit replaced or erased) counts for neither, and isn't compared when tiles are matched.
- A pattern tile whose Shaper edits or graph colors use a swatch or another pattern stops the save, as one whose own paints do. A symbol or image in a 3D effect of a pattern tile stops it too, and so does an image in a 3D effect of brush art.
- The thumbnails of a style whose only brushed strokes are in its pattern tiles draw with the library's or the document's brushes, and change when those brushes change.
- These rules are VectorCraft's own.
- Tests: the pattern tile tests at the end of `tests::stylelib_brushes` in the engine and `a_library_thumbnail_draws_the_brushes_of_its_pattern_tiles` in `crates/ui-egui/src/panels/graphic_styles.rs`.
