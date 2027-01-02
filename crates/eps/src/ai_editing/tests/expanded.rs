//! Symbol instances written as their symbol's art where live effects change that art or the instance.

use craft_geom::{ParamCurve, Point};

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

/// A Warp of an instance that makes outlines of the line under spaces in its art gives the warning. One
/// on the art of a frame of spaces without a line doesn't, and neither does one on that of underlined
/// spaces on a path or in vertical type, whose lines aren't drawn.
#[test]
fn a_warp_of_an_instance_on_underlined_spaces_gives_the_warning() {
    let point = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 90.0), "     ", style(18.0, Color::BLACK));
    let vertical = vectorcraft_doc::TextObject { vertical: true, ..point.clone() };
    for (what, mut t, underline, drawn) in [
        ("point type", point, true, true),
        ("a frame without a line", blank_type("     ", false), false, false),
        ("type on a path", blank_type("     ", true), true, false),
        ("vertical type", vertical, true, false),
    ] {
        t.runs[0].style.underline = underline;
        let mut doc = one_swatch_document(300.0, 200.0);
        let spaces = text_node(&mut doc, t);
        put(&mut doc, spaces);
        let doc = layer_as_symbol(doc, true);
        for warped in [false, true] {
            let mut doc = doc.clone();
            let id = doc.layers[0].children().unwrap()[0].id;
            doc.node_mut(id).unwrap().appearance.effects.extend(warped.then(old_warp));
            let out = export_ai_editing(&doc, &opts()).unwrap();
            assert_eq!(out.warnings.iter().any(|w| w == writer::TYPE), drawn && warped, "{what}, warped: {warped}: {:?}", out.warnings);
        }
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

/// A Warp and a color adjustment of an instance, and those of a group around one, reach the type of an
/// instance without effects of its own in the symbol's art. The canvas draws that type with the effect,
/// and the file has its outlines as drawn, which gives the warning.
#[test]
fn type_of_a_nested_symbol_that_the_effects_around_it_reach_becomes_outlines() {
    // Black in this adjustment is white.
    let white = || fx("adjust.hueSaturation", serde_json::json!({"lightness": 100.0}));
    let plain = type_in_a_nested_symbol_with(vec![]);
    let grouped = |effect: vectorcraft_doc::Effect| {
        let mut doc = plain.clone();
        let id = doc.layers[0].children().unwrap()[0].id;
        let member = Arc::unwrap_or_clone(doc.remove(id).unwrap());
        let mut around = group(&mut doc, vec![member], false);
        around.appearance.effects = vec![effect];
        put(&mut doc, around);
        doc
    };
    for (what, doc) in [
        ("a Warp", type_in_a_nested_symbol_with(vec![old_warp()])),
        ("a color adjustment", type_in_a_nested_symbol_with(vec![white()])),
        ("a Warp of a group", grouped(old_warp())),
        ("a color adjustment of a group", grouped(white())),
    ] {
        let changed = drawn_apart(&doc, &plain);
        assert!(changed > 0, "{what}: the canvas draws the type with the effect");
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert!(out.warnings.iter().any(|w| w == writer::TYPE), "{what}: {:?}", out.warnings);
        let back = read_back(&doc);
        if what == "a Warp" {
            let off = drawn_apart(&back, &doc);
            assert!(off * 10 < changed, "the file has the bent type: {off} pixels off, where the Warp changes {changed}");
        }
        let mut shown = vec![];
        paths(&back.layers, &mut shown);
        let outlines = shown.iter().filter(|n| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })).count();
        assert!(outlines > 0, "{what}: {shown:?}");
        assert_eq!(outlines, shown.len(), "{what}: neither an instance nor type is left: {shown:?}");
    }
}

/// A Warp of a group makes outlines of the type that an instance in it shows through eight and nine symbols in
/// one another, which gives the warning.
#[test]
fn a_warp_around_type_deep_in_symbols_gives_the_warning() {
    for symbols in [8, 9] {
        let mut doc = one_swatch_document(300.0, 200.0);
        let mut art = label(&mut doc, 20.0, 90.0, "Plain");
        for level in 0..symbols {
            let name = format!("Level {level}");
            doc.symbols.push(Symbol { name: name.clone(), art: Arc::new(art), dynamic: false });
            art = instance(&mut doc, &name, Affine::IDENTITY);
        }
        let mut around = group(&mut doc, vec![art], false);
        around.appearance.effects = vec![old_warp()];
        put(&mut doc, around);
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert!(out.warnings.iter().any(|w| w == writer::TYPE), "{symbols} symbols: {:?}", out.warnings);
        let back = read_back(&doc);
        let mut shown = vec![];
        paths(&back.layers, &mut shown);
        let outlines = shown.iter().filter(|n| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })).count();
        assert!(outlines > 0, "{symbols} symbols: {shown:?}");
        assert_eq!(outlines, shown.len(), "{symbols} symbols: neither an instance nor type is left: {shown:?}");
    }
}

/// A Warp of a group in an opacity mask makes outlines of the type that an instance in that group shows, which
/// gives the warning. Without the Warp the instance keeps its type.
#[test]
fn a_warp_in_an_opacity_mask_around_an_instance_of_type_gives_the_warning() {
    for warped in [true, false] {
        let mut doc = one_swatch_document(300.0, 200.0);
        let plain = label(&mut doc, 20.0, 90.0, "Plain");
        doc.symbols.push(Symbol { name: "Inner".into(), art: Arc::new(plain), dynamic: false });
        let inner = instance(&mut doc, "Inner", Affine::IDENTITY);
        let mut art = group(&mut doc, vec![inner], false);
        art.appearance.effects.extend(warped.then(old_warp));
        let square = masked_square(&mut doc, art);
        put(&mut doc, square);
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == writer::TYPE), warped, "warped: {warped}, {:?}", out.warnings);
    }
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

/// What each path the canvas draws on the layers of `doc` looks like, in order ([`path_shapes`]).
fn drawn_on_canvas(doc: &Document) -> Vec<(Vec<Point>, usize)> {
    let layers = vectorcraft_effects::WrittenLayers { non_printing: true, ..Default::default() };
    let baked = vectorcraft_effects::bake_document_placing_symbols(doc, true, layers);
    path_shapes(baked.as_ref().unwrap_or(doc))
}

/// The ends and the middle of each segment of each path of `doc`, which has no effects, and how many
/// anchors the path has.
fn path_shapes(doc: &Document) -> Vec<(Vec<Point>, usize)> {
    let mut all = vec![];
    paths(&doc.layers, &mut all);
    let shape = |p: &PathData| {
        let points = p.to_bezpath().segments().flat_map(|s| [0.0, 0.5, 1.0].map(|t| s.eval(t))).collect();
        (points, p.subpaths.iter().map(|s| s.anchors.len()).sum())
    };
    all.iter().filter_map(Node::path_data).map(shape).collect()
}

fn assert_same_shapes(got: &[(Vec<Point>, usize)], want: &[(Vec<Point>, usize)], what: &str) {
    assert!(!want.is_empty(), "{what}");
    assert_eq!(got.len(), want.len(), "{what}: {got:?}, on the canvas {want:?}");
    // The two can start at different anchors.
    let on = |a: &[Point], b: &[Point]| a.iter().all(|p| b.iter().any(|q| p.distance(*q) < 0.05));
    for ((got, anchors), (want, want_anchors)) in got.iter().zip(want) {
        assert!(!want.is_empty(), "{what}");
        assert!(on(got, want) && on(want, got), "{what}: {got:?}, on the canvas {want:?}");
        assert_eq!(anchors, want_anchors, "{what}");
    }
}

/// `Badge`, a 20 pt square with `effect` in a group, placed by `xf` on a 300 × 300 page.
fn shaped_badge(effect: vectorcraft_doc::Effect, xf: Affine) -> Document {
    let mut doc = one_swatch_document(300.0, 300.0);
    let mut art = square(&mut doc, Rect::new(-10.0, -10.0, 10.0, 10.0), LEAF);
    art.appearance.effects = vec![effect];
    put(&mut doc, art);
    let mut doc = layer_as_symbol(doc, true);
    let id = doc.layers[0].children().unwrap()[0].id;
    doc.node_mut(id).unwrap().kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf };
    doc
}

/// Effects that change the shape of a symbol's art have their own size and direction in each instance,
/// as on the canvas, whatever the instance does with the art. An instance that only moves it stays an
/// instance.
#[test]
fn effects_in_a_symbols_art_have_their_size_in_each_instance() {
    let at = |xf: Affine| Affine::translate((150.0, 120.0)) * xf;
    let placed = [
        ("scaled", Affine::scale(7.0)),
        ("stretched", Affine::scale_non_uniform(7.0, 3.0)),
        ("turned", Affine::rotate(0.5) * Affine::scale(4.0)),
        ("mirrored", Affine::scale_non_uniform(-4.0, 4.0)),
        ("small", Affine::scale(0.5)),
    ];
    let effects = [
        fx("path.offsetPath", serde_json::json!({"offset": 10})),
        fx("distort.zigZag", serde_json::json!({})),
        fx("stylize.roundCorners", serde_json::json!({"radius": 2})),
        fx("distort.transform", serde_json::json!({"moveH": 12, "moveV": 5, "copies": 1})),
    ];
    for effect in effects {
        for (how, xf) in placed {
            let what = format!("{}, {how}", effect.id);
            let doc = shaped_badge(effect.clone(), at(xf));
            let (private, warnings) = private_data(&doc, &opts()).unwrap();
            assert!(warnings.iter().any(|w| w == writer::SYMBOL_ART), "{what}: {warnings:?}");
            let back = crate::ai_alone(&private.data).unwrap().0;
            assert_same_shapes(&path_shapes(&back), &drawn_on_canvas(&doc), &what);
        }
        let back = read_back(&shaped_badge(effect.clone(), at(Affine::IDENTITY)));
        let one = &back.layers[0].children().unwrap()[0];
        assert!(matches!(one.kind, NodeKind::SymbolInstance { .. }), "{}: moved", effect.id);
    }
}

/// What the canvas shows of each path of the opacity masks of the paths on the layers of `doc`, as
/// [`path_shapes`].
fn drawn_in_masks(doc: &Document) -> Vec<(Vec<Point>, usize)> {
    let baked = baked(doc);
    let mut all = vec![];
    paths(&baked.as_ref().unwrap_or(doc).layers, &mut all);
    let mut masks = Document::new(1.0, 1.0);
    masks.layers = all.iter().filter_map(|n| n.extras().mask.as_ref()).map(|m| m.art.clone()).collect();
    path_shapes(&masks)
}

/// An effect whose plug-in is missing gives one warning, on a path, in the art of a scaled instance and in
/// an opacity mask with or without an art style on its owner. The effects after it are written as the
/// canvas draws them. Without it there is no warning.
#[test]
fn an_effect_left_incomplete_gives_a_warning_and_the_effects_after_it_stay() {
    let absent = || vectorcraft_doc::Effect { id: "plugin.test.eps.absent".into(), params: serde_json::json!({}), visible: true };
    let offset = || fx("path.offsetPath", serde_json::json!({"offset": 10}));
    let on_path = |effects: Vec<vectorcraft_doc::Effect>| {
        let mut doc = one_swatch_document(300.0, 300.0);
        let mut art = square(&mut doc, Rect::new(100.0, 100.0, 120.0, 120.0), LEAF);
        art.appearance.effects = effects;
        put(&mut doc, art);
        doc
    };
    let in_instance = |effects: Vec<vectorcraft_doc::Effect>| {
        let mut doc = shaped_badge(offset(), Affine::translate((150.0, 120.0)) * Affine::scale(4.0));
        Arc::make_mut(&mut Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap()[0]).appearance.effects = effects;
        doc
    };
    let in_mask = |effects: Vec<vectorcraft_doc::Effect>, styled| {
        let mut doc = one_swatch_document(300.0, 300.0);
        let mut mask = square(&mut doc, Rect::new(100.0, 100.0, 120.0, 120.0), Color::WHITE);
        mask.appearance.effects = effects;
        let mut art = square(&mut doc, Rect::new(90.0, 90.0, 130.0, 130.0), LEAF);
        if styled {
            art.appearance.effects.push(drop_shadow());
        }
        art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
        put(&mut doc, art);
        doc
    };
    let both = || [vec![absent(), offset()], vec![offset()]];
    type Drawn = fn(&Document) -> Vec<(Vec<Point>, usize)>;
    let cases: [(&str, [Document; 2], Drawn); _] = [
        ("on a path", both().map(on_path), drawn_on_canvas),
        ("in an instance", both().map(in_instance), drawn_on_canvas),
        ("in a mask", both().map(|effects| in_mask(effects, false)), drawn_in_masks),
        ("in a styled object's mask", both().map(|effects| in_mask(effects, true)), drawn_in_masks),
    ];
    for (what, [incomplete, whole], drawn) in cases {
        for (doc, count) in [(&incomplete, 1), (&whole, 0)] {
            let warnings = export_ai_editing(doc, &opts()).unwrap().warnings;
            assert_eq!(warnings.iter().filter(|w| *w == writer::INCOMPLETE_EFFECTS).count(), count, "{what}: {warnings:?}");
        }
        let canvas = drawn(&incomplete);
        assert_same_shapes(&canvas, &drawn(&whole), what);
        assert_same_shapes(&drawn(&read_back(&incomplete)), &canvas, what);
    }
}

/// A Warp follows the box of the art, so an instance that scales it evenly stays an instance. One that
/// turns, mirrors or stretches it is written as its art.
#[test]
fn an_even_scale_keeps_an_instance_of_warped_art() {
    let placed = [
        ("scaled", Affine::scale(4.0), true),
        ("turned", Affine::rotate(0.5), false),
        ("mirrored", Affine::scale_non_uniform(1.0, -1.0), false),
        ("stretched", Affine::scale_non_uniform(4.0, 2.0), false),
    ];
    // One measured with the strokes of the art, which keep their weight, has a size of its own.
    let own_size = shaped_badge(fx("warp.arc", serde_json::json!({"bend": 50, "strokeBounds": true})), Affine::scale(4.0));
    assert!(!matches!(read_back(&own_size).layers[0].children().unwrap()[0].kind, NodeKind::SymbolInstance { .. }));
    for (how, xf, live) in placed {
        let doc = shaped_badge(fx("warp.arc", serde_json::json!({"bend": 50})), Affine::translate((150.0, 120.0)) * xf);
        let back = read_back(&doc);
        let one = &back.layers[0].children().unwrap()[0];
        assert_eq!(matches!(one.kind, NodeKind::SymbolInstance { .. }), live, "{how}");
        if !live {
            assert_same_shapes(&path_shapes(&back), &drawn_on_canvas(&doc), how);
        }
    }
}

/// Outline Object gives the same shape at any size, and an Offset Path of 0 changes nothing, so their
/// instances stay instances.
#[test]
fn an_effect_that_keeps_the_shape_keeps_an_instance() {
    let turned = Affine::translate((150.0, 120.0)) * Affine::rotate(0.5) * Affine::scale(4.0);
    let back = read_back(&shaped_badge(fx("path.outlineObject", serde_json::json!({})), turned));
    assert!(matches!(back.layers[0].children().unwrap()[0].kind, NodeKind::SymbolInstance { .. }));
    let back = read_back(&shaped_badge(fx("path.offsetPath", serde_json::json!({"offset": 0})), Affine::scale(4.0)));
    assert!(matches!(back.layers[0].children().unwrap()[0].kind, NodeKind::SymbolInstance { .. }));

    // Neither does an effect of what draws nothing. The same effect on what draws makes the instance art.
    let kept = |change: &dyn Fn(&mut Document, &mut Node)| {
        let mut doc = shaped_badge(fx("path.offsetPath", serde_json::json!({"offset": 0})), turned);
        let mut art = (*doc.symbols[0].art).clone();
        change(&mut doc, &mut art);
        doc.symbols[0].art = Arc::new(art);
        matches!(read_back(&doc).layers[0].children().unwrap()[0].kind, NodeKind::SymbolInstance { .. })
    };
    let offset = || fx("path.offsetPath", serde_json::json!({"offset": 3}));
    let stroked = |change: &dyn Fn(&mut StrokeLayer)| {
        kept(&|_, art| {
            let mut stroke = StrokeLayer { effects: vec![offset()], ..StrokeLayer::new(solid(SKY), 1.0) };
            change(&mut stroke);
            let path = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
            path.appearance.effects.clear();
            path.appearance.items.retain(|i| i.is_fill());
            path.appearance.items.push(AppearanceItem::Stroke(stroke));
        })
    };
    assert!(stroked(&|s| s.visible = false), "a hidden stroke");
    assert!(stroked(&|s| s.paint = Paint::None), "a stroke without a paint");
    assert!(stroked(&|s| s.width = 0.0), "a stroke without a width");
    assert!(!stroked(&|_| {}), "a stroke that draws");
    let member = |change: &dyn Fn(&mut Node)| {
        kept(&|doc, art| {
            let mut beside = square(doc, Rect::new(-4.0, -4.0, 4.0, 4.0), SKY);
            beside.appearance.effects = vec![offset()];
            change(&mut beside);
            let members = art.children_mut().unwrap();
            Arc::make_mut(&mut members[0]).appearance.effects.clear();
            members.push(Arc::new(beside));
        })
    };
    assert!(member(&|n| n.visible = false), "a hidden object");
    assert!(!member(&|_| {}), "an object that draws");
    // At 0% opacity it can still cut its shape out of a knockout group.
    assert!(!member(&|n| n.opacity = 0.0), "an object at 0% opacity");
}

/// So have those in a symbol with 9-slice guides, also when the instance places it at its natural size,
/// which its definition has.
#[test]
fn effects_in_a_sliced_symbols_art_have_their_size() {
    let made = |xf: Option<Affine>| {
        let mut doc = shaped_badge(fx("path.offsetPath", serde_json::json!({"offset": 3})), Affine::IDENTITY);
        doc.unknown.insert("symbolSizes".into(), serde_json::json!({"Badge": [80.0, 80.0]}));
        doc.set_symbol_nine_slice("Badge", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let xf = Affine::translate((150.0, 120.0)) * xf.unwrap_or_else(|| doc.symbol_natural_xf("Badge"));
        let id = doc.layers[0].children().unwrap()[0].id;
        doc.node_mut(id).unwrap().kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf };
        doc
    };
    assert_ne!(made(None).symbol_natural_xf("Badge").as_coeffs()[0], 1.0);
    for (what, xf) in [("natural size", None), ("stretched", Some(Affine::scale_non_uniform(6.0, 3.0)))] {
        let doc = made(xf);
        assert_same_shapes(&path_shapes(&read_back(&doc)), &drawn_on_canvas(&doc), what);
    }
}

/// Art with an opacity mask that has effects can't be baked where it is placed, and the save says so, also
/// when nothing but the mask has any.
#[test]
fn effects_that_keep_their_size_in_the_symbol_warn() {
    let warned = |xf: Affine, large: bool, only_mask: bool| {
        let mut doc = shaped_badge(fx("path.offsetPath", serde_json::json!({"offset": 3})), Affine::translate((150.0, 120.0)) * xf);
        let mut mask = square(&mut doc, Rect::new(-9.0, -9.0, 9.0, 9.0), Color::WHITE);
        mask.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 1}))];
        let art = Arc::make_mut(&mut doc.symbols[0].art);
        let masked = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        if only_mask {
            masked.appearance.effects.clear();
        }
        let doc = if large { on_large_canvas(doc) } else { doc };
        export_ai_editing(&doc, &opts()).unwrap().warnings.iter().any(|w| w == writer::SYMBOL_SIZE_EFFECTS)
    };
    for (large, only_mask) in [(false, false), (true, false), (false, true), (true, true)] {
        let what = format!("large canvas: {large}, only the mask has an effect: {only_mask}");
        assert!(warned(Affine::scale(4.0), large, only_mask) && !warned(Affine::IDENTITY, large, only_mask), "{what}");
    }

    // So with a symbol that has such a mask and shows one whose art has effects.
    let holder = |xf: Affine| {
        let mut doc = shaped_badge(fx("path.offsetPath", serde_json::json!({"offset": 3})), Affine::IDENTITY);
        let badge = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().remove(0);
        let mut masked = square(&mut doc, Rect::new(20.0, -10.0, 40.0, 10.0), SKY);
        let mut mask = square(&mut doc, Rect::new(22.0, -8.0, 38.0, 8.0), Color::WHITE);
        mask.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 1}))];
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        let art = group(&mut doc, vec![(*badge).clone(), masked], false);
        doc.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(art) });
        let outer = instance(&mut doc, "Outer", Affine::translate((150.0, 120.0)) * xf);
        put(&mut doc, outer);
        export_ai_editing(&doc, &opts()).unwrap().warnings.iter().any(|w| w == writer::SYMBOL_SIZE_EFFECTS)
    };
    assert!(holder(Affine::rotate(0.5)) && !holder(Affine::IDENTITY));
}

/// `doc`, whose layer holds an instance, saved and read back: whether that is an instance still. The shapes
/// it draws on the canvas are checked when it isn't.
fn stays_an_instance(doc: &Document, what: &str) -> bool {
    let back = read_back(doc);
    let live = matches!(back.layers[0].children().unwrap()[0].kind, NodeKind::SymbolInstance { .. });
    if !live {
        assert_same_shapes(&path_shapes(&back), &drawn_on_canvas(doc), what);
    }
    live
}

/// Baking makes art of an instance with a Warp, or in a group with a Pathfinder effect, with the lengths of
/// its symbol's effects in it. An evenly scaled instance of the symbol that shows it draws them at their size.
#[test]
fn lengths_in_a_symbol_keep_their_size_under_the_effects_of_another() {
    let placed = |outer_effect: &str, xf: Affine| {
        let mut doc = shaped_badge(fx("path.offsetPath", serde_json::json!({"offset": 3})), Affine::IDENTITY);
        let mut inner = Arc::unwrap_or_clone(Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().remove(0));
        let art = if outer_effect == "warp.arc" {
            inner.appearance.effects = vec![fx(outer_effect, serde_json::json!({"bend": 50}))];
            inner
        } else {
            let beside = square(&mut doc, Rect::new(5.0, 5.0, 30.0, 30.0), LEAF);
            let mut joined = group(&mut doc, vec![inner, beside], false);
            joined.appearance.effects = vec![fx(outer_effect, serde_json::json!({}))];
            joined
        };
        doc.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(art) });
        let outer = instance(&mut doc, "Outer", Affine::translate((150.0, 120.0)) * xf);
        put(&mut doc, outer);
        doc
    };
    for effect in ["warp.arc", "pathfinder.add"] {
        assert!(!stays_an_instance(&placed(effect, Affine::scale(4.0)), effect), "{effect}: scaled");
        assert!(stays_an_instance(&placed(effect, Affine::IDENTITY), effect), "{effect}: moved");
    }
}

/// The strips that Trap adds have its thickness in each instance. The other Pathfinder effects give the same
/// shapes at any size, so an instance of their art stays an instance.
#[test]
fn the_strips_of_a_trap_have_their_thickness_in_each_instance() {
    let placed = |effect: vectorcraft_doc::Effect, xf: Affine| {
        let mut doc = shaped_badge(fx("path.offsetPath", serde_json::json!({"offset": 0})), Affine::translate((150.0, 120.0)) * xf);
        let beside = square(&mut doc, Rect::new(10.0, -10.0, 30.0, 10.0), GOLD);
        let art = Arc::make_mut(&mut doc.symbols[0].art);
        let members = art.children_mut().unwrap();
        Arc::make_mut(&mut members[0]).appearance.effects.clear();
        members.push(Arc::new(beside));
        art.appearance.effects = vec![effect];
        doc
    };
    let trap = || fx("pathfinder.trap", serde_json::json!({"thickness": 2.0}));
    let scaled = placed(trap(), Affine::scale(4.0));
    assert_eq!(drawn_on_canvas(&scaled).len(), 3, "the two squares and a strip");
    assert!(!stays_an_instance(&scaled, "scaled"));
    assert!(!stays_an_instance(&placed(trap(), Affine::rotate(0.5)), "turned"));
    assert!(stays_an_instance(&placed(trap(), Affine::IDENTITY), "moved"));
    assert!(stays_an_instance(&placed(fx("pathfinder.divide", serde_json::json!({})), Affine::scale(4.0)), "Divide"));
}

/// The same in a symbol inside another, on an instance with an effect of its own, in an
/// inline graphic and on a large canvas.
#[test]
fn effects_in_a_symbols_art_have_their_size_wherever_it_is_placed() {
    let offset = || fx("path.offsetPath", serde_json::json!({"offset": 3}));
    let xf = Affine::translate((150.0, 120.0)) * Affine::scale(4.0);
    let mut nested = shaped_badge(offset(), Affine::scale(2.0));
    let inner = Arc::make_mut(&mut nested.layers[0]).children_mut().unwrap().remove(0);
    nested.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: inner });
    let outer = instance(&mut nested, "Outer", xf);
    put(&mut nested, outer);
    let mut own = shaped_badge(offset(), xf);
    let id = own.layers[0].children().unwrap()[0].id;
    own.node_mut(id).unwrap().appearance.effects.push(offset());
    for (what, doc) in [("nested", nested), ("own effect", own), ("large canvas", on_large_canvas(shaped_badge(offset(), xf)))] {
        assert_same_shapes(&path_shapes(&read_back(&doc)), &drawn_on_canvas(&doc), what);
    }

    let mut doc = shaped_badge(offset(), xf);
    let mut line = label(&mut doc, 20.0, 60.0, "I");
    if let NodeKind::Text(t) = &mut line.kind {
        let inline = Some(vectorcraft_doc::InlineArt::new("Badge"));
        t.runs.push(vectorcraft_doc::TextRun { text: vectorcraft_doc::text::INLINE_CHAR.to_string(), inline, ..t.runs[0].clone() });
    }
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().clear();
    put(&mut doc, line);
    let grown = |d: &Document| {
        // The graphic is the only green path.
        let mut all = vec![];
        paths(&d.layers, &mut all);
        let green = all.iter().filter(|n| n.appearance.fill().is_some_and(|f| f.paint == solid(LEAF)));
        green.filter_map(|n| n.geometric_bounds()).map(|b| b.width()).fold(0.0, f64::max)
    };
    let with = grown(&read_back(&doc));
    Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap()[0] = {
        let mut plain = (*doc.symbols[0].art.children().unwrap()[0]).clone();
        plain.appearance.effects.clear();
        Arc::new(plain)
    };
    let without = grown(&read_back(&doc));
    assert!(without > 0.0 && (with - without - 6.0).abs() < 0.05, "3 pt more on each side: {with}, {without} without the effect");
}
