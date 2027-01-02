//! Symbols whose art only some of their instances' appearances read, which have a copy while the document
//! is baked.

use vectorcraft_doc::live::EnvelopeOptions;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{BlendPairMatches, BlendSpec, ClipPaintBounds, Effect, GraphDesign, PatternDef, PatternEdit, RepeatSpec};

use super::super::read_symbols::{Tree, join};
use super::*;

/// A document with the symbol `S`, whose art has a template sublayer.
fn with_symbol() -> Document {
    let mut doc = Document::new(200.0, 100.0);
    let mut art = dressed(&mut doc, None, true);
    art.appearance = Default::default();
    doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    doc
}

/// A live Transform effect, which reads the art of the object it is on.
fn transform() -> Effect {
    Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5}), visible: true }
}

/// An instance of `symbol` with a Transform effect.
fn read_instance(doc: &mut Document, symbol: &str) -> Node {
    let mut n = instance(doc, symbol, Affine::IDENTITY);
    n.appearance.effects.push(transform());
    n
}

/// A repeat whose one source is an instance of `symbol`.
fn repeat_of(doc: &mut Document, symbol: &str) -> Node {
    let source = instance(doc, symbol, Affine::IDENTITY);
    Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(source)], 3, Some(40.0))))
}

fn symbol_names(doc: &Document) -> Vec<&str> {
    doc.symbols.iter().map(|s| s.name.as_str()).collect()
}

/// The symbol and the name of every instance in `n`, its opacity masks included.
fn shown(n: &Node) -> Vec<(String, Option<String>)> {
    let mut found = vec![];
    walk_with_masks(n, &mut |n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            found.push((symbol.clone(), n.name.clone()));
        }
    });
    found
}

/// A saved file has a symbol once when an effect reads one instance of it and a repeat, a blend or an
/// envelope places another, and so has the opened file when it is saved again.
#[test]
fn a_symbol_that_is_read_and_placed_is_saved_once() {
    for holder in ["repeat", "blend", "envelope"] {
        let mut doc = with_symbol();
        let placing = match holder {
            "repeat" => repeat_of(&mut doc, "S"),
            "blend" => {
                let keys = [0.0, 60.0].map(|x| Arc::new(instance(&mut doc, "S", Affine::translate((x, 0.0)))));
                Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec: Box::default() })
            }
            _ => {
                let (_, kind) = live_envelope_kinds().remove(0);
                let mut envelope = envelope_node(&mut doc, kind, 50.0, false, EnvelopeOptions::NEW);
                let NodeKind::Envelope { content, .. } = &mut envelope.kind else { panic!("an envelope") };
                content[0] = Arc::new(instance(&mut doc, "S", Affine::IDENTITY));
                envelope
            }
        };
        put(&mut doc, placing);
        let reading = read_instance(&mut doc, "S");
        put(&mut doc, reading);
        assert_eq!(symbol_names(&doc.with_read_symbols_apart()), ["S", "S read"], "{holder}: the pages");

        let back = read_back(&doc);
        assert_eq!(symbol_names(&back), ["S"], "{holder}: opened");
        assert_eq!(symbol_names(&read_back(&back)), ["S"], "{holder}: saved again");
    }
}

/// The instances that showed a copy show the symbol again wherever they are: on a layer, in an opacity
/// mask, as the source of a repeat, which loses the name the copy gave it, and in the objects kept as
/// they were before baking. The symbol keeps its art.
#[test]
fn instances_show_the_symbol_again_in_place_of_its_copy() {
    let mut doc = with_symbol();
    let placing = repeat_of(&mut doc, "S");
    put(&mut doc, placing);
    let mut read_repeat = repeat_of(&mut doc, "S");
    read_repeat.appearance.effects = vec![transform()];
    put(&mut doc, read_repeat);
    let masking = read_instance(&mut doc, "S");
    let mut masked = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(masking, true)));
    let masked_id = masked.id;
    put(&mut doc, masked);

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    let (copy, named) = (("S read".to_owned(), None), ("S read".to_owned(), Some("S".to_owned())));
    let before = shown(&apart.layers[0]);
    assert!(before.contains(&copy) && before.contains(&named), "the mask and the source of the repeat: {before:?}");
    let mut kept = Arc::new(apart.node(masked_id).unwrap().clone());
    assert_eq!(shown(&kept), [copy]);

    let left_out = join(&mut apart, &doc, &copies, std::iter::once((Tree::Layers, &mut kept)));
    assert_eq!(left_out, HashSet::from(["S read".to_owned()]));
    assert_eq!(apart.symbols, doc.symbols);
    assert_eq!(shown(&apart.layers[0]), shown(&doc.layers[0]));
    assert_eq!(shown(&kept), [("S".to_owned(), None)]);
}

/// The copy of a symbol goes when the symbol's own art shows another symbol both read and unread, so
/// that it holds a copy of that one as well.
#[test]
fn the_copy_of_a_symbol_that_shows_a_copy_itself_goes() {
    let mut doc = with_symbol();
    let art = vec![Arc::new(instance(&mut doc, "S", Affine::IDENTITY)), Arc::new(read_instance(&mut doc, "S"))];
    let holder = Node::group(doc.alloc_id(), art);
    doc.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(holder) });
    let placing = repeat_of(&mut doc, "Holder");
    put(&mut doc, placing);
    let reading = read_instance(&mut doc, "Holder");
    put(&mut doc, reading);

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    let symbols = |art: &Node| shown(art).into_iter().map(|(symbol, _)| symbol).collect::<Vec<_>>();
    assert_eq!(symbols(&apart.symbols[1].art), ["S", "S read"], "the symbol");
    assert_eq!(symbols(&apart.symbols[3].art), ["S read", "S read"], "its copy");
    let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
    assert_eq!(left_out.len(), 2, "{left_out:?}");
    assert_eq!(apart.symbols, doc.symbols);
}

/// The source of a repeat that still shows a copy keeps the name the copy gave it, by which a Template
/// Repeater finds its area, when the symbol in its opacity mask is shown again.
#[test]
fn a_source_that_still_shows_a_copy_keeps_its_name() {
    let mut doc = with_symbol();
    let mut other = doc.symbols[0].clone();
    other.name = "Other".into();
    doc.symbols.push(other);
    for symbol in ["S", "Other"] {
        let placing = repeat_of(&mut doc, symbol);
        put(&mut doc, placing);
    }
    let masking = read_instance(&mut doc, "Other");
    let mut source = instance(&mut doc, "S", Affine::IDENTITY);
    source.extras_mut().mask = Some(Box::new(OpacityMask::new(masking, true)));
    let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(source)], 3, Some(40.0))));
    repeat.appearance.effects = vec![transform()];
    let id = repeat.id;
    put(&mut doc, repeat);

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    let copy = apart.symbols.iter_mut().find(|s| s.name == "S read").unwrap();
    Arc::make_mut(&mut copy.art).children_mut().unwrap().remove(0);
    let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
    assert_eq!(left_out, HashSet::from(["Other read".to_owned()]));
    let want = [("S read".to_owned(), Some("S".to_owned())), ("Other".to_owned(), None)];
    assert_eq!(shown(apart.node(id).unwrap()), want);
}

/// The source of a repeat that has a name of its own keeps it when a source without a name, in the art of
/// another symbol, has the same id. Its name can be the one that the other source has with a copy.
#[test]
fn a_named_source_keeps_its_name_beside_one_without_a_name_and_with_its_id() {
    for own_name in ["Tile", "S"] {
        let mut doc = with_symbol();
        let placing = repeat_of(&mut doc, "S");
        put(&mut doc, placing);
        let source = read_instance(&mut doc, "S");
        for (symbol, name) in [("Plain", None), ("Named", Some(own_name))] {
            let mut source = source.clone();
            source.name = name.map(String::from);
            let art = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(source)], 3, Some(40.0))));
            doc.symbols.push(Symbol { dynamic: false, name: symbol.into(), art: Arc::new(art) });
        }

        let (mut apart, copies) = doc.read_symbols_apart().unwrap();
        assert_eq!(shown(&apart.symbols[1].art), [("S read".to_owned(), Some("S".to_owned()))]);
        assert_eq!(shown(&apart.symbols[2].art), [("S read".to_owned(), Some(own_name.to_owned()))]);
        join(&mut apart, &doc, &copies, std::iter::empty());
        assert_eq!(apart.symbols, doc.symbols, "named {own_name}");
    }
}

/// The source of a repeat in the art of a copy that stays loses the name it got with another copy, which
/// goes: it had no name in the art of the symbol.
#[test]
fn a_source_in_a_copy_that_stays_loses_the_name_another_copy_gave_it() {
    let mut doc = with_symbol();
    let repeat = repeat_of(&mut doc, "S");
    let first = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    let holder = Node::group(doc.alloc_id(), vec![Arc::new(first), Arc::new(repeat)]);
    doc.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(holder) });
    let placing = repeat_of(&mut doc, "Holder");
    put(&mut doc, placing);
    let reading = read_instance(&mut doc, "Holder");
    put(&mut doc, reading);

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    let holder = apart.symbols.iter_mut().find(|s| s.name == "Holder read").unwrap();
    assert_eq!(shown(&holder.art), [("S read".to_owned(), Some("S".to_owned()))]);
    Arc::make_mut(&mut holder.art).children_mut().unwrap().remove(0);

    let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
    assert_eq!(left_out, HashSet::from(["S read".to_owned()]));
    let holder = apart.symbols.iter().find(|s| s.name == "Holder read").unwrap();
    assert_eq!(shown(&holder.art), [("S".to_owned(), None)]);
}

/// The source of a repeat loses the name it got with a copy when baking has put the art of its symbol on a
/// layer, where the objects keep their ids. A source on the layer with the same id and a name of its own
/// makes no difference.
#[test]
fn a_source_that_baking_moves_out_of_its_symbol_loses_the_name_the_copy_gave_it() {
    let mut doc = with_symbol();
    let mut art = repeat_of(&mut doc, "S");
    art.appearance.effects = vec![transform()];
    let mut placing = art.clone();
    placing.id = doc.alloc_id();
    placing.appearance = Default::default();
    Arc::make_mut(&mut placing.children_mut().unwrap()[0]).name = Some("Tile".into());
    put(&mut doc, placing);
    doc.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(art) });

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    let moved = apart.symbols[1].art.clone();
    assert_eq!(shown(&moved), [("S read".to_owned(), Some("S".to_owned()))]);
    Arc::make_mut(&mut apart.layers[0]).children_mut().unwrap().push(moved);

    join(&mut apart, &doc, &copies, std::iter::empty());
    let on_layer = apart.layers[0].children().unwrap().last().unwrap();
    assert_eq!(shown(on_layer), [("S".to_owned(), None)]);
}

/// The objects kept from the art of a copy hold on to another copy only while the first one stays. The
/// layers show no instance of the other copy here.
#[test]
fn a_copy_that_only_the_kept_objects_of_another_copy_show_goes_with_it() {
    for stays in [true, false] {
        let mut doc = with_symbol();
        let mut other = doc.symbols[0].clone();
        other.name = "Other".into();
        doc.symbols.push(other);
        for symbol in ["S", "Other"] {
            let placing = repeat_of(&mut doc, symbol);
            put(&mut doc, placing);
            let reading = read_instance(&mut doc, symbol);
            put(&mut doc, reading);
        }

        let (mut apart, copies) = doc.read_symbols_apart().unwrap();
        for s in &mut apart.symbols {
            if s.name == "S read" || (stays && s.name == "Other read") {
                Arc::make_mut(&mut s.art).children_mut().unwrap().remove(0);
            }
        }
        let on_layer = Arc::make_mut(&mut apart.layers[0]).children_mut().unwrap();
        on_layer.retain(|n| shown(n).iter().all(|(symbol, _)| symbol != "S read"));
        let mut kept = Arc::new(instance(&mut apart, "S read", Affine::IDENTITY));

        let left_out = join(&mut apart, &doc, &copies, std::iter::once((Tree::Symbol("Other read"), &mut kept)));
        let both = HashSet::from(["S read".to_owned(), "Other read".to_owned()]);
        assert_eq!(left_out, if stays { HashSet::new() } else { both }, "the first copy stays: {stays}");
    }
}

/// Baking gives the objects of a symbol and of its copy other ids, and the objects that name others by
/// their ids follow them. The copy goes when they name the same objects of the art and stays when they
/// name others.
#[test]
fn a_copy_whose_objects_have_other_ids_goes() {
    for same in [true, false] {
        let mut doc = with_symbol();
        let mut squares = |n: usize| -> Vec<Arc<Node>> {
            (0..n).map(|i| Arc::new(square(&mut doc, Rect::new(0.0, 0.0, 10.0 + i as f64, 10.0), Color::BLACK))).collect()
        };
        let (clipped, keys) = (squares(3), squares(2));
        let pair = BlendPairMatches { keys: [keys[0].id, keys[1].id], layout: vec![], members: vec![], contours: vec![] };
        let bounds = ClipPaintBounds { clip: clipped[0].id, paint: vec![clipped[1].id] };
        let spec = BlendSpec { matches: vec![pair], ..Default::default() };
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let mut holder = Node::group(doc.alloc_id(), clipped);
        holder.extras_mut().clip_paint_bounds = Some(Box::new(bounds));
        // A connector attached to one of the squares, and its label, which names the connector.
        let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M 10 5 L 60 5").unwrap());
        let mut wire = Node::path(doc.alloc_id(), line, Default::default());
        let start =
            Some(vectorcraft_doc::connector::Binding { object: holder.children().unwrap()[0].id, port: vectorcraft_doc::connector::Port::Right });
        let route = vectorcraft_doc::connector::Route::Straight;
        wire.extras_mut().connector = Some(vectorcraft_doc::connector::Connector { route, start, end: None, keep_copied_route: false, radius: None });
        let mut label = square(&mut doc, Rect::new(30.0, 0.0, 40.0, 10.0), Color::BLACK);
        let placed = craft_geom::Point::new(35.0, 5.0);
        label.extras_mut().connector_label =
            Some(vectorcraft_doc::connector::Label { connector: wire.id, at: 0.5, offset: craft_geom::Vec2::ZERO, placed });
        doc.connectors = true;
        Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap().extend([Arc::new(holder), Arc::new(blend), Arc::new(wire), Arc::new(label)]);
        let placing = repeat_of(&mut doc, "S");
        put(&mut doc, placing);
        let reading = read_instance(&mut doc, "S");
        put(&mut doc, reading);

        let (mut apart, copies) = doc.read_symbols_apart().unwrap();
        let mut art = Node::clone(&apart.symbols[1].art);
        let mut seen = HashSet::new();
        walk_with_masks(&doc.symbols[0].art, &mut |n| {
            seen.insert(n.id);
        });
        vectorcraft_effects::fresh_ids(&mut apart, &mut art, &mut seen);
        let holder = Arc::make_mut(&mut art.children_mut().unwrap()[2]);
        let third = holder.children().unwrap()[2].id;
        let mut extras = holder.extras_mut();
        let bounds = extras.clip_paint_bounds.as_mut().unwrap();
        assert_ne!(Some(&**bounds), doc.symbols[0].art.children().unwrap()[2].extras().clip_paint_bounds.as_deref(), "new ids");
        if !same {
            bounds.paint = vec![third];
        }
        drop(extras);
        let link = |art: &Node| art.children().unwrap().iter().find_map(|n| n.extras().connector_label).map(|label| label.connector);
        assert_ne!(link(&art), link(&doc.symbols[0].art), "the label of the copy names the copy of the connector");
        apart.symbols[1].art = Arc::new(art);

        let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
        assert_eq!(left_out.len(), usize::from(same), "the same objects {same}");
    }
}

/// A copy whose baked art is not that of its symbol stays for the instances that show it, and so does a
/// copy that shows it. The copy of another symbol goes.
#[test]
fn a_copy_that_draws_otherwise_than_its_symbol_stays() {
    let mut doc = with_symbol();
    let mut other = doc.symbols[0].clone();
    other.name = "Other".into();
    let nested = instance(&mut doc, "S", Affine::IDENTITY);
    let holder = Node::group(doc.alloc_id(), vec![Arc::new(nested)]);
    doc.symbols.extend([other, Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(holder) }]);
    for symbol in ["Holder", "Other"] {
        let placing = repeat_of(&mut doc, symbol);
        put(&mut doc, placing);
        let reading = read_instance(&mut doc, symbol);
        put(&mut doc, reading);
    }

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    assert_eq!(symbol_names(&apart), ["S", "Other", "Holder", "S read", "Other read", "Holder read"]);
    let copy = apart.symbols.iter_mut().find(|s| s.name == "S read").unwrap();
    Arc::make_mut(&mut copy.art).children_mut().unwrap().remove(0);

    let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
    assert_eq!(left_out, HashSet::from(["Other read".to_owned()]));
    assert_eq!(symbol_names(&apart), ["S", "Other", "Holder", "S read", "Holder read"]);
    let holder = apart.symbols.iter().find(|s| s.name == "Holder read").unwrap();
    assert_eq!(shown(&holder.art), [("S read".to_owned(), None)]);
    let mut names: Vec<String> = shown(&apart.layers[0]).into_iter().map(|(symbol, _)| symbol).collect();
    names.sort();
    assert_eq!(names, ["Holder", "Holder read", "Other", "Other"]);
}

/// A copy that shows a copy that stays goes when its symbol shows that one in the same places: in an
/// opacity mask and as the source of a repeat that an effect reads. The symbol still shows it.
#[test]
fn a_copy_that_shows_the_same_copy_as_its_symbol_goes() {
    let mut doc = with_symbol();
    let masking = read_instance(&mut doc, "S");
    let mut masked = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(masking, true)));
    let mut repeat = repeat_of(&mut doc, "S");
    repeat.appearance.effects = vec![transform()];
    let holder = Node::group(doc.alloc_id(), vec![Arc::new(masked), Arc::new(repeat)]);
    doc.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(holder) });
    for symbol in ["S", "Holder"] {
        let placing = repeat_of(&mut doc, symbol);
        put(&mut doc, placing);
    }
    let reading = read_instance(&mut doc, "Holder");
    put(&mut doc, reading);

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    let nested = [("S read".to_owned(), None), ("S read".to_owned(), Some("S".to_owned()))];
    assert_eq!(symbol_names(&apart), ["S", "Holder", "S read", "Holder read"]);
    assert_eq!(shown(&apart.symbols[1].art), nested, "the symbol");
    assert_eq!(shown(&apart.symbols[3].art), nested, "its copy");
    Arc::make_mut(&mut apart.symbols[2].art).children_mut().unwrap().remove(0);

    let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
    assert_eq!(left_out, HashSet::from(["Holder read".to_owned()]));
    assert_eq!(symbol_names(&apart), ["S", "Holder", "S read"]);
    assert_eq!(shown(&apart.symbols[1].art), nested);
    assert_eq!(shown(&apart.layers[0]), shown(&doc.layers[0]));
}

/// A copy stays when its symbol, and not the copy, shows another copy that stays.
#[test]
fn a_copy_whose_symbol_shows_a_copy_that_stays_in_its_place_stays() {
    let mut doc = with_symbol();
    let nested = instance(&mut doc, "S", Affine::IDENTITY);
    let holder = Node::group(doc.alloc_id(), vec![Arc::new(nested)]);
    doc.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(holder) });
    let placing = repeat_of(&mut doc, "Holder");
    put(&mut doc, placing);
    let reading = read_instance(&mut doc, "Holder");
    put(&mut doc, reading);

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    assert_eq!(symbol_names(&apart), ["S", "Holder", "S read", "Holder read"]);
    let (own, copy) = (apart.symbols[1].art.clone(), apart.symbols[3].art.clone());
    (apart.symbols[1].art, apart.symbols[3].art) = (copy, own);
    assert_eq!(shown(&apart.symbols[1].art), [("S read".to_owned(), None)]);
    Arc::make_mut(&mut apart.symbols[2].art).children_mut().unwrap().remove(0);

    let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
    assert_eq!(left_out, HashSet::new());
    assert_eq!(shown(&apart.symbols[1].art), [("S read".to_owned(), None)]);
    assert_eq!(shown(&apart.symbols[3].art), [("S".to_owned(), None)]);
}

/// A copy that draws otherwise than its symbol goes when only art that the editing data does not hold
/// shows it: a graph design, a pattern being edited as it was, and mounted art. That art shows the symbol
/// again. The copy stays for the tile of a pattern.
#[test]
fn a_copy_that_only_art_left_out_of_the_file_shows_goes() {
    for (holder, stays) in [("design", false), ("edited pattern", false), ("mounted art", false), ("pattern", true)] {
        let mut doc = with_symbol();
        let placing = repeat_of(&mut doc, "S");
        put(&mut doc, placing);
        let art = Arc::new(read_instance(&mut doc, "S"));
        match holder {
            "design" => doc.graph_designs.push(GraphDesign { name: "Bars".into(), art }),
            "edited pattern" => {
                let original = Some(PatternDef::new("Tile", vec![art]));
                doc.pattern_edit = Some(PatternEdit { pattern: "Tile".into(), layer: doc.layers[0].id, original });
            }
            "mounted art" => doc.mounted_art.push((art, serde_json::Value::Null)),
            _ => doc.patterns.push(PatternDef::new("Tile", vec![art])),
        }

        let (mut apart, copies) = doc.read_symbols_apart().unwrap();
        assert_eq!(shown(apart.art_roots().last().unwrap()), [("S read".to_owned(), None)], "{holder}");
        Arc::make_mut(&mut apart.symbols[1].art).children_mut().unwrap().remove(0);

        let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
        let (names, shows): (&[&str], _) = if stays { (&["S", "S read"], "S read") } else { (&["S"], "S") };
        assert_eq!(left_out.is_empty(), stays, "{holder}");
        assert_eq!(symbol_names(&apart), names, "{holder}");
        assert_eq!(shown(apart.art_roots().last().unwrap()), [(shows.to_owned(), None)], "{holder}");
    }
}
