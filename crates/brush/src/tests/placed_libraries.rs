//! The brushes of placed files in the library of the document they are placed in.

use super::*;
use vectorcraft_doc::placed_document::prime;
use vectorcraft_doc::shaper::{EdgeEdit, ShaperSpec};
use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument};

/// The round Calligraphic brush `name`, `size` points across.
fn nib(name: &str, size: f64) -> Brush {
    Brush { name: name.into(), ..calli(0.0, 100.0, size) }
}

/// The size of the Calligraphic brush `name` in the library of `doc`.
fn size(doc: &Document, name: &str) -> Option<f64> {
    match find(doc, name)?.kind {
        BrushKind::Calligraphic(c) => Some(c.size),
        _ => None,
    }
}

/// A path with the brush `name` and no fill.
fn brushed(doc: &mut Document, name: &str) -> Node {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some(name.into());
    Node::path(doc.alloc_id(), shapes::line((10.0, 10.0).into(), (90.0, 10.0).into()), look)
}

/// Place a file with the brushes `brushes` in `doc`, its art one path for each of the names `used`.
fn place(doc: &mut Document, key: &str, brushes: &[Brush], used: &[&str]) {
    let mut source = Document::new(100.0, 20.0);
    store(&mut source, brushes);
    let art = used.iter().map(|name| Arc::new(brushed(&mut source, name))).collect();
    place_art(doc, key, source, art);
}

fn place_art(doc: &mut Document, key: &str, source: Document, art: Vec<Arc<Node>>) {
    let frame = Rect::new(0.0, 0.0, 100.0, 20.0);
    let placed = PlacedDocument {
        link: LinkInfo::new("placed-libraries.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: frame.width(),
        height: frame.height(),
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
    prime(&placed, blob.bytes.clone(), (source, Node::group(NodeId(0), art), frame));
    doc.images.insert(placed.key.clone(), blob);
    let node = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
    doc.insert(doc.default_layer(), usize::MAX, node).unwrap();
}

/// The art of the level line from (10, 10) to (90, 10) in a file placed by `xf`, whose Calligraphic
/// brush `nib` draws it, and how far the brush is taken to reach past the line's visual box.
fn placed_pieces(key: &str, nib: &Brush, xf: Affine) -> (Rect, Rect) {
    let _owners = vectorcraft_doc::placed_document::BrushOwners::name();
    let mut doc = Document::new(100.0, 100.0);
    place(&mut doc, key, std::slice::from_ref(nib), &[nib.name.as_str()]);
    let mut object = Node::clone(&doc.layers[0].children().unwrap()[0]);
    let NodeKind::PlacedDocument(p) = &mut object.kind else { panic!("a placed file") };
    p.xf = xf;
    let placed = p.clone();
    let art = placed.art_in(&object, Some(&doc));
    let [group] = art.as_slice() else { panic!("one group: {art:#?}") };
    let line = &group.children().unwrap()[0];
    let left = reach(&doc.symbol_boxes(), line);
    (bounds(&node_pieces(&doc, line).unwrap()), line.visual_bounds().unwrap().inflate(left, left))
}

/// The nib of a placed file turns and stretches with the file, and the room for its art holds it: a
/// flat nib is as thin across a line turned upright as across the level line in the file, and a round
/// nib becomes an ellipse in a file stretched down the page.
#[test]
fn the_nib_of_a_placed_file_turns_and_stretches_with_it() {
    let flat = Brush { name: "Flat".into(), ..calli(0.0, 20.0, 10.0) };
    let (drawn, _) = placed_pieces("nib-turned", &flat, craft_geom::rotate_deg(90.0));
    for (got, want) in [(drawn.x0, -11.0), (drawn.x1, -9.0), (drawn.y0, 5.0), (drawn.y1, 95.0)] {
        assert!(near(got, want, 0.05), "{drawn:?}");
    }
    let (drawn, room) = placed_pieces("nib-stretched", &nib("Round", 60.0), Affine::scale_non_uniform(1.0, 4.0));
    for (got, want) in [(drawn.x0, -20.0), (drawn.x1, 120.0), (drawn.y0, -80.0), (drawn.y1, 160.0)] {
        assert!(near(got, want, 0.5), "{drawn:?}");
    }
    assert_eq!(room.union(drawn), room, "the room holds the art {drawn:?}");
}

/// The brush each stroke of `doc` names, in paint order.
fn names(doc: &Document) -> Vec<String> {
    let mut names = vec![];
    doc.walk(|n| names.extend(n.appearance.stroke().and_then(|s| s.brush.clone())));
    names
}

/// A brush of a placed file joins under its own name when the document has none of that name, under
/// a numbered one when the document's looks different, and not at all when it looks the same. Two
/// files with one brush share it. A name whose brush can't be read stays free of other brushes.
#[test]
fn the_brushes_of_placed_files_join_the_library_under_free_names() {
    let mut doc = Document::new(100.0, 100.0);
    store(&mut doc, &[nib("Pen", 30.0), nib("Same", 7.0)]);
    place(&mut doc, "carry-first", &[nib("Pen", 10.0), nib("Own", 5.0), nib("Same", 7.0)], &["Pen", "Own", "Same", "Gone"]);
    place(&mut doc, "carry-second", &[nib("Pen", 10.0), nib("Gone", 9.0)], &["Pen", "Gone"]);
    let mut carried = carry_placed_brushes(&doc, true).into_owned();
    let library: Vec<String> = library(&carried).into_iter().map(|b| b.name).collect();
    assert_eq!(library, ["Pen", "Same", "Own", "Pen 2", "Gone 2"]);
    let sizes = ["Pen", "Pen 2", "Own", "Same", "Gone 2"].map(|name| size(&carried, name));
    assert_eq!(sizes, [Some(30.0), Some(10.0), Some(5.0), Some(7.0), Some(9.0)]);
    carried = carried.with_editable_placed_art().into_owned();
    carried.placed_as_groups();
    assert_eq!(names(&carried), ["Pen 2", "Own", "Same", "Gone", "Pen 2", "Gone 2"]);
}

/// The appearances that a path's Shaper edits keep name the brushes as its own strokes do.
#[test]
fn a_stored_shaper_appearance_uses_the_carried_brush_name() {
    let mut doc = Document::new(100.0, 100.0);
    store(&mut doc, &[nib("Pen", 30.0)]);
    let mut source = Document::new(100.0, 20.0);
    store(&mut source, &[nib("Pen", 10.0)]);
    let mut path = brushed(&mut source, "Pen");
    let paint = Appearance::clone(&path.appearance);
    let edit = EdgeEdit { source: 0, sides: [vec![], vec![]], anchor: (0.5, 0.0).into(), erase: false, paint: Some(paint) };
    path.extras_mut().shaper = Some(Box::new(ShaperSpec { faces: vec![], edges: vec![edit] }));
    place_art(&mut doc, "carry-shaper-pen", source, vec![Arc::new(path)]);

    let mut carried = carry_placed_brushes(&doc, true).with_editable_placed_art().into_owned();
    carried.placed_as_groups();

    let mut names = Vec::new();
    carried.walk(|node| {
        for look in node.extras().shaper.iter().flat_map(|spec| spec.looks()) {
            names.extend(look.stroke().and_then(|stroke| stroke.brush.clone()));
        }
    });
    assert_eq!(names, ["Pen 2"]);
}

/// A brush name that only the art of the document's own brushes uses goes to no brush of a placed file.
#[test]
fn brush_art_masks_reserve_the_names_of_the_brushes_they_use() {
    let mut doc = Document::new(100.0, 100.0);
    let mask = brushed(&mut doc, "Pen");
    let art = rect_art(10.0, 4.0).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
    store(&mut doc, &[Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art, ..ArtBrush::default() }) }]);
    place(&mut doc, "carry-brush-mask", &[nib("Pen", 10.0)], &["Pen"]);
    let carried = carry_placed_brushes(&doc, true);
    assert!(find(&carried, "Pen").is_none());
    assert_eq!(size(&carried, "Pen 2"), Some(10.0));
}

/// A document whose placed files stroke only with brushes that it has too is used as it is.
#[test]
fn a_placed_file_with_the_documents_brushes_adds_none() {
    let mut doc = Document::new(100.0, 100.0);
    store(&mut doc, &[nib("Pen", 10.0)]);
    place(&mut doc, "carry-alike", &[nib("Pen", 10.0)], &["Pen", "Gone"]);
    assert!(matches!(carry_placed_brushes(&doc, false), std::borrow::Cow::Borrowed(_)));
}

/// The art of a carried brush names the symbol of its file, not the document's own symbol under the
/// name that the file's would have. Only the read that the document keeps has the file here, and it is
/// out of reach again once the brushes are found.
#[test]
fn a_carried_brush_names_the_symbols_of_its_file() {
    use vectorcraft_doc::Symbol;

    let symbol = |name: &str, width: f64| Symbol { name: name.into(), art: Arc::new(rect_art(width, 4.0)), dynamic: false };
    let mut source = Document::new(100.0, 20.0);
    source.symbols.push(symbol("Star", 4.0));
    let art = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Star".into(), xf: Affine::IDENTITY });
    store(&mut source, &[Brush { name: "Stars".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let line = brushed(&mut source, "Stars");

    let frame = Rect::new(0.0, 0.0, 100.0, 20.0);
    let placed = PlacedDocument {
        link: LinkInfo::new("placed-libraries.vectorcraft"),
        key: "carry-numbered".into(),
        bounding: false,
        page_box: Default::default(),
        width: frame.width(),
        height: frame.height(),
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", b"carry-numbered".to_vec());
    let mut doc = Document::new(100.0, 100.0);
    doc.symbols.push(symbol("placed:carry-numbered/Star", 8.0));
    doc.keep_placed_read(&placed, blob.bytes.clone(), (source, Node::group(NodeId(0), vec![Arc::new(line)]), frame));
    doc.images.insert(placed.key.clone(), blob);
    let node = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
    doc.insert(doc.default_layer(), usize::MAX, node).unwrap();

    let carried = carry_placed_brushes(&doc, false);
    let brush = find(&carried, "Stars").expect("the brush of the file");
    let mut used = vec![];
    for art in brush.art() {
        art.walk(&mut |n| used.extend(if let NodeKind::SymbolInstance { symbol, .. } = &n.kind { Some(symbol.clone()) } else { None }));
    }
    assert_eq!(used, ["placed:carry-numbered~2/Star"]);
}

/// Under its new name a brush draws a path at the same coordinates with the random values it has in
/// its file.
#[test]
fn a_renamed_brush_draws_the_same_path_as_in_its_file() {
    let varied = |size: f64| {
        let nib = Calligraphic { size, variation: [180.0, 40.0, 4.0], ..Default::default() };
        Brush { name: "Pen".into(), kind: BrushKind::Calligraphic(nib) }
    };
    let mut source = Document::new(100.0, 20.0);
    store(&mut source, &[varied(10.0)]);
    let mut doc = Document::new(100.0, 100.0);
    store(&mut doc, &[varied(30.0)]);
    place(&mut doc, "carry-varied", &[varied(10.0)], &["Pen"]);
    let carried = carry_placed_brushes(&doc, false);
    let path = line(0.0, 0.0, 90.0, 0.0);
    let drawn = |doc: &Document, name: &str| stroke_pieces(doc, &find(doc, name).unwrap(), &path, &stroke(1.0));
    assert_eq!(drawn(&carried, "Pen 2"), drawn(&source, "Pen"));
    let mut unnamed = carried.into_owned();
    unnamed.unknown.remove(SEED_NAMES);
    assert_ne!(drawn(&unnamed, "Pen 2"), drawn(&source, "Pen"), "the variation starts from the brush's name");
}

/// Strokes that name a placed file with their brush name a brush of the document afterwards: the
/// file's when it can be read, else the document's own of that name.
#[test]
fn strokes_left_with_a_placed_file_take_its_brush_into_the_document() {
    let mut doc = Document::new(100.0, 100.0);
    store(&mut doc, &[nib("Pen", 30.0)]);
    place(&mut doc, "join-pen", &[nib("Pen", 10.0)], &["Pen"]);
    for key in [None, Some("join-pen"), Some("join-missing")] {
        let mut path = brushed(&mut doc, "Pen");
        path.appearance.stroke_mut().unwrap().brush_placement = key.map(Arc::from);
        doc.insert(doc.default_layer(), usize::MAX, path).unwrap();
    }
    join_placed_brushes(&mut doc);
    assert_eq!(names(&doc), ["Pen", "Pen 2", "Pen"]);
    let mut placements = 0;
    doc.walk(|n| placements += usize::from(n.appearance.stroke().is_some_and(|s| s.brush_placement.is_some())));
    assert_eq!((placements, size(&doc, "Pen"), size(&doc, "Pen 2")), (0, Some(30.0), Some(10.0)));
    let joined = doc.clone();
    join_placed_brushes(&mut doc);
    assert_eq!(library(&doc), library(&joined), "nothing is left to join");
}
