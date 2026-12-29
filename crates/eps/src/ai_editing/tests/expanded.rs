//! Symbol instances written as their symbol's art where live effects change that art or the instance.

use super::*;

/// The appearance of type whose own fill in `color` has an Offset Path of 3 pt.
fn grown(color: Color) -> Appearance {
    let effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 3.0}))];
    let fill = FillLayer { effects, ..FillLayer::new(solid(color)) };
    Appearance { items: vec![AppearanceItem::Fill(fill)], effects: vec![], contents_index: Some(1) }
}

/// A document of one instance, with `effects`, of the symbol `Badge`, whose art is the type `Ring` with an
/// Offset Path on its fill and the type `Plain`.
fn type_in_an_instance_with(effects: Vec<vectorcraft_doc::Effect>) -> Document {
    let mut doc = one_swatch_document(300.0, 200.0);
    let mut ring = label(&mut doc, 20.0, 50.0, "Ring");
    ring.appearance = grown(SKY).into();
    put(&mut doc, ring);
    let plain = label(&mut doc, 20.0, 90.0, "Plain");
    put(&mut doc, plain);
    let mut doc = layer_as_symbol(doc, true);
    let id = doc.layers[0].children().unwrap()[0].id;
    doc.node_mut(id).unwrap().appearance.effects = effects;
    doc
}

/// The 9-slice guides of an instance written as its symbol's art cut the art's box as the canvas
/// measures it, before the live effects of the art: a square at the art's edge with an Offset Path
/// reaches the same distance past the place the canvas puts it on both sides, and the art beside it
/// doesn't move.
#[test]
fn nine_slice_guides_cut_the_box_of_the_art_before_its_effects() {
    let mut doc = one_swatch_document(300.0, 200.0);
    let mut edge = square(&mut doc, Rect::new(0.0, 0.0, 100.0, 100.0), LEAF);
    edge.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 10.0}))];
    put(&mut doc, edge);
    let mark = square(&mut doc, Rect::new(10.0, 10.0, 20.0, 20.0), SKY);
    put(&mut doc, mark);
    let mut doc = layer_as_symbol(doc, true);
    doc.set_symbol_nine_slice("Badge", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let id = doc.layers[0].children().unwrap()[0].id;
    let one = doc.node_mut(id).unwrap();
    one.isolate = true;
    one.kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::new([2.0, 0.0, 0.0, 1.0, 20.0, 20.0]) };
    let out = export_ai_editing(&doc, &opts()).unwrap();
    assert!(out.warnings.iter().any(|w| w == writer::SYMBOL_ART), "{:?}", out.warnings);
    let mut all = vec![];
    paths(&read_back(&doc).layers, &mut all);
    let boxes: Vec<[String; 4]> = all.iter().filter_map(Node::geometric_bounds).map(|b| [b.x0, b.y0, b.x1, b.y1].map(r3)).collect();
    // The square is drawn from 20 to 220 across and from 20 to 120 down, and its effect adds 10. The mark
    // is in the corner that keeps its size.
    assert_eq!(boxes, [[10.0, 10.0, 230.0, 130.0].map(r3), [30.0, 30.0, 40.0, 40.0].map(r3)]);
}

/// A square in the corner of a symbol whose Offset Path reaches over the 9-slice guides keeps its size in
/// an instance written as its symbol's art, as the canvas draws it: the guides place the square, and the
/// effect is applied there.
#[test]
fn an_offset_path_that_reaches_over_nine_slice_guides_is_not_stretched_in_an_instances_art() {
    let mut doc = one_swatch_document(300.0, 200.0);
    let back = square(&mut doc, Rect::new(0.0, 0.0, 100.0, 100.0), LEAF);
    put(&mut doc, back);
    let mut near = square(&mut doc, Rect::new(5.0, 5.0, 20.0, 20.0), SKY);
    near.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 10.0}))];
    put(&mut doc, near);
    let mut doc = layer_as_symbol(doc, true);
    doc.set_symbol_nine_slice("Badge", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let id = doc.layers[0].children().unwrap()[0].id;
    let one = doc.node_mut(id).unwrap();
    one.isolate = true;
    one.kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::new([2.0, 0.0, 0.0, 1.0, 20.0, 20.0]) };
    let mut all = vec![];
    paths(&read_back(&doc).layers, &mut all);
    let boxes: Vec<[String; 4]> = all.iter().filter_map(Node::geometric_bounds).map(|b| [b.x0, b.y0, b.x1, b.y1].map(r3)).collect();
    // The guides are 25 from the edges. The square is drawn from 25 to 40 both ways, and its effect adds 10.
    assert_eq!(boxes, [[20.0, 20.0, 220.0, 120.0].map(r3), [15.0, 15.0, 50.0, 50.0].map(r3)]);
}

/// A placed file that shows a symbol of its own at twice its size, in art that a Pathfinder effect joins
/// where the instance puts it: the Offset Path of the symbol's square keeps its distance.
#[test]
fn an_instance_in_a_placed_file_keeps_its_live_offset_in_expanded_symbol_art() {
    use vectorcraft_doc::placed_document::{PlacedDocument, prime};

    let frame = Rect::new(0.0, 0.0, 40.0, 40.0);
    let mut linked = one_swatch_document(frame.width(), frame.height());
    let square_box = Rect::new(6.0, 6.0, 13.0, 13.0);
    let offset = 10.0;
    let mut source = square(&mut linked, square_box, LEAF);
    source.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": offset}))];
    linked.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(source) });
    let inner_xf = Affine::scale(2.0);
    let shown = instance(&mut linked, "Square", inner_xf);
    let placed = PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("square.vectorcraft"),
        key: "ai-editing-expanded-placed-symbol-offset".into(),
        bounding: false,
        page_box: Default::default(),
        width: frame.width(),
        height: frame.height(),
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", b"expanded placed symbol offset".to_vec());
    prime(&placed, blob.bytes.clone(), (linked, shown, frame));

    let mut doc = one_swatch_document(450.0, 250.0);
    doc.images.insert(placed.key.clone(), blob);
    let file = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
    // The far square sets the guide box so the file lies wholly in the top-left corner cell.
    let far = square(&mut doc, Rect::new(190.0, 190.0, 200.0, 200.0), LEAF);
    let mut art = group(&mut doc, vec![file, far], false);
    art.appearance.effects = vec![fx("pathfinder.add", serde_json::json!({}))];
    doc.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art: Arc::new(art) });
    doc.set_symbol_nine_slice("Badge", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let mut badge = instance(&mut doc, "Badge", Affine::scale_non_uniform(2.0, 1.0));
    badge.isolate = true;
    put(&mut doc, badge);

    let (private, warnings) = private_data(&doc, &opts()).unwrap();
    assert!(warnings.iter().any(|w| w == writer::SYMBOL_ART), "{warnings:?}");
    let (back, _) = crate::ai_alone(&private.data).unwrap();
    let mut all = vec![];
    paths(&back.layers, &mut all);
    let coords = |b: Rect| [b.x0, b.y0, b.x1, b.y1].map(r3);
    let boxes: Vec<_> = all
        .iter()
        .filter_map(Node::path_data)
        .flat_map(|p| &p.subpaths)
        .map(|s| coords(PathData::new(vec![s.clone()]).to_bezpath().bounding_box()))
        .collect();
    // The corner cell keeps its size. The inner instance doubles the square before its offset is applied.
    let outline = inner_xf.transform_rect_bbox(square_box).inflate(offset, offset);
    assert!(boxes.contains(&coords(outline)), "{boxes:?}");
}

#[test]
fn nine_slice_warns_when_it_cuts_art_that_needs_its_effects_applied_first() {
    for (offset, cut) in [(2.0, false), (10.0, true)] {
        let mut doc = one_swatch_document(300.0, 200.0);
        // The guides cut the background in both cases, and no effect reshapes it.
        let back = square(&mut doc, Rect::new(0.0, 0.0, 100.0, 100.0), LEAF);
        put(&mut doc, back);
        let mut near = square(&mut doc, Rect::new(0.0, 0.0, 20.0, 20.0), SKY);
        near.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": offset}))];
        put(&mut doc, near);
        let mut far = square(&mut doc, Rect::new(90.0, 90.0, 100.0, 100.0), LEAF);
        let mut mask = square(&mut doc, Rect::new(92.0, 92.0, 98.0, 98.0), SKY);
        mask.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 1.0}))];
        far.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        put(&mut doc, far);
        let mut doc = layer_as_symbol(doc, true);
        doc.set_symbol_nine_slice("Badge", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let id = doc.layers[0].children().unwrap()[0].id;
        let one = doc.node_mut(id).unwrap();
        one.isolate = true;
        one.kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::new([2.0, 0.0, 0.0, 1.0, 20.0, 20.0]) };
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert!(out.warnings.iter().any(|w| w == writer::SYMBOL_ART), "{:?}", out.warnings);
        assert_eq!(out.warnings.iter().any(|w| w == writer::SYMBOL_SLICE_EFFECTS), cut, "offset {offset}: {:?}", out.warnings);
    }
}

#[test]
fn nine_slice_warns_when_it_cuts_a_linked_masks_reshaped_art() {
    for (fill, paint) in [("solid", solid(LEAF)), ("linear gradient", gradient_paint(sunset(), None, None))] {
        for (linked, offset, cut) in [(true, 10.0, true), (false, 10.0, false), (true, 2.0, false)] {
            let mut doc = one_swatch_document(300.0, 200.0);
            let near = square(&mut doc, Rect::new(0.0, 0.0, 20.0, 20.0), SKY);
            put(&mut doc, near);
            let far = square(&mut doc, Rect::new(90.0, 90.0, 100.0, 100.0), LEAF);
            put(&mut doc, far);
            // The masked path crosses the 25 pt guide. Only the larger offset takes its mask across the guide.
            let path = shapes::rectangle(Rect::new(5.0, 5.0, 50.0, 20.0));
            let mut masked = Node::path(doc.alloc_id(), path, Appearance::basic(paint.clone(), Paint::None, 0.0));
            let mut art = square(&mut doc, Rect::new(5.0, 5.0, 20.0, 20.0), SKY);
            art.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": offset}))];
            let mut mask = OpacityMask::new(art, true);
            mask.linked = linked;
            masked.extras_mut().mask = Some(Box::new(mask));
            put(&mut doc, masked);
            let mut doc = layer_as_symbol(doc, true);
            doc.set_symbol_nine_slice("Badge", Some(vectorcraft_doc::SymbolNineSlice::default()));
            let id = doc.layers[0].children().unwrap()[0].id;
            let one = doc.node_mut(id).unwrap();
            one.isolate = true;
            one.kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::new([2.0, 0.0, 0.0, 1.0, 20.0, 20.0]) };
            let out = export_ai_editing(&doc, &opts()).unwrap();
            assert!(out.warnings.iter().any(|w| w == writer::SYMBOL_ART), "{fill}: {:?}", out.warnings);
            assert_eq!(
                out.warnings.iter().any(|w| w == writer::SYMBOL_SLICE_EFFECTS),
                cut,
                "{fill}, linked {linked}, offset {offset}: {:?}",
                out.warnings
            );
        }
    }
}

/// Type in the art of an instance that a Transform moves, with a shadow beside it or not, is type where
/// the canvas draws it, with the Offset Path on its fill.
#[test]
fn type_in_an_instance_that_a_transform_moves_stays_type() {
    let moved = || fx("distort.transform", serde_json::json!({"copies": 0, "moveH": 10.0, "moveV": 20.0}));
    for (what, effects) in [("a Transform", vec![moved()]), ("a shadow and a Transform", vec![drop_shadow(), moved()])] {
        let doc = type_in_an_instance_with(effects);
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert!(!out.warnings.iter().any(|w| w == writer::TYPE), "{what}: {:?}", out.warnings);
        let ring = |all: Vec<DrawnType>| all.into_iter().find(|(name, ..)| name.as_deref() == Some("Ring")).unwrap();
        let back = drawn_type(&read_back(&doc).layers);
        assert_eq!(back.len(), 2, "{what}: {back:?}");
        // The instance is at 5, 5.
        let mut art = (*doc.symbols[0].art).clone();
        art.transform(Affine::translate((15.0, 25.0)), false);
        let ((_, place, ap), (_, want_place, want_ap)) = (ring(back), ring(drawn_type(&[Arc::new(art)])));
        same_lines(&place, &want_place);
        assert!(writer::same_appearance(&ap, &want_ap), "{what}: {ap:?}");
    }
}

/// Type in the art of an instance with a color adjustment is type in the adjusted colors, with the Offset
/// Path on its fill.
#[test]
fn type_in_an_instance_with_a_color_adjustment_stays_type_in_the_adjusted_colors() {
    let doc = type_in_an_instance_with(vec![fx("adjust.brightnessContrast", serde_json::json!({"brightness": 40.0}))]);
    let out = export_ai_editing(&doc, &opts()).unwrap();
    assert!(!out.warnings.iter().any(|w| w == writer::TYPE), "{:?}", out.warnings);
    let back = drawn_type(&read_back(&doc).layers);
    let [(ring, _, ap), (plain, ..)] = back.as_slice() else { panic!("two text objects: {back:?}") };
    assert_eq!((ring.as_deref(), plain.as_deref()), (Some("Ring"), Some("Plain")));
    let [AppearanceItem::Fill(fill)] = ap.items.as_slice() else { panic!("{ap:?}") };
    assert_ne!(fill.paint, solid(SKY), "the fill has the adjusted color");
    assert!(matches!(fill.effects.as_slice(), [e] if e.id == "path.offsetPath"), "{fill:?}");
}

/// Plain type in the art of an instance whose effects or perspective make outlines of it gives the
/// warning, and type that stays type there doesn't.
#[test]
fn type_that_the_effects_of_its_instance_make_outlines_of_gives_the_warning() {
    let moved = fx("distort.transform", serde_json::json!({"copies": 0, "moveH": 10.0}));
    let offset = fx("path.offsetPath", serde_json::json!({"offset": 3.0}));
    for (what, effect, projected, outlined) in [
        ("no effect", None, false, false),
        ("a Transform that moves it", Some(moved), false, false),
        ("a Warp", Some(old_warp()), false, true),
        ("an Offset Path", Some(offset), false, true),
        ("perspective", None, true, true),
    ] {
        let mut doc = one_swatch_document(300.0, 200.0);
        let plain = label(&mut doc, 20.0, 90.0, "Plain");
        put(&mut doc, plain);
        let mut doc = layer_as_symbol(doc, true);
        let id = doc.layers[0].children().unwrap()[0].id;
        let one = doc.node_mut(id).unwrap();
        one.appearance.effects.extend(effect);
        if projected {
            let attached = vectorcraft_doc::PerspectiveAttachment::new("left", 0.0);
            let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
            one.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment { projection, ..attached }));
        }
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == writer::TYPE), outlined, "{what}: {:?}", out.warnings);
    }
}

/// A document of one instance, with `effects`, of the symbol `Outer`, whose art is a group of an instance
/// of the symbol `Inner`, which is the type `Plain`.
fn type_in_a_nested_symbol_with(effects: Vec<vectorcraft_doc::Effect>) -> Document {
    let mut doc = one_swatch_document(300.0, 200.0);
    let plain = label(&mut doc, 20.0, 90.0, "Plain");
    doc.symbols.push(Symbol { name: "Inner".into(), art: Arc::new(plain), dynamic: false });
    let inner = instance(&mut doc, "Inner", Affine::IDENTITY);
    let art = group(&mut doc, vec![inner], false);
    doc.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(art), dynamic: false });
    let mut one = instance(&mut doc, "Outer", Affine::IDENTITY);
    one.appearance.effects = effects;
    put(&mut doc, one);
    doc
}

/// The warning is also given for the type of a symbol that the instance's symbol shows, which
/// perspective reaches, and for that of a symbol whose art is hidden in its definition, which an
/// instance shows.
#[test]
fn outlined_type_of_nested_and_hidden_symbol_art_gives_the_warning() {
    let mut hidden = one_swatch_document(300.0, 200.0);
    let mut plain = label(&mut hidden, 20.0, 90.0, "Plain");
    plain.visible = false;
    hidden.symbols.push(Symbol { name: "Hidden".into(), art: Arc::new(plain), dynamic: false });
    let one = instance(&mut hidden, "Hidden", Affine::IDENTITY);
    put(&mut hidden, one);
    let mut warped = hidden.clone();
    let id = warped.layers[0].children().unwrap()[0].id;
    warped.node_mut(id).unwrap().appearance.effects = vec![old_warp()];

    let nested = type_in_a_nested_symbol_with(vec![]);
    let mut projected = nested.clone();
    let id = projected.layers[0].children().unwrap()[0].id;
    let attached = vectorcraft_doc::PerspectiveAttachment::new("left", 0.0);
    let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
    projected.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment { projection, ..attached }));

    for (what, doc, outlined) in [
        ("hidden art", hidden, false),
        ("hidden art with a Warp", warped, true),
        ("a nested symbol", nested, false),
        ("a nested symbol in perspective", projected, true),
    ] {
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == writer::TYPE), outlined, "{what}: {:?}", out.warnings);
    }
}

/// A Warp of an instance bends the type of an instance without effects of its own in its symbol's art, and
/// the file has the outlines of that type, with the warning. A color adjustment leaves such an instance as
/// it is, on the canvas and in the file: its type stays type, without the warning.
#[test]
fn type_of_a_nested_symbol_is_outlined_only_by_an_effect_that_reaches_it() {
    let plain = type_in_a_nested_symbol_with(vec![]);
    let warped = type_in_a_nested_symbol_with(vec![old_warp()]);
    let bent = drawn_apart(&warped, &plain);
    assert_ne!(bent, 0, "the canvas bends the type");
    let out = export_ai_editing(&warped, &opts()).unwrap();
    assert!(out.warnings.iter().any(|w| w == writer::TYPE), "a Warp: {:?}", out.warnings);
    let back = read_back(&warped);
    let mut shown = vec![];
    paths(&back.layers, &mut shown);
    assert!(!shown.is_empty() && shown.iter().all(|n| matches!(n.kind, NodeKind::Path { .. })), "a Warp: {shown:?}");
    let off = drawn_apart(&back, &warped);
    assert!(off * 10 < bent, "the file has the bent type: {off} pixels off, where the Warp changes {bent}");

    // Black in this adjustment is white.
    let white = fx("adjust.hueSaturation", serde_json::json!({"lightness": 100.0}));
    let fill = |doc: &Document| {
        let inner = doc.symbols.iter().find(|s| s.name == "Inner").unwrap();
        let mut all = vec![];
        paths(std::slice::from_ref(&inner.art), &mut all);
        let [Node { kind: NodeKind::Text(t), .. }] = all.as_slice() else { panic!("one text object: {all:?}") };
        t.runs[0].style.fill.clone()
    };
    let black = fill(&read_back(&plain));
    let doc = type_in_a_nested_symbol_with(vec![white]);
    assert_eq!(drawn_apart(&doc, &plain), 0, "the canvas draws the type without the adjustment");
    let out = export_ai_editing(&doc, &opts()).unwrap();
    assert!(!out.warnings.iter().any(|w| w == writer::TYPE), "a color adjustment: {:?}", out.warnings);
    let back = read_back(&doc);
    let mut shown = vec![];
    paths(&back.layers, &mut shown);
    let [one] = shown.as_slice() else { panic!("one object: {shown:?}") };
    assert!(matches!(&one.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Inner"), "{one:?}");
    assert_eq!(fill(&back), black);
}

/// A color adjustment makes outlines of the type of an instance in a symbol's art or a pattern's tile,
/// whose type isn't put back, which gives the warning.
#[test]
fn type_that_a_color_adjustment_makes_outlines_of_gives_the_warning() {
    for place in ["a symbol's art", "a pattern's tile"] {
        let mut doc = one_swatch_document(300.0, 200.0);
        let plain = label(&mut doc, 20.0, 90.0, "Plain");
        doc.symbols.push(Symbol { name: "Inner".into(), art: Arc::new(plain), dynamic: false });
        let mut inner = instance(&mut doc, "Inner", Affine::IDENTITY);
        inner.appearance.effects = vec![fx("adjust.brightnessContrast", serde_json::json!({"brightness": 40.0}))];
        if place == "a pattern's tile" {
            let mut tile = vectorcraft_doc::PatternDef::new("Labels", vec![Arc::new(inner)]);
            tile.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
            doc.patterns.push(tile);
            let fill = FillLayer::new(Paint::Pattern { pattern: "Labels".into(), xf: Affine::IDENTITY });
            let n = painted(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 150.0)), vec![AppearanceItem::Fill(fill)]);
            put(&mut doc, n);
        } else {
            let art = group(&mut doc, vec![inner], false);
            doc.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(art), dynamic: false });
            let outer = instance(&mut doc, "Outer", Affine::IDENTITY);
            put(&mut doc, outer);
        }
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert!(out.warnings.iter().any(|w| w == writer::TYPE), "{place}: {:?}", out.warnings);
    }
}

#[test]
fn outlined_type_gives_the_warning_when_an_object_in_a_pattern_shares_its_id() {
    for (warped, tile_object) in [(true, "warped instance"), (false, "plain path")] {
        let mut doc = one_swatch_document(300.0, 200.0);
        let plain = label(&mut doc, 20.0, 90.0, "Plain");
        doc.symbols.push(Symbol { name: "Label".into(), art: Arc::new(plain), dynamic: false });
        let mut shown = instance(&mut doc, "Label", Affine::IDENTITY);
        shown.appearance.effects = vec![old_warp()];
        let leaf = square(&mut doc, Rect::new(5.0, 5.0, 20.0, 20.0), LEAF);
        let mut placed = if warped {
            doc.symbols.push(Symbol { name: "Leaf".into(), art: Arc::new(leaf), dynamic: false });
            let mut placed = instance(&mut doc, "Leaf", Affine::IDENTITY);
            placed.appearance.effects = vec![old_warp()];
            placed
        } else {
            leaf
        };
        placed.id = shown.id;
        put(&mut doc, shown);
        let mut tile = vectorcraft_doc::PatternDef::new("Leaves", vec![Arc::new(placed)]);
        tile.tile = Rect::new(0.0, 0.0, 30.0, 30.0);
        doc.patterns.push(tile);
        let fill = FillLayer::new(Paint::Pattern { pattern: "Leaves".into(), xf: Affine::IDENTITY });
        let n = painted(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 50.0)), vec![AppearanceItem::Fill(fill)]);
        put(&mut doc, n);
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert!(out.warnings.iter().any(|w| w == writer::TYPE), "{tile_object}: {:?}", out.warnings);
    }
}

/// An instance in a pattern's tile is measured where its symbol's 9-slice guides put the art, by the box
/// they cut before the art's effects: an Offset Path that stays within the tile leaves the pattern
/// defined by its tile.
#[test]
fn a_tile_measures_a_nine_slice_instance_by_the_box_of_the_art_before_its_effects() {
    let mut doc = one_swatch_document(200.0, 100.0);
    let mut leaf = square(&mut doc, Rect::new(0.0, 0.0, 20.0, 20.0), Color::rgb(1.0, 0.0, 0.0));
    leaf.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 2.0}))];
    doc.symbols.push(Symbol { name: "Leaf".into(), art: Arc::new(leaf), dynamic: false });
    doc.set_symbol_nine_slice("Leaf", Some(vectorcraft_doc::SymbolNineSlice::default()));
    // The instance draws from 1 to 45 across. Guides that cut the box of the larger art would put it
    // from -1 to 47, past the tile.
    let placed = instance(&mut doc, "Leaf", Affine::new([2.0, 0.0, 0.0, 1.0, 3.0, 5.0]));
    let mut tile = vectorcraft_doc::PatternDef::new("Leaves", vec![Arc::new(placed)]);
    tile.tile = Rect::new(0.0, 0.0, 46.0, 30.0);
    doc.patterns.push(tile);
    let fill = FillLayer::new(Paint::Pattern { pattern: "Leaves".into(), xf: Affine::IDENTITY });
    let n = painted(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), vec![AppearanceItem::Fill(fill)]);
    put(&mut doc, n);
    let out = export_ai_editing(&doc, &opts()).unwrap();
    assert!(!out.warnings.iter().any(|w| w == writer::PATTERN_FOLDED || w == writer::PATTERNS), "{:?}", out.warnings);
    let back = read_back(&doc);
    assert_eq!(back.pattern("Leaves").map(|p| p.tile.width()), Some(46.0));
    assert_eq!(drawn_apart(&doc, &back), 0);
}

/// Two type objects of a symbol's art with one id are told apart by their places: in an instance written
/// as that art each is type with its own words, color and Offset Path.
#[test]
fn two_type_objects_with_one_id_stay_type_in_an_instances_art() {
    let mut doc = one_swatch_document(300.0, 200.0);
    let mut first = label(&mut doc, 20.0, 50.0, "First");
    first.appearance = grown(SKY).into();
    let mut second = label(&mut doc, 20.0, 90.0, "Second");
    second.appearance = grown(LEAF).into();
    second.id = first.id;
    let art = group(&mut doc, vec![first, second], false);
    doc.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art: Arc::new(art) });
    let mut one = instance(&mut doc, "Badge", Affine::translate((5.0, 5.0)));
    one.isolate = true;
    put(&mut doc, one);
    let out = export_ai_editing(&doc, &opts()).unwrap();
    assert!(out.warnings.iter().any(|w| w == writer::SYMBOL_ART), "{:?}", out.warnings);
    let mut art = (*doc.symbols[0].art).clone();
    art.transform(Affine::translate((5.0, 5.0)), false);
    let want = [Arc::new(art)];
    assert_eq!(drawn_type(&want).len(), 2);
    same_drawn_type(&read_back(&doc).layers, &want, "the instance");
}

/// An instance that gives a new fill to type that the symbol's definition holds as outlines, for a Warp
/// on the group around it or for a Warp of its own beside type of the same id, is written as its art,
/// where that type has the new fill and the type beside it keeps its own.
#[test]
fn a_fill_given_to_type_that_warps_make_outlines_of_is_written_as_the_instances_art() {
    let red = solid(Color::rgb(1.0, 0.0, 0.0));
    let warp = || vec![fx("warp.arc", serde_json::json!({"bend": 30.0}))];
    let fill = |path: Vec<u32>| vec![vectorcraft_doc::SymbolOverride { path, fill: Some(red.clone()), ..Default::default() }];
    let in_a_group = dynamic_instance_doc(
        |doc| {
            let inside = text_node(doc, tag());
            let mut warped = group(doc, vec![inside], false);
            warped.appearance.effects = warp();
            let mut beside = text_node(doc, tag());
            beside.transform(Affine::translate((0.0, 20.0)), false);
            group(doc, vec![warped, beside], false)
        },
        fill(vec![0, 0]),
    );
    let with_one_id = dynamic_instance_doc(
        |doc| {
            let mut inside = text_node(doc, tag());
            inside.appearance.effects = warp();
            let mut beside = inside.clone();
            beside.transform(Affine::translate((0.0, 20.0)), false);
            group(doc, vec![inside, beside], false)
        },
        fill(vec![0]),
    );
    for (what, doc) in [("a group's Warp", in_a_group), ("type with one id", with_one_id)] {
        dynamic_instance_as_art(&doc);
        let mut all = vec![];
        paths(&read_back(&doc).layers, &mut all);
        // The changed type is on the line at 24, the type beside it on the line at 44.
        let mut fills = [vec![], vec![]];
        for n in &all {
            let beside = n.geometric_bounds().unwrap().y0 > 30.0;
            let paint = if let NodeKind::Text(t) = &n.kind { t.runs[0].style.fill.clone() } else { n.appearance.fill_paint() };
            fills[usize::from(beside)].push(paint);
        }
        let [changed, beside] = &fills;
        assert!(!changed.is_empty() && changed.iter().all(|f| *f == red), "{what}: {changed:?}");
        assert!(!beside.is_empty() && !beside.contains(&red), "{what}: {beside:?}");
    }
}
