mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Artboard, Document, Node};

    include!("../../ui-egui/src/tests/support/font_studio/tests.rs");

    #[test]
    fn missing_glyph_artboard_avoids_existing_pasteboard_artwork() -> Result<(), String> {
        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let artwork = Rect::new(150., 30., 190., 70.);
        let node = Node::path(doc.alloc_id(), shapes::rectangle(artwork), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;
        let board = place_glyph_in_copy(&doc)?;
        assert_eq!(board.name, "U+0042");
        let placed = board.rect;
        assert!(placed.intersect(artwork).area() <= 0., "{placed:?} overlaps {artwork:?}");
        Ok(())
    }

    #[test]
    fn the_first_glyph_artboard_avoids_existing_pasteboard_artwork() -> Result<(), String> {
        let mut doc = Document::new(100., 100.);
        doc.artboards.clear();
        let no_artwork = place_glyph_in_copy(&doc)?;
        assert_eq!(no_artwork.name, "U+0042");
        assert_eq!(no_artwork.rect, Rect::new(632., 0., 1244., 792.));
        let artwork = Rect::new(700., 50., 730., 80.);
        let node = Node::path(doc.alloc_id(), shapes::rectangle(artwork), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).map_err(|error| error.to_string())?;
        let board = place_glyph_in_copy(&doc)?;
        assert_eq!(board.name, "U+0042");
        let placed = board.rect;
        assert!(placed.intersect(artwork).area() <= 0., "{placed:?} overlaps {artwork:?}");
        Ok(())
    }
}
