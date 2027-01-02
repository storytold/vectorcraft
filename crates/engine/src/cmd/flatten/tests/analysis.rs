use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use vectorcraft_color::Color;
use vectorcraft_doc::{Document, Effect, Knockout, Node, NodeId, NodeKind};
use vectorcraft_flatten::shows_faces;
use vectorcraft_flatten::testing::{
    OBJECT_LIMIT, OutlineOutput, Scratch, TOO_MANY_MASK_OBJECTS, TOO_MANY_SYMBOL_OBJECTS, draws_image, graphics_left, layers_show_transparency,
    live_clip_work, painted,
};
use vectorcraft_flatten::{FlattenOptions, LiveClipWork, outline_text_in_place, outlined_text};
use vectorcraft_render::effects;

fn instance(d: &mut Document, name: &str) -> Node {
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Default::default() })
}

fn holds_instance(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) || n.children().into_iter().flatten().any(|c| holds_instance(c))
}

fn add_brushed_stroke(tile: &mut Node) {
    use vectorcraft_doc::{AppearanceItem, StrokeLayer};

    let paint = tile.appearance.stroke().unwrap().paint.clone();
    let brushed = StrokeLayer { brush: Some("3 pt. Round".into()), ..StrokeLayer::new(paint, 1.0) };
    tile.appearance.items.push(AppearanceItem::Stroke(brushed));
}

#[test]
fn preparing_local_patterns_does_not_set_outline_error() {
    use vectorcraft_doc::PatternDef;

    let (s, id) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let mut tile = d.remove(id).unwrap();
    add_brushed_stroke(Arc::make_mut(&mut tile));
    d.patterns.push(PatternDef::new("Tile", vec![tile.clone()]));
    let mut sc = Scratch::new(d, Default::default());

    sc.prepared_art(&tile, false);
    assert!(sc.outline_error.take().is_some(), "preparing the tile directly records the stroke error");
    sc.prepare_patterns();

    assert!(sc.outline_error.is_none());
}

#[test]
fn flatten_placed_patterns_are_prepared_once_in_a_shared_scratch() {
    use crate::tests_links::{Folder, session, write};
    use serde_json::json;
    use vectorcraft_color::{Paint, Swatch};
    use vectorcraft_doc::{Appearance, PatternDef};

    let dir = Folder::new("flatten-shared-scratch");
    let path = dir.file("tile.vectorcraft");
    let mut source = Document::new(10.0, 10.0);
    source.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
    let tile = Node::path(
        source.alloc_id(),
        craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::Solid { color: Color::BLACK, swatch: Some("Ink".into()), tint: 1.0 }, Paint::None, 0.0),
    );
    source.symbols.push(vectorcraft_doc::Symbol { name: "Tile art".into(), art: Arc::new(tile), dynamic: false });
    let tile = instance(&mut source, "Tile art");
    source.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
    let (complex, id) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
    let mut unused = source.reid(complex.doc().unwrap().doc.node(id).unwrap());
    add_brushed_stroke(&mut unused);
    source.patterns.push(PatternDef::new("Unused", vec![Arc::new(unused)]));
    let shape = Node::path(
        source.alloc_id(),
        craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0),
    );
    source.insert(Some(source.layers[0].id), 0, shape).unwrap();
    write(&path, &vectorcraft_format::save_file(&source));
    let mut s = session();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(Swatch {
        name: "Ink".into(),
        paint: Paint::solid(Color::rgb8(255, 0, 0)),
        global: true,
        spot: true,
    });
    let placed = s.execute("file.place", &json!({"path": path, "at": [5, 5]})).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let d = s.doc().unwrap().doc.with_placed_art().into_owned();
    let n = d.node(id).unwrap().clone();
    // A placement in a clipping path gives its frame and prepares no tiles, and one outside the
    // clipping path then prepares them.
    let mut sc = Scratch::new(d.clone(), Default::default());
    let mounted = serde_json::to_value(&sc.doc.patterns).unwrap();
    sc.clipping = true;
    assert_eq!(sc.plain(&n), n.placed_frame().unwrap());
    assert_eq!(serde_json::to_value(&sc.doc.patterns).unwrap(), mounted, "a frame needs no tiles");
    assert!(sc.clipping);
    sc.clipping = false;
    sc.plain(&n);
    let tile = sc.doc.patterns.iter().find(|p| p.name.ends_with("/Tile")).unwrap();
    assert!(!tile.art.is_empty() && !tile.art.iter().any(|n| holds_instance(n)), "the tile holds the art of its symbol");
    let mut sc = Scratch::new(d, Default::default());
    let first = sc.plain(&n);
    assert!(sc.outline_error.is_none(), "an unused tile's stroke error does not belong to the placement");
    let prepared = sc.doc.patterns.clone();
    assert!(!prepared.is_empty(), "the placed file supplies prepared pattern tiles");
    let patterns = serde_json::to_value(&sc.doc.patterns).unwrap();
    let swatches = serde_json::to_value(&sc.doc.swatches).unwrap();
    let remaining = sc.symbol_nodes_left;
    let second = sc.plain(&n);
    assert_eq!(serde_json::to_value(first).unwrap(), serde_json::to_value(second).unwrap());
    assert_eq!(serde_json::to_value(&sc.doc.patterns).unwrap(), patterns, "tiles are not prepared or prefixed again");
    assert_eq!(serde_json::to_value(&sc.doc.swatches).unwrap(), swatches, "swatch names and links stay stable");
    assert_eq!(sc.symbol_nodes_left, remaining, "preparing the same file again does not expand tile symbols");
    for (before, after) in prepared.iter().zip(&sc.doc.patterns) {
        for (before, after) in before.art.iter().zip(&after.art) {
            assert!(Arc::ptr_eq(before, after), "repeated placements reuse prepared tile artwork");
        }
    }
    assert_eq!(sc.prepared_placements.len(), 1);
}

/// The type in a pattern tile of a placed document becomes the same outlines whether the placement that
/// prepares the tile is in a group with a stroke of its own, which takes the paths of its members, or not.
#[test]
fn the_type_of_a_placed_pattern_tile_does_not_follow_the_groups_around_the_placement() {
    use crate::tests_links::{Folder, session, write};
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, CharStyle, PatternDef};

    let dir = Folder::new("flatten-tile-type");
    let path = dir.file("type tile.vectorcraft");
    let mut source = Document::new(100.0, 100.0);
    let style = CharStyle {
        size: 100.0,
        fill: Paint::solid(Color::BLACK),
        stroke: Paint::solid(Color::rgb(1.0, 0.0, 0.0)),
        stroke_width: 4.0,
        ..CharStyle::default()
    };
    // The two letters run opposite ways and overlap, so a fill of its own keeps all four contours.
    let text = vectorcraft_text::test_fonts::crossed_type(craft_geom::Point::new(0.0, 90.0), false, style).unwrap();
    let tile = Node::new(source.alloc_id(), NodeKind::Text(Box::new(text)));
    source.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
    let shape = Node::path(
        source.alloc_id(),
        craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0),
    );
    source.insert(Some(source.layers[0].id), 0, shape).unwrap();
    write(&path, &vectorcraft_format::save_file(&source));
    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": path, "at": [50, 50]})).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let mut d = s.doc().unwrap().doc.with_placed_art().into_owned();
    let alone = d.node(id).unwrap().clone();
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(alone.clone())]);
    *group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);

    // The contours and the paints of each path of the tile, from the bottom up.
    let tile_after = |first: &Node| {
        let mut sc = Scratch::new(d.clone(), Default::default());
        sc.plain(first);
        let tile = sc.doc.patterns.iter().find(|p| p.name.ends_with("/Tile")).unwrap();
        let mut paths = vec![];
        for art in &tile.art {
            art.walk(&mut |n| {
                if let Some(path) = n.path_data() {
                    paths.push((path.subpaths.len(), n.appearance.items.iter().map(|item| item.paint().clone()).collect::<Vec<_>>()));
                }
            });
        }
        paths
    };
    let plain = tile_after(&alone);
    assert_eq!(plain.first(), Some(&(4, vec![Paint::solid(Color::BLACK)])), "the fill is a path of its own");
    assert_eq!(tile_after(&group), plain);
}

/// The even-odd rule leaves a hole where the two copies in the tile overlap. An Offset Path on a group around the
/// placement takes the copies of the group's members together, but not those in the tile.
#[test]
fn the_copies_in_a_placed_pattern_tile_do_not_follow_the_groups_around_the_placement() {
    use crate::tests_links::{Folder, session, write};
    use craft_geom::FillRule;
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, PatternDef};

    let dir = Folder::new("flatten-tile-copies");
    let path = dir.file("copies tile.vectorcraft");
    let mut source = Document::new(40.0, 40.0);
    let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut tile = Node::path(source.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 24.0, 40.0)), black);
    if let NodeKind::Path { rule, .. } = &mut tile.kind {
        *rule = FillRule::EvenOdd;
    }
    let copies = effects::new_effect("distort.transform", &json!({"moveH": 12, "copies": 1})).unwrap();
    tile.appearance.items[0].effects_mut().push(copies);
    source.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
    let pattern = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
    let shape = Node::path(source.alloc_id(), square, pattern);
    source.insert(Some(source.layers[0].id), 0, shape).unwrap();
    write(&path, &vectorcraft_format::save_file(&source));
    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": path, "at": [50, 50]})).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());

    // The contours of each path of the tile once the placement is flattened.
    let tile_contours = |s: &crate::Session| {
        let d = s.doc().unwrap().doc.with_placed_art().into_owned();
        let mut sc = Scratch::new(d.clone(), Default::default());
        sc.plain_root(d.node(id).unwrap(), &d, id, None);
        let tile = sc.doc.patterns.iter().find(|p| p.name.ends_with("/Tile")).unwrap();
        let mut contours = vec![];
        for art in &tile.art {
            art.walk(&mut |n| contours.extend(n.path_data().map(|path| path.subpaths.len())));
        }
        contours
    };
    assert_eq!(tile_contours(&s), [2], "the placement alone");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let offset = json!({"ids": [group], "item": null, "effect": "path.offsetPath", "params": {"offset": 4}});
    s.execute("effect.apply", &offset).unwrap();
    assert_eq!(tile_contours(&s), [2], "in a group with an Offset Path effect");
}

/// A pattern fill of a placed document whose tile holds a 3D object in Rendered mode gives its
/// tiles, for the see-through pixels of their images, where the file has no transparency. With
/// shaded faces in the tile, or without that option, the pattern fill stays.
#[test]
fn a_placed_pattern_tile_counts_the_see_through_pixels_of_a_rendered_3d_object() {
    use crate::tests_links::{Folder, place, session, write};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, PatternDef, pattern::pattern_paint};

    fn holds_pattern(n: &Node) -> bool {
        n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Pattern { .. })) || n.children().into_iter().flatten().any(|c| holds_pattern(c))
    }
    let dir = Folder::new("flatten-placed-rendered-tile");
    for (rendered, option, counts) in [(true, true, true), (false, true, false), (true, false, false)] {
        let what = format!("rendered {rendered}, option {option}");
        let mut source = Document::new(100.0, 50.0);
        let tile = group_with_solid(&mut source, Rect::new(0.0, 0.0, 50.0, 50.0), rendered);
        source.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0));
        let shape = Node::path(source.alloc_id(), shape, Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0));
        source.insert(Some(source.layers[0].id), 0, shape).unwrap();
        let path = dir.file(&format!("source-{rendered}-{option}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));
        let mut s = session();
        let id = place(&mut s, &path);
        let d = s.doc().unwrap().doc.with_placed_art().into_owned();
        let n = d.node(id).unwrap().clone();
        let mut sc = Scratch::new(d, FlattenOptions { no_transparency: option.then(BTreeSet::new), ..Default::default() });

        let plain = sc.plain(&n);

        assert_eq!(holds_pattern(&plain), !counts, "{what}");
        let keys = sc.o.no_transparency.unwrap_or_default();
        assert_eq!(draws_image(&plain, &keys), counts, "{what}");
    }
}

/// The opacity mask on a placed document keeps its links to the swatches of the document that
/// holds it, while the placed file's art and its masks follow the file's definitions.
#[test]
fn a_placed_documents_own_opacity_mask_keeps_its_swatch_links() {
    use crate::tests_links::{Folder, place, session, write};
    use vectorcraft_color::{Paint, Swatch};
    use vectorcraft_doc::{Appearance, OpacityMask, swatches::walk_with_masks};

    fn links(n: &Node) -> Vec<Option<String>> {
        let mut out = vec![];
        walk_with_masks(n, &mut |n| {
            out.extend(n.appearance.items.iter().filter_map(|i| match i.paint() {
                Paint::Solid { swatch, .. } => Some(swatch.clone()),
                _ => None,
            }));
        });
        out
    }
    let red = Color::rgb8(255, 0, 0);
    let spot = |name: &str, color| Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true };
    let filled = |d: &mut Document, name: &str| {
        Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)),
            Appearance::basic(Paint::Solid { color: Color::BLACK, swatch: Some(name.into()), tint: 1.0 }, Paint::None, 0.0),
        )
    };
    let dir = Folder::new("flatten-placement-mask-swatches");
    let path = dir.file("source.vectorcraft");
    let mut source = Document::new(100.0, 50.0);
    source.swatches.extend([spot("Shared", red), spot("File only", red)]);
    let mut art = filled(&mut source, "Shared");
    let mask = filled(&mut source, "Shared");
    art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    source.insert(Some(source.layers[0].id), 0, art).unwrap();
    write(&path, &vectorcraft_format::save_file(&source));

    let mut s = session();
    let id = place(&mut s, &path);
    let mut host = s.doc().unwrap().doc.as_ref().clone();
    host.swatches.extend([spot("Shared", Color::BLACK), spot("Host only", Color::BLACK)]);
    // No swatch of the document is named "File only": the mask's link to it stays unresolved.
    let names = ["Shared", "Host only", "File only"];
    let members: Vec<_> = names.iter().map(|name| Arc::new(filled(&mut host, name))).collect();
    let mask = Node::group(host.alloc_id(), members);
    host.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    let mut d = host.with_placed_art().into_owned();
    d.swatches = host.swatches.clone();
    let n = d.node(id).unwrap().clone();
    for alias in [false, true] {
        let mut sc = Scratch::new(d.clone(), Default::default());
        sc.alias_swatches = alias;
        let plain = sc.plain(&n);
        assert!(plain.is_container(), "the placed document gives its art");
        let mask = &plain.extras().mask.as_ref().unwrap().art;
        assert_eq!(links(mask), names.map(|name| Some(name.to_string())), "alias {alias}");
        let art: Vec<_> = plain.children().into_iter().flatten().flat_map(|c| links(c)).collect();
        assert_eq!(art, [None, None], "alias {alias}: the file's fill and its mask's fill are unlinked");
    }
}

/// A symbol instance in a scaled placed document gives the art that the same object outside a
/// symbol gives: its stroke, its blur, its pattern tiles and its unlinked opacity mask are
/// placed once.
#[test]
fn symbol_art_in_a_placed_document_takes_the_placement() {
    use crate::tests_links::{Folder, place, session, write};
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, PatternDef, pattern::pattern_paint};

    fn masked(n: &Node) -> Option<&Node> {
        if n.extras().mask.is_some() { Some(n) } else { n.children()?.iter().find_map(|c| masked(c)) }
    }
    let near = |a: [f64; 6], b: [f64; 6]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
    let dir = Folder::new("flatten-placed-symbol-art");
    for symbol in [false, true] {
        let mut source = Document::new(100.0, 50.0);
        let tile = Node::path(
            source.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 20.0)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
        );
        source.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let mut art = Node::path(
            source.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)),
            Appearance::basic(pattern_paint("Tile"), Paint::solid(Color::BLACK), 10.0),
        );
        let mask = Node::path(
            source.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)),
            Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0),
        );
        let mut mask = vectorcraft_doc::OpacityMask::new(mask, true);
        mask.linked = false;
        art.extras_mut().mask = Some(Box::new(mask));
        art.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        if symbol {
            source.symbols.push(vectorcraft_doc::Symbol { name: "Masked".into(), art: Arc::new(art), dynamic: false });
            art = instance(&mut source, "Masked");
        }
        source.insert(Some(source.layers[0].id), 0, art).unwrap();
        let path = dir.file(&format!("source-{symbol}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": 160})).unwrap();
        let d = s.doc().unwrap().doc.with_placed_art().into_owned();
        let n = d.node(id).unwrap().clone();
        let plain = Scratch::new(d, Default::default()).prepared_art(&n, true);
        assert!(!holds_instance(&plain));
        let shown = masked(&plain).unwrap();
        // The 100 by 50 page is centered on (200, 150) at 160%.
        let placement = [1.6, 0.0, 0.0, 1.6, 120.0, 110.0];
        let mask = &shown.extras().mask.as_ref().unwrap().art;
        for (n, bounds) in [(shown, Rect::new(136.0, 126.0, 264.0, 174.0)), (&**mask, Rect::new(120.0, 110.0, 200.0, 190.0))] {
            let got = n.geometric_bounds().unwrap();
            let corners = |r: Rect| [r.x0, r.y0, r.x1, r.y1, 0.0, 0.0];
            assert!(near(corners(got), corners(bounds)), "symbol {symbol}: {got:?}, expected {bounds:?}");
            let tiles = n.appearance.items.iter().find_map(|i| match i.paint() {
                Paint::Pattern { xf, .. } => Some(xf.as_coeffs()),
                _ => None,
            });
            assert!(near(tiles.unwrap(), placement), "symbol {symbol}: tiles at {tiles:?}");
        }
        let width = shown.appearance.stroke().unwrap().width;
        assert!((width - 16.0).abs() < 1e-6, "symbol {symbol}: stroke {width}");
        let radius = shown.appearance.effects[0].params["radius"].as_f64().unwrap();
        assert!((radius - 3.2).abs() < 1e-6, "symbol {symbol}: blur {radius}");
    }
}

#[test]
fn envelope_over_a_symbol_in_a_placed_document_takes_the_placement() {
    use crate::tests_links::{Folder, place, session, write};
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, live::EnvelopeOptions};

    fn clip_group(n: &Node) -> Option<&Node> {
        if n.clips() { Some(n) } else { n.children()?.iter().find_map(|c| clip_group(c)) }
    }
    let dir = Folder::new("flatten-placed-envelope");
    let [(direct, direct_widths), (symbol, symbol_widths)] = [false, true].map(|symbol| {
        let mut source = Document::new(100.0, 50.0);
        let mut art = black_square(&mut source, Rect::new(5.0, 5.0, 10.0, 10.0));
        art.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
        if symbol {
            source.symbols.push(vectorcraft_doc::Symbol { name: "Box".into(), art: Arc::new(art), dynamic: false });
            art = instance(&mut source, "Box");
        }
        let envelope = arched(&mut source, vec![art], EnvelopeOptions { distort_appearance: false, ..Default::default() });
        source.insert(Some(source.layers[0].id), 0, envelope).unwrap();
        let path = dir.file(&format!("source-{symbol}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": 160})).unwrap();
        let d = s.doc().unwrap().doc.with_placed_art().into_owned();
        let n = d.node(id).unwrap().clone();
        let mut sc = Scratch::new(d, Default::default());
        sc.preserve_strokes = true;
        let plain = sc.plain(&n);
        assert!(sc.outline_error.is_none());
        assert!(!holds_instance(&plain));
        let mut widths = vec![];
        plain.walk(&mut |c| {
            if let Some(stroke) = c.appearance.stroke().filter(|s| !s.paint.is_none()) {
                widths.push(stroke.width);
            }
        });
        // The 100 by 50 page is centered on (200, 150) at 160%. Its rectangle clips the file's art
        // and paints nothing.
        let page = clip_group(&plain).unwrap();
        let (clip, shown) = page.children().and_then(|c| c.split_first()).unwrap();
        assert!(clip.is_clipping_path() && clip.appearance.items.iter().all(|i| i.paint().is_none()));
        let r = clip.geometric_bounds().unwrap();
        assert!([r.x0, r.y0, r.x1, r.y1].iter().zip([120.0, 110.0, 280.0, 190.0]).all(|(a, b)| (a - b).abs() < 1e-6), "{r:?}");
        let art: Vec<_> = shown.iter().flat_map(|c| drawn_paths(c)).collect();
        assert_eq!(drawn_paths(&plain).len(), 1 + art.len(), "only the page's clipping path is outside the envelope's art");
        (art, widths)
    });
    // The two squares in the envelope.
    assert_eq!(direct.len(), 2);
    assert_eq!(symbol.len(), direct.len());
    for (a, b) in direct.iter().zip(&symbol) {
        assert_eq!(a.subpaths.len(), b.subpaths.len());
        for (a, b) in a.subpaths.iter().zip(&b.subpaths) {
            assert_eq!((a.closed, a.anchors.len()), (b.closed, b.anchors.len()));
            for (a, b) in a.anchors.iter().zip(&b.anchors) {
                assert!(a.p.distance(b.p) < 1e-6 && a.h_in.distance(b.h_in) < 1e-6 && a.h_out.distance(b.h_out) < 1e-6);
            }
        }
    }
    assert_eq!(direct_widths.len(), 1);
    assert_eq!(symbol_widths.len(), 1);
    assert!((direct_widths[0] - 6.4).abs() < 1e-6 && (direct_widths[0] - symbol_widths[0]).abs() < 1e-6);
}

/// A symbol instance in an unlinked opacity mask takes the scale of the placed document, stroke
/// included, on an object in an envelope and in the art of a symbol in one. The mask draws a hidden
/// instance too.
#[test]
fn masks_under_an_envelope_in_a_placed_document_take_the_placement() {
    use crate::tests_links::{Folder, place, session, write};
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, live::EnvelopeOptions};

    fn mask_in(n: &Node) -> Option<&Node> {
        n.extras().mask.as_ref().map(|m| &*m.art).or_else(|| n.children()?.iter().find_map(|c| mask_in(c)))
    }

    let dir = Folder::new("flatten-placed-envelope-masks");
    for (symbol, visible) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut source = Document::new(100.0, 50.0);
        let mut frame = black_square(&mut source, Rect::new(5.0, 5.0, 15.0, 15.0));
        frame.appearance = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 10.0).into();
        source.symbols.push(vectorcraft_doc::Symbol { name: "Frame".into(), art: Arc::new(frame), dynamic: false });
        let mut mask = vectorcraft_doc::OpacityMask::new(Node { visible, ..instance(&mut source, "Frame") }, true);
        mask.linked = false;
        let mut art = black_square(&mut source, Rect::new(5.0, 5.0, 10.0, 10.0));
        art.extras_mut().mask = Some(Box::new(mask));
        if symbol {
            source.symbols.push(vectorcraft_doc::Symbol { name: "Masked".into(), art: Arc::new(art), dynamic: false });
            art = instance(&mut source, "Masked");
        }
        let envelope = arched(&mut source, vec![art], EnvelopeOptions::default());
        source.insert(Some(source.layers[0].id), 0, envelope).unwrap();
        let path = dir.file(&format!("source-{symbol}-{visible}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": 160})).unwrap();
        let d = s.doc().unwrap().doc.with_placed_art().into_owned();
        let n = d.node(id).unwrap().clone();
        let plain = Scratch::new(d, Default::default()).plain(&n);
        let mask = mask_in(&plain).expect("the masked art keeps its mask");
        assert!(!holds_instance(mask), "symbol {symbol}, visible {visible}");
        assert_eq!(mask.visible, visible, "symbol {symbol}");
        let mut strokes = vec![];
        mask.walk(&mut |c| {
            if let Some(stroke) = c.appearance.stroke().filter(|s| !s.paint.is_none()) {
                strokes.push((stroke.width, c.geometric_bounds().unwrap()));
            }
        });
        let [(width, got)] = strokes[..] else { panic!("symbol {symbol}: {strokes:?}") };
        assert!((width - 16.0).abs() < 1e-6, "symbol {symbol}: stroke {width}");
        // The mask does not bend. The 100 by 50 page is centered on (200, 150) at 160%.
        let want = Rect::new(128.0, 118.0, 144.0, 134.0);
        let gaps = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(gaps.iter().all(|g| g.abs() < 1e-6), "symbol {symbol}: {got:?}, expected {want:?}");
    }
}

/// Axis-aligned uneven placements scale blur by the larger axis scale and strokes by the geometric mean.
#[test]
fn uneven_placement_scales_blur_and_strokes() {
    use crate::tests_links::{Folder, place, session, write};
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::Appearance;

    fn blurred(n: &Node) -> Option<&Node> {
        if matches!(n.kind, NodeKind::Path { .. }) && n.appearance.effects.iter().any(|e| e.id == "blur.gaussian") {
            Some(n)
        } else {
            n.children()?.iter().find_map(|c| blurred(c))
        }
    }

    let dir = Folder::new("flatten-uneven-placement");
    for symbol in [false, true] {
        let mut source = Document::new(100.0, 50.0);
        let mut art = Node::path(
            source.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 10.0),
        );
        art.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        if symbol {
            source.symbols.push(vectorcraft_doc::Symbol { name: "Blurred".into(), art: Arc::new(art), dynamic: false });
            art = instance(&mut source, "Blurred");
        }
        source.insert(Some(source.layers[0].id), 0, art).unwrap();
        let path = dir.file(&format!("source-{symbol}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": 200, "sy": 10})).unwrap();
        let d = s.doc().unwrap().doc.with_placed_art().into_owned();
        let n = d.node(id).unwrap().clone();
        let plain = Scratch::new(d, Default::default()).prepared_art(&n, true);
        assert!(!holds_instance(&plain));
        let shown = blurred(&plain).unwrap();
        let radius = shown.appearance.effects[0].params["radius"].as_f64().unwrap();
        assert!((radius - 4.0).abs() < 1e-6, "symbol {symbol}: blur {radius}");
        let width = shown.appearance.stroke().unwrap().width;
        assert!((width - 10.0 * 0.2_f64.sqrt()).abs() < 1e-6, "symbol {symbol}: stroke {width}");
        let got = shown.geometric_bounds().unwrap();
        let bounds = Rect::new(120.0, 148.5, 280.0, 151.5);
        for (actual, expected) in [got.x0, got.y0, got.x1, got.y1].into_iter().zip([bounds.x0, bounds.y0, bounds.x1, bounds.y1]) {
            assert!((actual - expected).abs() < 1e-6, "symbol {symbol}: {got:?}, expected {bounds:?}");
        }
    }
}

/// A rotated placement reserves enough reach along both axes for directional effects.
#[test]
fn rotated_placement_covers_drop_shadow() {
    use crate::tests_links::{Folder, place, session, write};
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::Appearance;

    let dir = Folder::new("flatten-rotated-shadow");
    let mut source = Document::new(200.0, 200.0);
    let rect = Rect::new(10.0, 10.0, 90.0, 40.0);
    let mut art = Node::path(source.alloc_id(), craft_geom::shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 40, "y": 40, "blur": 0}), visible: true });
    source.insert(Some(source.layers[0].id), 0, art).unwrap();
    let path = dir.file("shadow.vectorcraft");
    write(&path, &vectorcraft_format::save_file(&source));

    let mut s = session();
    let id = place(&mut s, &path);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.scale", &json!({"sx": 70, "sy": 70})).unwrap();
    s.execute("object.rotate", &json!({"angle": 45})).unwrap();
    let d = s.doc().unwrap().doc.with_placed_art().into_owned();
    let n = d.node(id).unwrap().clone();
    let NodeKind::PlacedDocument(p) = &n.kind else { panic!("expected placed document") };
    let xf = p.art_xf(Rect::new(0.0, 0.0, 200.0, 200.0)).unwrap();
    let shadow = xf.transform_rect_bbox(rect + craft_geom::Vec2::new(40.0, 40.0));
    let plain = Scratch::new(d, Default::default()).prepared_art(&n, true);
    let got = painted(&plain).unwrap();
    assert!(
        got.x0 <= shadow.x0 + 1e-6 && got.y0 <= shadow.y0 + 1e-6 && got.x1 >= shadow.x1 - 1e-6 && got.y1 >= shadow.y1 - 1e-6,
        "{got:?} must cover {shadow:?}"
    );
}

/// Plain art of type and symbol instances on a perspective plane is the art drawn there.
#[test]
fn plain_art_keeps_type_and_instances_on_their_perspective_plane() {
    use serde_json::json;

    let (mut s, rect) = crate::tests_persp_select::persp_session();
    s.execute("perspective.release", &json!({"ids": [rect.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    // The selection is the instance that replaced the square.
    s.execute("edit.clear", &json!({})).unwrap();
    let mut ids = vec![];
    for (cmd, p) in
        [("symbol.place", json!({"name": "Box", "x": 470, "y": 380})), ("text.create", json!({"x": 430, "y": 400, "text": "HELLO", "size": 48}))]
    {
        let id = s.execute(cmd, &p).unwrap()["id"].as_u64().unwrap();
        s.execute("perspective.attach", &json!({"ids": [id], "plane": "right"})).unwrap();
        ids.push(NodeId(id));
    }
    let doc: Document = (*s.doc().unwrap().doc).clone();
    let baked = effects::bake_document(&doc).unwrap();
    let mut sc = Scratch::new(doc.clone(), Default::default());
    // The square's 1 pt stroke becomes a fill, which reaches past its geometric bounds.
    for (id, tol) in ids.into_iter().zip([3.0, 1e-6]) {
        let n = doc.node(id).unwrap();
        assert!(n.projection().is_some());
        let drawn = baked.node(id).unwrap().geometric_bounds().unwrap();
        let plain = sc.plain(n);
        assert!(!holds_instance(&plain) && !matches!(plain.kind, NodeKind::Text(_)));
        let got = plain.geometric_bounds().unwrap();
        let near =
            (got.x0 - drawn.x0).abs() < tol && (got.y0 - drawn.y0).abs() < tol && (got.x1 - drawn.x1).abs() < tol && (got.y1 - drawn.y1).abs() < tol;
        assert!(near, "{id:?}: {got:?} drawn {drawn:?}");
    }
}

/// An envelope that arches `content` inside a 40 pt square, which is wider than the placeholder
/// box of a symbol instance.
fn arched(d: &mut Document, content: Vec<Node>, options: vectorcraft_doc::live::EnvelopeOptions) -> Node {
    let frame = black_square(d, Rect::new(-20.0, -20.0, 20.0, 20.0));
    let content = std::iter::once(frame).chain(content).map(Arc::new).collect();
    let kind = vectorcraft_doc::live::EnvelopeKind::Warp { style: "arc".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    Node::new(d.alloc_id(), NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 50.0, editing: false, options, frame: Box::default() })
}

fn black_square(d: &mut Document, r: Rect) -> Node {
    use vectorcraft_color::Paint;

    let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), look)
}

fn drawn_paths(n: &Node) -> Vec<craft_geom::PathData> {
    let mut paths = vec![];
    n.walk(&mut |c| {
        if let NodeKind::Path { path, .. } = &c.kind {
            paths.push(path.clone());
        }
    });
    paths
}

/// The art of a symbol in an opacity mask of a placed file, on an object of the file and in the
/// art of a symbol there, is past the object limit while the art around the mask fits. At 0%
/// opacity the object and what its mask shows count only in a knockout group, and the mask of a
/// path counts only when the path paints.
#[test]
fn placed_files_report_opacity_masks_past_the_object_limit() {
    use crate::tests_links::{Folder, place, session, write};
    use serde_json::json;
    use vectorcraft_doc::{OpacityMask, Symbol};

    let dir = Folder::new("flatten-placed-mask-limit");
    // The opacity of the object and of the instance in its mask, the group around the object,
    // whether the object paints and whether it is a clipping path, and whether the mask counts. An
    // object at 0% opacity in a knockout group removes the art below it without its own mask.
    let cases = [
        (1.0, 1.0, Knockout::Off, true, false, true),
        (0.0, 1.0, Knockout::Off, true, false, false),
        (0.0, 1.0, Knockout::On, true, false, false),
        (1.0, 0.0, Knockout::On, true, false, false),
        (1.0, 1.0, Knockout::Off, false, false, false),
        (1.0, 1.0, Knockout::Off, true, true, true),
        (1.0, 1.0, Knockout::Off, false, true, false),
        (1.0, 0.0, Knockout::Off, true, true, false),
        (0.0, 1.0, Knockout::Off, true, true, false),
        (0.0, 1.0, Knockout::On, true, true, false),
        // The same clipping path in a clip group with a Drop Shadow.
        (0.0, 1.0, Knockout::Off, true, true, false),
        // The same object in a group that has its opacity: the group's shape is that of the masked object.
        (0.0, 1.0, Knockout::Off, true, false, false),
        (0.0, 1.0, Knockout::On, true, false, true),
    ];
    const SHADOWED: usize = 10;
    const GROUPED: usize = 11;
    for (case, symbol) in (0..cases.len()).flat_map(|case| [(case, false), (case, true)]) {
        let (opacity, in_mask, knockout, paints, clips, counts) = cases[case];
        let mut source = Document::new(100.0, 50.0);
        let squares = (0..10).map(|i| Arc::new(black_square(&mut source, Rect::new(f64::from(i), 0.0, f64::from(i) + 1.0, 1.0)))).collect();
        let many = Node::group(source.alloc_id(), squares);
        source.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
        let mut art = black_square(&mut source, Rect::new(0.0, 0.0, 12.0, 12.0));
        let mask = Node { opacity: in_mask, ..instance(&mut source, "Many") };
        art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        if !paints {
            art.appearance.items.clear();
        }
        if case >= GROUPED {
            art = Node::group(source.alloc_id(), vec![Arc::new(art)]);
        }
        art.opacity = opacity;
        let beside = black_square(&mut source, Rect::new(0.0, 0.0, 12.0, 12.0));
        art = Node { knockout, ..Node::group(source.alloc_id(), vec![Arc::new(art), Arc::new(beside)]) };
        art.set_clips(clips);
        if case == SHADOWED {
            let params = json!({"x": 2, "y": 2, "blur": 0});
            art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
        }
        if symbol {
            source.symbols.push(Symbol { name: "Masked".into(), art: Arc::new(art), dynamic: false });
            art = instance(&mut source, "Masked");
        }
        source.insert(Some(source.layers[0].id), 0, art).unwrap();
        let path = dir.file(&format!("source-{case}-{symbol}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": 160})).unwrap();
        let scaled = s.doc().unwrap().doc.with_placed_art().into_owned();
        let mut in_place = scaled.clone();
        place_at_file_origin(&mut in_place, id);
        for (d, placement) in [(scaled, "scaled"), (in_place, "at the file's place")] {
            let what = format!("case {case}, in a symbol: {symbol}, {placement}");
            let n = d.node(id).unwrap().clone();
            if counts {
                // Output looks for transparency first, to tell whether there is anything to flatten.
                let mut sc = Scratch::new(d.clone(), Default::default());
                sc.symbol_nodes_left = 6;
                assert!(layers_show_transparency(&mut sc, &d.layers), "{what}");
            }
            let mut sc = Scratch::new(d, Default::default());
            let budget = sc.symbol_nodes_left;

            let plain = sc.plain(&n);

            assert_eq!(instances_with_masks(&plain), usize::from(!counts), "{what}");
            assert!(!sc.live_refused && sc.outline_error.is_none(), "{what}");
            let used = budget - sc.symbol_nodes_left;

            // The mask draws 11 objects. In a symbol it fits by itself where it is one object past the
            // limit with the rest of the art.
            for limit in std::iter::once(6).chain(counts.then(|| used - 1)) {
                sc.symbol_nodes_left = limit;
                sc.plain(&n);
                assert_eq!(std::mem::take(&mut sc.live_refused), counts, "{what}, limit {limit}");
                let error = sc.outline_error.take().map(|e| e.to_string());
                assert_eq!(error.as_deref(), counts.then_some(TOO_MANY_MASK_OBJECTS), "{what}, limit {limit}");
            }
        }
    }
}

/// A symbol instance in a placed file has a see-through square in its art. Output that looks for
/// transparency finds it where the art fits the object limit, and counts art past the limit, which
/// is not looked into, as see-through. Flattening that art reports the limit on the page that shows it.
#[test]
fn symbol_art_past_the_object_limit_counts_as_transparency() {
    use crate::tests_links::{Folder, place, session, write};
    use vectorcraft_doc::Symbol;

    let dir = Folder::new("flatten-placed-symbol-limit");
    for (opacity, limit, want) in [(0.5, None, true), (0.5, Some(3), true), (0.5, Some(0), true), (1.0, None, false)] {
        let what = format!("opacity {opacity}, limit {limit:?}");
        let mut source = Document::new(100.0, 100.0);
        let squares = (0..10).map(|_| Arc::new(Node { opacity, ..black_square(&mut source, Rect::new(0.0, 0.0, 10.0, 10.0)) })).collect();
        let many = Node::group(source.alloc_id(), squares);
        source.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
        let art = instance(&mut source, "Many");
        source.insert(Some(source.layers[0].id), 0, art).unwrap();
        let path = dir.file(&format!("source-{opacity}-{limit:?}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        let d = s.doc().unwrap().doc.with_placed_art().into_owned();
        let limited = || {
            let mut sc = Scratch::new(d.clone(), Default::default());
            sc.symbol_nodes_left = limit.unwrap_or(sc.symbol_nodes_left);
            sc
        };
        let mut sc = limited();
        assert_eq!(layers_show_transparency(&mut sc, &d.layers), want, "{what}");
        assert_eq!(sc.symbols_refused, limit.is_some(), "{what}");
        assert!(!sc.live_refused && sc.outline_error.is_none(), "{what}");

        // The placed page is centered on (200, 150), with the squares at its top left corner.
        let n = d.node(id).unwrap();
        for (page, shows) in [(Rect::new(100.0, 50.0, 200.0, 250.0), true), (Rect::new(200.0, 50.0, 300.0, 250.0), false)] {
            let refused = shows && limit.is_some();
            let mut sc = limited();
            sc.plain_in(n, Some(OutlineOutput::new(std::slice::from_ref(&page), &d, id)));
            assert_eq!(sc.live_refused, refused, "{what}, page {page:?}");
            let error = sc.outline_error.take().map(|e| e.to_string());
            assert_eq!(error.as_deref(), refused.then_some(TOO_MANY_SYMBOL_OBJECTS), "{what}, page {page:?}");
        }
    }
}

/// A half-opaque symbol instance in a clip group draws its art far from its own origin. Past the
/// object limit, Flatten Transparency reports it and leaves the document as it is, with the
/// instance or the group around it selected.
#[test]
fn flattening_a_clipped_symbol_past_the_object_limit_fails_without_changes() {
    use crate::tests_links::session;
    use serde_json::json;
    use vectorcraft_doc::Symbol;

    for whole_group in [false, true] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let squares = (0..10).map(|_| Arc::new(Node { opacity: 0.5, ..black_square(d, Rect::new(300.0, 300.0, 310.0, 310.0)) })).collect();
        let far = Node::group(d.alloc_id(), squares);
        d.symbols.push(Symbol { name: "Far".into(), art: Arc::new(far), dynamic: false });
        let art = instance(d, "Far");
        let clip = black_square(d, Rect::new(290.0, 290.0, 320.0, 320.0));
        let inside = art.id;
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
        group.set_clips(true);
        let ids = json!({"ids": [if whole_group { group.id.0 } else { inside.0 }]});
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let before = s.doc().unwrap().doc.clone();

        OBJECT_LIMIT.set(3);
        let result = s.execute("object.flattenTransparency", &ids);
        OBJECT_LIMIT.set(vectorcraft_doc::MAX_SYMBOL_NODES);

        assert_eq!(result.unwrap_err().to_string(), TOO_MANY_SYMBOL_OBJECTS, "the whole group: {whole_group}");
        assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc), "the whole group: {whole_group}");
    }
}

/// A placed file has a pattern whose tile holds symbol art past the object limit. The file's opaque
/// art counts as see-through, and flattening it reports the limit, only when it paints with the
/// pattern, itself or through the tile of another one, or has an instance past the limit. A hidden
/// object or fill, a disabled opacity mask and art outside its clipping path do not paint, also in
/// the tile of another pattern.
#[test]
fn symbol_art_past_the_object_limit_in_a_pattern_counts_only_where_the_pattern_shows() {
    use crate::tests_links::{Folder, place, session, write};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, AppearanceItem, BlendSpacing, BlendSpec, CharStyle, OpacityMask, PatternDef, Symbol, TextKind, TextObject};

    let dir = Folder::new("flatten-placed-pattern-limit");
    let cases = [
        ("a solid fill", false),
        ("an instance", true),
        ("the pattern", true),
        ("a pattern in a pattern", true),
        ("an opacity mask", true),
        ("a hidden opacity mask", true),
        ("a blend in an opacity mask", true),
        ("a blend with a hidden object in an opacity mask", true),
        ("a type clipping path in an opacity mask", true),
        ("a disabled opacity mask", false),
        ("an object outside its type clipping path", false),
        ("a hidden object", false),
        ("a hidden fill", false),
        ("an object outside its clipping path", false),
        ("a hidden fill in a pattern", false),
        ("an instance outside its clipping path in a pattern", false),
    ];
    for (case, (what, counts)) in cases.into_iter().enumerate() {
        let mut source = Document::new(100.0, 100.0);
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        let squares = (0..10).map(|_| Arc::new(black_square(&mut source, rect))).collect();
        let many = Node::group(source.alloc_id(), squares);
        source.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
        let tile = instance(&mut source, "Many");
        source.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let filled = |source: &mut Document, pattern: &str| {
            let look = Appearance::basic(Paint::Pattern { pattern: pattern.into(), xf: Default::default() }, Paint::None, 0.0);
            Node { appearance: look.into(), ..black_square(source, rect) }
        };
        let tile = filled(&mut source, "Tile");
        source.patterns.push(PatternDef::new("Outer", vec![Arc::new(tile)]));
        // A black square that also has a hidden fill of the pattern.
        let hidden_fill = |source: &mut Document| {
            let mut n = black_square(source, rect);
            let mut row = filled(source, "Tile").appearance.items[0].clone();
            if let AppearanceItem::Fill(fill) = &mut row {
                fill.visible = false;
            }
            n.appearance.items.push(row);
            n
        };
        let clipped_away = |source: &mut Document, art: Node| {
            let region = black_square(source, Rect::new(50.0, 50.0, 60.0, 60.0));
            Node::new(source.alloc_id(), NodeKind::Group { children: vec![Arc::new(region), Arc::new(art)], clip: true })
        };
        let art = match what {
            "an instance" => instance(&mut source, "Many"),
            "the pattern" => filled(&mut source, "Tile"),
            "a pattern in a pattern" => filled(&mut source, "Outer"),
            "an opacity mask"
            | "a hidden opacity mask"
            | "a disabled opacity mask"
            | "a blend in an opacity mask"
            | "a blend with a hidden object in an opacity mask"
            | "a type clipping path in an opacity mask" => {
                let shown = filled(&mut source, "Tile");
                let square = Arc::new(black_square(&mut source, rect));
                let shown = match what {
                    "a hidden opacity mask" => Node { visible: false, ..shown },
                    // The steps nearest the object at 0% opacity, or hidden, take its fill.
                    "a blend in an opacity mask" | "a blend with a hidden object in an opacity mask" => {
                        let key =
                            if what == "a blend in an opacity mask" { Node { opacity: 0.0, ..shown } } else { Node { visible: false, ..shown } };
                        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
                        let children = vec![Arc::new(key), square];
                        Node::new(source.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) })
                    }
                    // The characters have no paint, and the frame around them has the pattern.
                    "a type clipping path in an opacity mask" => {
                        let style = CharStyle { fill: Paint::None, ..Default::default() };
                        let mut text = TextObject::point(craft_geom::Point::ZERO, "A", style);
                        text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(rect) };
                        text.type_path_paint = Some(Box::new((*shown.appearance).clone()));
                        let text = Node::new(source.alloc_id(), NodeKind::Text(Box::new(text)));
                        Node::new(source.alloc_id(), NodeKind::Group { children: vec![Arc::new(text), square], clip: true })
                    }
                    _ => shown,
                };
                let mut n = black_square(&mut source, rect);
                let mask = OpacityMask { disabled: what == "a disabled opacity mask", ..OpacityMask::new(shown, true) };
                n.extras_mut().mask = Some(Box::new(mask));
                n
            }
            // The visible square keeps the placed file from being empty.
            "a hidden object" => {
                let hidden = Node { visible: false, ..filled(&mut source, "Tile") };
                let square = black_square(&mut source, rect);
                Node::group(source.alloc_id(), vec![Arc::new(hidden), Arc::new(square)])
            }
            "a hidden fill" => hidden_fill(&mut source),
            "an object outside its clipping path" => {
                let art = filled(&mut source, "Tile");
                clipped_away(&mut source, art)
            }
            // The outlined fill of the type has the id of the region it clips to.
            "an object outside its type clipping path" => {
                let art = filled(&mut source, "Tile");
                let text = TextObject::point(craft_geom::Point::new(50.0, 60.0), "A", CharStyle::default());
                let text = Node::new(source.alloc_id(), NodeKind::Text(Box::new(text)));
                Node::new(source.alloc_id(), NodeKind::Group { children: vec![Arc::new(text), Arc::new(art)], clip: true })
            }
            "a hidden fill in a pattern" | "an instance outside its clipping path in a pattern" => {
                let tile = if what == "a hidden fill in a pattern" {
                    hidden_fill(&mut source)
                } else {
                    let art = instance(&mut source, "Many");
                    clipped_away(&mut source, art)
                };
                source.patterns.push(PatternDef::new("Unaffected", vec![Arc::new(tile)]));
                filled(&mut source, "Unaffected")
            }
            _ => black_square(&mut source, rect),
        };
        source.insert(Some(source.layers[0].id), 0, art).unwrap();
        let path = dir.file(&format!("source-{case}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        let d = s.doc().unwrap().doc.with_placed_art().into_owned();
        let mut sc = Scratch::new(d.clone(), Default::default());
        sc.symbol_nodes_left = 3;
        assert_eq!(layers_show_transparency(&mut sc, &d.layers), counts, "{what}");
        assert_eq!(sc.symbols_refused, counts, "{what}");
        if counts {
            assert_eq!(sc.symbol_nodes_left, 0, "the art of {what} is past the limit");
        }
        if what == "a solid fill" {
            assert_eq!(sc.symbol_nodes_left, 3, "patterns that the file does not paint with take nothing from the limit");
        }

        let mut sc = Scratch::new(d.clone(), Default::default());
        sc.symbol_nodes_left = 3;
        sc.plain(d.node(id).unwrap());
        assert_eq!(sc.live_refused, counts, "{what}");
        let error = sc.outline_error.take().map(|e| e.to_string());
        assert_eq!(error.as_deref(), counts.then_some(TOO_MANY_SYMBOL_OBJECTS), "{what}");
    }
}

/// The pattern tiles of a placed file off the page take nothing from the object limit of the art that
/// shows. When they do not fit in the limit for art off the page, a placement of the file on the page
/// prepares them.
#[test]
fn a_placed_file_off_the_page_leaves_its_patterns_to_one_that_shows() {
    use crate::tests_links::{Folder, place, session, write};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, PatternDef, Symbol};

    let mut source = Document::new(100.0, 100.0);
    let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
    let squares = (0..10).map(|_| Arc::new(black_square(&mut source, rect))).collect();
    let many = Node::group(source.alloc_id(), squares);
    source.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
    let tile = instance(&mut source, "Many");
    source.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
    let look = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
    let patterned = Node { appearance: look.into(), ..black_square(&mut source, rect) };
    source.insert(Some(source.layers[0].id), 0, patterned).unwrap();
    let dir = Folder::new("flatten-placed-pattern-off-page");
    let path = dir.file("source.vectorcraft");
    write(&path, &vectorcraft_format::save_file(&source));
    let mut s = session();
    let id = place(&mut s, &path);
    let d = s.doc().unwrap().doc.with_placed_art().into_owned();
    let n = d.node(id).unwrap();
    // The placed page is centered on (200, 150).
    let (off, on) = (Rect::new(1000.0, 0.0, 1100.0, 100.0), Rect::new(0.0, 0.0, 400.0, 400.0));

    for (unshown, prepared) in [(3, false), (50, true)] {
        let mut sc = Scratch::new(d.clone(), Default::default());
        (sc.symbol_nodes_left, sc.unshown_nodes_left) = (50, unshown);
        let holds_symbol = |sc: &Scratch| sc.doc.patterns.iter().find(|p| p.name.ends_with("/Tile")).unwrap().art.iter().any(|a| holds_instance(a));

        sc.plain_root(n, &d, id, Some(OutlineOutput::new(std::slice::from_ref(&off), &d, id)));
        assert_eq!((sc.symbol_nodes_left, holds_symbol(&sc)), (50, !prepared), "off the page, {unshown} objects left");
        assert_eq!(std::mem::take(&mut sc.symbols_refused), !prepared, "the file has a tile that does not fit, {unshown} objects left");

        sc.plain_root(n, &d, id, Some(OutlineOutput::new(std::slice::from_ref(&on), &d, id)));
        assert_eq!((sc.symbol_nodes_left < 50, holds_symbol(&sc)), (!prepared, false), "on the page, {unshown} objects left before");
        assert_eq!((sc.live_refused, sc.outline_error.is_some()), (false, false), "{unshown} objects left before");
    }
}

/// A placed file paints with a pattern whose tile is past the object limit on its left half and has a
/// black square on its right half. Only output that shows the left half reports the limit, also
/// where a clipping path or a clipping opacity mask, of any object around it, hides the part of the
/// patterned object on the right half. That part counts where a knockout layer or page
/// makes the masked art remove the art below it, where a layer paints a fill in the shapes of the
/// masked art, and when every stroke is outlined.
#[test]
fn symbol_art_past_the_object_limit_in_a_pattern_stops_only_the_pages_that_show_the_pattern() {
    use crate::tests_links::{Folder, place, session, write};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, LayerColor, OpacityMask, PatternDef, Symbol};

    let dir = Folder::new("flatten-placed-pattern-page");
    let hidden_by = [
        "nothing",
        "a clipping path",
        "a mask of the object",
        "a mask of its group",
        "a mask of the file",
        "a mask of the file, outlining every stroke",
        "a mask of the layer",
        "a mask of the layer in a knockout layer",
        "a mask of the layer in a layer with a fill",
        "a mask of the file in a layer with a fill",
        "a mask of the layer in a knockout page",
        "a mask of the file in a knockout page",
    ];
    for (case, what) in hidden_by.into_iter().enumerate() {
        let mut source = Document::new(100.0, 100.0);
        let left = Rect::new(0.0, 0.0, 10.0, 10.0);
        let squares = (0..10).map(|_| Arc::new(black_square(&mut source, left))).collect();
        let many = Node::group(source.alloc_id(), squares);
        source.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
        let tile = instance(&mut source, "Many");
        source.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let look = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
        let reach = if what == "nothing" { left } else { Rect::new(0.0, 0.0, 100.0, 10.0) };
        let mut patterned = Node { appearance: look.into(), ..black_square(&mut source, reach) };
        if what == "a clipping path" {
            let region = black_square(&mut source, left);
            let children = vec![Arc::new(region), Arc::new(patterned)];
            patterned = Node::new(source.alloc_id(), NodeKind::Group { children, clip: true });
        }
        if what == "a mask of its group" {
            patterned = Node::group(source.alloc_id(), vec![Arc::new(patterned)]);
        }
        if matches!(what, "a mask of the object" | "a mask of its group") {
            let shown = black_square(&mut source, left);
            patterned.extras_mut().mask = Some(Box::new(OpacityMask::new(shown, true)));
        }
        let square = black_square(&mut source, Rect::new(90.0, 0.0, 100.0, 10.0));
        for art in [patterned, square] {
            source.insert(Some(source.layers[0].id), 0, art).unwrap();
        }
        let path = dir.file(&format!("source-{case}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        let mut d = s.doc().unwrap().doc.with_placed_art().into_owned();
        // The placed page is centered on (200, 150).
        let left_page = Rect::new(100.0, 50.0, 200.0, 250.0);
        let (in_knockout, in_fill) = (what.ends_with("in a knockout layer"), what.ends_with("in a layer with a fill"));
        let outlines = what.ends_with("outlining every stroke");
        let layer = d.ancestry(id).unwrap()[0];
        let masked = [("a mask of the file", id), ("a mask of the layer", layer)].into_iter().find(|(start, _)| what.starts_with(start));
        if let Some((_, masked)) = masked {
            let shown = black_square(&mut d, left_page);
            d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(shown, true)));
        }
        if in_knockout || in_fill {
            let mut outer = Node::layer(d.alloc_id(), "Outer", LayerColor::Preset(0));
            if in_fill {
                outer.appearance = black_square(&mut d, left).appearance;
            } else {
                outer.knockout = Knockout::On;
            }
            *outer.children_mut().unwrap() = std::mem::take(&mut d.layers);
            d.layers = vec![Arc::new(outer)];
        }
        d.page_knockout = what.ends_with("in a knockout page");
        let right = d.page_knockout || in_knockout || in_fill || outlines;
        for (page, shows) in [(left_page, true), (Rect::new(200.0, 50.0, 300.0, 250.0), right)] {
            let mut sc = Scratch::new(d.clone(), FlattenOptions { strokes_to_outlines: outlines, ..Default::default() });
            sc.symbol_nodes_left = 3;
            sc.plain_root(d.node(id).unwrap(), &d, id, Some(OutlineOutput::new(std::slice::from_ref(&page), &d, id)));
            assert_eq!(sc.live_refused, shows, "hidden by {what}, page {page:?}");
            let error = sc.outline_error.take().map(|e| e.to_string());
            assert_eq!(error.as_deref(), shows.then_some(TOO_MANY_SYMBOL_OBJECTS), "hidden by {what}, page {page:?}");
        }
    }
}

/// Give placed document `id` of `d` the transform that leaves its art at the coordinates in the file.
fn place_at_file_origin(d: &mut Document, id: NodeId) {
    let NodeKind::PlacedDocument(p) = &mut d.node_mut(id).unwrap().kind else { panic!("a placed document") };
    let frame = vectorcraft_doc::placed_document::read_cached(p).unwrap().frame;
    (p.width, p.height, p.xf) = (frame.width(), frame.height(), Affine::translate(frame.origin().to_vec2()));
    assert_eq!(p.art_xf(frame), Some(Affine::IDENTITY));
}

/// The number of symbol instances in `n`, in its opacity masks included.
fn instances_with_masks(n: &Node) -> usize {
    let mut instances = 0;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    instances
}

/// A symbol instance in a placed file, or in the art of a symbol there, and a repeat have an opacity
/// mask of their own that shows 50 squares. The squares take from the object limit once.
#[test]
fn the_own_opacity_masks_of_objects_in_a_placed_file_count_once() {
    use crate::tests_links::{Folder, place, session, write};
    use vectorcraft_doc::{OpacityMask, RepeatKind, RepeatSpec, Symbol};

    let dir = Folder::new("flatten-placed-own-mask");
    for (case, object) in ["an instance", "an instance in a symbol", "a repeat"].into_iter().enumerate() {
        let mut source = Document::new(100.0, 100.0);
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        let squares = (0..50).map(|_| Arc::new(black_square(&mut source, rect))).collect();
        let many = Node::group(source.alloc_id(), squares);
        source.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
        let one = black_square(&mut source, rect);
        source.symbols.push(Symbol { name: "One".into(), art: Arc::new(one), dynamic: false });
        let mut art = instance(&mut source, "One");
        if object == "a repeat" {
            let mut spec = RepeatSpec::grid(vec![Arc::new(black_square(&mut source, rect))], 16.0, 0.0);
            if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
                (*rows, *cols) = (1, 2);
            }
            art = Node::new(source.alloc_id(), NodeKind::Repeat(spec));
        }
        art.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(&mut source, "Many"), true)));
        if object == "an instance in a symbol" {
            let holder = Node::group(source.alloc_id(), vec![Arc::new(art)]);
            source.symbols.push(Symbol { name: "Holder".into(), art: Arc::new(holder), dynamic: false });
            art = instance(&mut source, "Holder");
        }
        source.insert(Some(source.layers[0].id), 0, art).unwrap();
        let path = dir.file(&format!("source-{case}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        let moved = s.doc().unwrap().doc.with_placed_art().into_owned();
        let mut in_place = moved.clone();
        place_at_file_origin(&mut in_place, id);
        for (d, placement) in [(moved, "moved"), (in_place, "at the file's place")] {
            let what = format!("{object}, {placement}");
            let n = d.node(id).unwrap().clone();
            let mut sc = Scratch::new(d, Default::default());
            let budget = sc.symbol_nodes_left;

            let plain = sc.plain(&n);

            assert_eq!(instances_with_masks(&plain), 0, "{what}");
            let used = budget - sc.symbol_nodes_left;
            assert!((50..100).contains(&used), "{what}: {used} objects");

            sc.symbol_nodes_left = used;
            assert_eq!(instances_with_masks(&sc.plain(&n)), 0, "{what}: the art fits the limit exactly");
            assert!(!sc.live_refused && sc.outline_error.is_none(), "{what}");
        }
    }
}

/// The mask in the art of a placed file's symbol makes 60 copies that a Pathfinder effect unites.
/// The copies come out of the object limit with the 60 other objects of the art, though the mask
/// that is left has few objects. When the mask and the art fit the limit only one at a time, the
/// instance stays as it is and the limit is reported.
#[test]
fn objects_a_mask_in_symbol_art_makes_and_loses_count() {
    use crate::tests_links::{Folder, place, session, write};
    use serde_json::json;
    use vectorcraft_doc::{OpacityMask, Symbol};

    let dir = Folder::new("flatten-placed-mask-work");
    let mut source = Document::new(100.0, 50.0);
    let mut copied = black_square(&mut source, Rect::new(0.0, 0.0, 6.0, 12.0));
    copied.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 0.1, "copies": 60}), visible: true });
    let mut united = Node::group(source.alloc_id(), vec![Arc::new(copied)]);
    united.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
    let mut art = black_square(&mut source, Rect::new(0.0, 0.0, 12.0, 12.0));
    art.extras_mut().mask = Some(Box::new(OpacityMask::new(united, true)));
    let plain = (0..60).map(|_| Arc::new(black_square(&mut source, Rect::new(0.0, 0.0, 12.0, 12.0)))).collect::<Vec<_>>();
    let art = Node::group(source.alloc_id(), plain.into_iter().chain([Arc::new(art)]).collect());
    source.symbols.push(Symbol { name: "Masked".into(), art: Arc::new(art), dynamic: false });
    let art = instance(&mut source, "Masked");
    source.insert(Some(source.layers[0].id), 0, art).unwrap();
    let path = dir.file("source.vectorcraft");
    write(&path, &vectorcraft_format::save_file(&source));

    let mut s = session();
    let id = place(&mut s, &path);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.scale", &json!({"sx": 160})).unwrap();
    let d = s.doc().unwrap().doc.with_placed_art().into_owned();
    let n = d.node(id).unwrap().clone();
    let mut sc = Scratch::new(d.clone(), Default::default());
    let budget = sc.symbol_nodes_left;

    let plain = sc.plain(&n);

    assert!(!sc.live_refused && sc.outline_error.is_none());
    assert!(plain.count_with_masks() < 90, "the copies are united: {} objects", plain.count_with_masks());
    let used = budget - sc.symbol_nodes_left;
    assert!(used >= 120, "{used} objects taken from the limit");

    for (limit, refused) in [(used, false), (used - 1, true)] {
        let mut sc = Scratch::new(d.clone(), Default::default());
        sc.symbol_nodes_left = limit;

        let plain = sc.plain(&n);

        let mut instances = 0;
        plain.walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
        assert_eq!(instances, usize::from(refused), "{limit} of {used} objects");
        assert_eq!(sc.live_refused, refused, "{limit} of {used} objects");
        assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), refused.then_some(TOO_MANY_MASK_OBJECTS));
    }
}

/// A placed file has a small opacity mask on the left page and one past the object limit on the
/// right page, on objects of the file, in the art of a symbol, also where the placement leaves the
/// file's coordinates as they are, and in that art bent by an envelope.
/// The copies of a repeat, which share their ids, have one past the limit on each page.
#[test]
fn opacity_masks_past_the_object_limit_stop_only_the_pages_that_show_them() {
    use crate::tests_links::{Folder, place, session, write};
    use vectorcraft_doc::{OpacityMask, RepeatKind, RepeatSpec, Symbol};

    let dir = Folder::new("flatten-placed-mask-pages");
    for what in ["objects", "a symbol", "a symbol at the file's place", "an envelope", "a repeat"] {
        let mut source = Document::new(100.0, 100.0);
        let repeats = what == "a repeat";
        let masked = [("Many", 50, if repeats { -20.0 } else { 8.0 }), ("Few", 1, -20.0)].map(|(name, squares, x)| {
            let squares = (0..squares).map(|_| Arc::new(black_square(&mut source, Rect::new(x, -5.0, x + 12.0, 5.0)))).collect();
            let shown = Node::group(source.alloc_id(), squares);
            source.symbols.push(Symbol { name: name.into(), art: Arc::new(shown), dynamic: false });
            let mask = OpacityMask::new(instance(&mut source, name), true);
            let mut square = black_square(&mut source, Rect::new(x, -5.0, x + 12.0, 5.0));
            square.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..mask }));
            Arc::new(square)
        });
        let mut art = Node::group(source.alloc_id(), masked.to_vec());
        if repeats {
            let mut spec = RepeatSpec::grid(vec![masked[0].clone()], 16.0, 0.0);
            if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
                (*rows, *cols) = (1, 2);
            }
            art = Node::new(source.alloc_id(), NodeKind::Repeat(spec));
        } else if what != "objects" {
            source.symbols.push(Symbol { name: "Masked".into(), art: Arc::new(art), dynamic: false });
            art = instance(&mut source, "Masked");
        }
        if what == "an envelope" {
            art = arched(&mut source, vec![art], Default::default());
        }
        effects::place_from_file(&mut art, Affine::translate((50.0, 50.0)), 1.0);
        source.insert(Some(source.layers[0].id), 0, art).unwrap();
        let path = dir.file(&format!("{}.vectorcraft", what.replace(' ', "-")));
        write(&path, &vectorcraft_format::save_file(&source));

        // The placed page is centered on (200, 150).
        let mut s = session();
        let id = place(&mut s, &path);
        let mut d = s.doc().unwrap().doc.with_placed_art().into_owned();
        let mut center = craft_geom::Vec2::new(200.0, 150.0);
        if what == "a symbol at the file's place" {
            place_at_file_origin(&mut d, id);
            center = craft_geom::Vec2::new(50.0, 50.0);
        }
        let n = d.node(id).unwrap().clone();
        let mut sc = Scratch::new(d.clone(), Default::default());
        let budget = sc.symbol_nodes_left;
        sc.plain(&n);
        let used = budget - sc.symbol_nodes_left;
        assert!(used > 50 && !sc.live_refused, "{what}: {used} objects");

        // The repeat has a copy of the mask with 50 squares on each page.
        for (region, refused) in [(Rect::new(-100.0, -100.0, 0.0, 100.0), false), (Rect::new(0.0, -100.0, 100.0, 100.0), !repeats)] {
            let region = region + center;
            let output = OutlineOutput::new(std::slice::from_ref(&region), &d, id);
            if !refused {
                let mut sc = Scratch::new(d.clone(), Default::default());
                sc.plain_in(&n, Some(output));
                assert!(budget - sc.symbol_nodes_left <= used - 40, "a mask off the page takes nothing from the limit in {what}");
            }
            let mut sc = Scratch::new(d.clone(), Default::default());
            // Room for all but one mask with 50 squares.
            sc.symbol_nodes_left = used - 40;

            let plain = sc.plain_in(&n, Some(output));

            assert_eq!(sc.live_refused, refused, "the masks in {what} on the page {region:?}");
            assert_eq!(sc.outline_error.is_some(), refused, "the masks in {what} on the page {region:?}");
            if !refused {
                let mut left = vec![];
                vectorcraft_doc::swatches::walk_with_masks(&plain, &mut |n| {
                    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                        left.push(symbol.clone());
                    }
                });
                assert!(matches!(&left[..], [name] if name.ends_with("Many")), "only the mask off the page stays as it is in {what}: {left:?}");
            }
        }
    }
}

/// A group with a Transform and one member, a black square with Extrude, drawn as its image with
/// `rendered` and as its shaded faces otherwise.
fn group_with_solid(d: &mut Document, rect: Rect, rendered: bool) -> Node {
    use serde_json::json;

    let mut params = json!({"depth": 60, "position": "isometricTop"});
    if rendered {
        params["render"] = json!({"mode": "rendered", "quality": "low"});
    }
    let mut solid = black_square(d, rect);
    solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params, visible: true });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(solid)]);
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 50, "scaleV": 50}), visible: true });
    group
}

fn images_and_paths(n: &Node) -> (usize, usize) {
    let (mut images, mut paths) = (0, 0);
    n.walk(&mut |c| {
        images += usize::from(matches!(&c.kind, NodeKind::Image(_)));
        paths += usize::from(matches!(&c.kind, NodeKind::Path { .. }));
    });
    (images, paths)
}

/// The Offset Path of a group reaches the 3D art in it, unless a layer around it has a fill of its own
/// and a geometry effect, past which the art keeps its 3D effect. A Pathfinder effect takes the paths
/// there too. The instance in the group converts to the same alone and with its layer.
#[test]
fn rendered_members_in_an_offset_group_follow_the_layer_around_it() {
    use serde_json::json;

    for (layer_effect, painted, image) in [
        (Some("distort.transform"), false, false),
        (None, true, false),
        (Some("distort.transform"), true, true),
        (Some("path.offsetPath"), true, true),
        (Some("pathfinder.add"), true, false),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let solid = group_with_solid(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0), true);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Solid".into(), art: Arc::new(solid), dynamic: false });
        let effect = |id: &str| Effect { id: id.into(), params: json!({"offset": 2, "moveH": 10}), visible: true };
        let mut root = instance(&mut d, "Solid");
        root.appearance.effects.push(effect("distort.transform"));
        let mut holder = Node::group(d.alloc_id(), vec![Arc::new(root.clone())]);
        holder.appearance.effects.push(effect("path.offsetPath"));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, holder).unwrap();
        if painted {
            let look = black_square(&mut d, Rect::ZERO).appearance;
            d.node_mut(layer).unwrap().appearance = look;
        }
        d.node_mut(layer).unwrap().appearance.effects.extend(layer_effect.map(effect));

        let alone = Scratch::new(d.clone(), Default::default()).plain_root(&root, &d, root.id, None);
        let whole = Scratch::new(d.clone(), Default::default()).plain(d.node(layer).unwrap());

        for (how, art) in [("alone", &alone), ("with its layer", &whole)] {
            let (images, paths) = images_and_paths(art);
            assert_eq!((images, paths > 0), (usize::from(image), !image), "{layer_effect:?}, painted: {painted}, converted {how}");
        }
        assert_eq!(shows_faces(&d, d.node(root.id).unwrap()), !image, "{layer_effect:?}, painted: {painted}");
    }
}

/// The Offset Path of a layer reaches the art of a symbol instance without geometry effects in it, as
/// that of a group in the symbol does: a rendered member there gives the shaded faces. Under a
/// Transform effect of the layer it gives its image.
#[test]
fn rendered_members_in_a_plain_instance_follow_the_effects_around_it() {
    use serde_json::json;
    use vectorcraft_doc::Symbol;

    let effect = |id: &str| Effect { id: id.into(), params: json!({"offset": 2, "moveH": 10}), visible: true };
    for (layer_effect, layer_paints, offset_group, image) in [
        ("distort.transform", true, true, false),
        ("distort.transform", false, false, true),
        ("path.offsetPath", false, false, false),
        ("path.offsetPath", false, true, false),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let solid = group_with_solid(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0), true);
        d.symbols.push(Symbol { name: "Solid".into(), art: Arc::new(solid), dynamic: false });
        let mut nested = instance(&mut d, "Solid");
        nested.appearance.effects.push(effect("distort.transform"));
        let mut holder = Node::group(d.alloc_id(), vec![Arc::new(nested)]);
        if offset_group {
            holder.appearance.effects.push(effect("path.offsetPath"));
        }
        d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(holder), dynamic: false });
        let outer = instance(&mut d, "Outer");
        let (layer, id) = (d.layers[0].id, outer.id);
        d.insert(Some(layer), 0, outer.clone()).unwrap();
        if layer_paints {
            let look = black_square(&mut d, Rect::ZERO).appearance;
            d.node_mut(layer).unwrap().appearance = look;
        }
        d.node_mut(layer).unwrap().appearance.effects.push(effect(layer_effect));

        let plain = Scratch::new(d.clone(), Default::default()).plain_root(&outer, &d, id, None);

        let (images, paths) = images_and_paths(&plain);
        let what = format!("{layer_effect}, painted: {layer_paints}, an offset group in the symbol: {offset_group}");
        assert_eq!((images, paths > 0), (usize::from(image), !image), "{what}");
    }
}

/// The Offset Path of a repeat reshapes the paths of its copies, so a rendered member in them gives the
/// shaded faces, also in a group with a fill of its own and a Transform. That group converts to the
/// image without the Offset Path.
#[test]
fn rendered_members_in_an_offset_repeat_give_their_faces_in_a_painted_group() {
    use serde_json::json;
    use vectorcraft_doc::RepeatSpec;

    let effect = |id: &str| Effect { id: id.into(), params: json!({"offset": 2, "moveH": 10}), visible: true };
    for offset in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let solid = group_with_solid(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0), true);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Solid".into(), art: Arc::new(solid), dynamic: false });
        let mut nested = instance(&mut d, "Solid");
        nested.appearance.effects.push(effect("distort.transform"));
        let spec = RepeatSpec::grid(vec![Arc::new(nested)], 100.0, 100.0);
        let mut repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        if offset {
            repeat.appearance.effects.push(effect("path.offsetPath"));
        }
        let mut holder = Node::group(d.alloc_id(), vec![Arc::new(repeat)]);
        holder.appearance = black_square(&mut d, Rect::ZERO).appearance;
        holder.appearance.effects.push(effect("distort.transform"));

        let plain = Scratch::new(d, Default::default()).plain(&holder);

        let (images, paths) = images_and_paths(&plain);
        assert_eq!((images > 0, paths > 0), (!offset, offset), "Offset Path on the repeat: {offset}");
    }
}

/// A symbol instance without effects of its own is not baked, and it keeps the image of a 3D object in
/// Rendered mode in its art, here in an instance with a Transform, when its layer has a fill of its own:
/// the effects of such a layer leave the 3D effects in it as they are.
#[test]
fn a_plain_symbol_instance_keeps_its_image_under_the_effects_of_a_painted_layer() {
    use serde_json::json;
    use vectorcraft_doc::Symbol;

    let mut d = Document::new(200.0, 200.0);
    let solid = group_with_solid(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0), true);
    d.symbols.push(Symbol { name: "Solid".into(), art: Arc::new(solid), dynamic: false });
    let mut moved = instance(&mut d, "Solid");
    moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    let outer = Node::group(d.alloc_id(), vec![Arc::new(moved)]);
    d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false });
    let root = instance(&mut d, "Outer");
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, root.clone()).unwrap();
    let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true };
    let look = black_square(&mut d, Rect::ZERO).appearance;
    let around = d.node_mut(layer).unwrap();
    around.appearance = look;
    around.appearance.effects.push(offset);
    assert!(!effects::needs_bake(&root), "the instance stays live");

    let plain = Scratch::new(d.clone(), Default::default()).plain_root(&root, &d, root.id, None);

    assert_eq!(images_and_paths(&plain), (1, 0));
}

/// Type on a perspective plane and off it holds the image of an inline graphic's member in Rendered
/// mode, and the image's see-through pixels count where the file has no transparency. Without
/// Rendered mode, and in a group whose effects reshape paths only, the member gives its shaded faces.
#[test]
fn rendered_members_in_an_inline_graphic_draw_their_image() {
    use serde_json::json;

    let (mut s, rect) = crate::tests_persp_select::persp_session();
    s.execute("perspective.release", &json!({"ids": [rect.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    // The selection is the instance that replaced the square.
    s.execute("edit.clear", &json!({})).unwrap();
    let id = s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap()["id"].as_u64().unwrap();
    s.execute("perspective.attach", &json!({"ids": [id], "plane": "right"})).unwrap();
    s.execute("text.insertInline", &json!({"id": id, "at": 5, "symbol": "Box"})).unwrap();
    for (what, on_plane, rendered, offset, image) in [
        ("rendered on a plane", true, true, false, true),
        ("shaded on a plane", true, false, false, false),
        ("rendered on a plane in an offset group", true, true, true, false),
        ("rendered off a plane", false, true, false, true),
        ("shaded off a plane", false, false, false, false),
        ("rendered off a plane in an offset group", false, true, true, false),
    ] {
        let mut d: Document = (*s.doc().unwrap().doc).clone();
        let solid = group_with_solid(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), rendered);
        d.symbols.iter_mut().find(|s| s.name == "Box").unwrap().art = Arc::new(solid);
        if !on_plane {
            d.node_mut(NodeId(id)).unwrap().extras_mut().perspective = None;
        }
        let text = d.node(NodeId(id)).unwrap().clone();
        assert_eq!(text.projection().is_some(), on_plane, "{what}");
        let letters = images_and_paths(&outlined_text(&d, &text, false).unwrap()).1;
        let mut holder = Node::group(d.alloc_id(), vec![Arc::new(text)]);
        let mut outlined = d.clone();
        if offset {
            let effect = Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true };
            holder.appearance.effects.push(effect.clone());
            let layer = outlined.ancestry(NodeId(id)).unwrap()[0];
            outlined.node_mut(layer).unwrap().appearance.effects.push(effect);
        }

        let mut sc = Scratch::new(d, FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() });
        let plain = sc.plain(&holder);
        assert_eq!(draws_image(&plain, sc.o.no_transparency.as_ref().unwrap()), image, "{what}");
        // Type outlined where it is follows the effects of the layer it is on.
        let out = outline_text_in_place(&mut outlined, NodeId(id), &mut LiveClipWork::default(), &|_| false, &|_| {}).unwrap().unwrap();

        for (how, art) in [("converted", &plain), ("outlined in place", outlined.node(out.id).unwrap())] {
            let (images, paths) = images_and_paths(art);
            assert_eq!((images, paths > letters), (usize::from(image), !image), "{what}, {how}: {paths} paths, {letters} of letters");
        }
    }
}

/// A repeat in a placed file has a copy of an opacity mask with 50 squares on each page. A page
/// counts its own copy, also where the placement leaves the file's coordinates as they are and
/// where the repeat is in the art of a symbol. An effect on the placement changes the art of the
/// repeat before its copies are told apart, so every copy's mask shows its art. A Pathfinder effect
/// on the repeat, which does nothing there, leaves the copies apart.
#[test]
fn the_masks_of_a_repeat_count_by_the_copies_the_page_shows() {
    use crate::tests_links::{Folder, place, session, write};
    use serde_json::json;
    use vectorcraft_doc::{OpacityMask, RepeatKind, RepeatSpec, Symbol};

    let dir = Folder::new("flatten-placed-repeat-masks");
    for (case, what) in ["at the file's place", "in a symbol", "under an effect", "with a Pathfinder effect"].into_iter().enumerate() {
        let mut source = Document::new(100.0, 100.0);
        let rect = Rect::new(-20.0, -5.0, -8.0, 5.0);
        let squares = (0..50).map(|_| Arc::new(black_square(&mut source, rect))).collect();
        let many = Node::group(source.alloc_id(), squares);
        source.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
        let mask = OpacityMask::new(instance(&mut source, "Many"), true);
        let mut square = black_square(&mut source, rect);
        square.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..mask }));
        // The copies are 28 pt apart, on either side of the middle of the file's page.
        let mut spec = RepeatSpec::grid(vec![Arc::new(square)], 16.0, 0.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
            (*rows, *cols) = (1, 2);
        }
        let mut art = Node::new(source.alloc_id(), NodeKind::Repeat(spec));
        if what == "in a symbol" {
            source.symbols.push(Symbol { name: "Row".into(), art: Arc::new(art), dynamic: false });
            art = instance(&mut source, "Row");
        } else if what == "with a Pathfinder effect" {
            art.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
        }
        effects::place_from_file(&mut art, Affine::translate((50.0, 50.0)), 1.0);
        source.insert(Some(source.layers[0].id), 0, art).unwrap();
        let path = dir.file(&format!("repeat-{case}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&source));

        let mut s = session();
        let id = place(&mut s, &path);
        let mut d = s.doc().unwrap().doc.with_placed_art().into_owned();
        // The placed page is centered on (200, 150).
        let mut origin = craft_geom::Vec2::new(150.0, 100.0);
        let n = d.node_mut(id).unwrap();
        if what == "at the file's place" {
            let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
            (p.width, p.height, p.xf) = (100.0, 100.0, Affine::IDENTITY);
            origin = craft_geom::Vec2::ZERO;
        } else if what == "under an effect" {
            let params = json!({"temperature": 100});
            n.appearance.effects.push(Effect { id: "adjust.temperatureTint".into(), params, visible: true });
        }
        let n = d.node(id).unwrap().clone();
        let mut sc = Scratch::new(d.clone(), Default::default());
        let budget = sc.symbol_nodes_left;
        sc.plain(&n);
        let used = budget - sc.symbol_nodes_left;
        assert!(used > 50 && !sc.live_refused, "{what}: {used} objects");

        for page in [Rect::new(0.0, 0.0, 50.0, 100.0), Rect::new(50.0, 0.0, 100.0, 100.0)] {
            let page = page + origin;
            let mut sc = Scratch::new(d.clone(), Default::default());

            let plain = sc.plain_in(&n, Some(OutlineOutput::new(std::slice::from_ref(&page), &d, id)));

            assert!(!sc.live_refused && sc.outline_error.is_none(), "{what}, page {page:?}");
            let mut instances = 0;
            vectorcraft_doc::swatches::walk_with_masks(&plain, &mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
            if what == "under an effect" {
                assert_eq!(instances, 0, "every mask of the repeat shows its art, page {page:?}");
            } else {
                assert_eq!(instances, 1, "only the mask off the page stays as it is {what}, page {page:?}");
                assert!(budget - sc.symbol_nodes_left <= used - 40, "the copy off the page takes nothing from the limit {what}, page {page:?}");
            }
        }
    }
}

/// A color adjustment leaves the placement's masks where they are and a Transform moves them, so
/// only the masks that the page shows count. A Drop Shadow, and a Transform with copies, can draw
/// any of them where it reaches.
#[test]
fn effects_on_or_around_a_placement_count_the_masks_the_page_can_show() {
    use crate::tests_links::{Folder, place, session, write};
    use serde_json::json;
    use vectorcraft_doc::{OpacityMask, Symbol};

    let dir = Folder::new("flatten-placed-mask-effects");
    let mut source = Document::new(100.0, 100.0);
    let masked = [("Many", 50, 58.0), ("Few", 1, 30.0)].map(|(name, squares, x)| {
        let rect = Rect::new(x, 45.0, x + 12.0, 55.0);
        let squares = (0..squares).map(|_| Arc::new(black_square(&mut source, rect))).collect();
        let art = Node::group(source.alloc_id(), squares);
        source.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        let mask = OpacityMask::new(instance(&mut source, name), true);
        let mut square = black_square(&mut source, rect);
        square.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..mask }));
        Arc::new(square)
    });
    let art = Node::group(source.alloc_id(), masked.to_vec());
    source.insert(Some(source.layers[0].id), 0, art).unwrap();
    let path = dir.file("masks.vectorcraft");
    write(&path, &vectorcraft_format::save_file(&source));

    // The placed page is centered on (200, 150), so the mask with 50 squares is on the right page.
    let mut s = session();
    let id = place(&mut s, &path);
    let placed = s.doc().unwrap().doc.with_placed_art().into_owned();
    let pages = [Rect::new(100.0, 50.0, 200.0, 250.0), Rect::new(200.0, 50.0, 300.0, 250.0)];
    for (effect, params, refused) in [
        ("adjust.temperatureTint", json!({"temperature": 100}), [false, true]),
        ("distort.transform", json!({"moveH": -40}), [true, false]),
        ("distort.transform", json!({"moveH": 5, "copies": 1}), [true, true]),
        ("stylize.dropShadow", json!({"x": 2, "y": 2, "blur": 0}), [true, true]),
    ] {
        for around in [false, true] {
            let effect = Effect { id: effect.into(), params: params.clone(), visible: true };
            let mut d = placed.clone();
            if around {
                let n = Arc::unwrap_or_clone(d.remove(id).unwrap());
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(n)]);
                group.appearance.effects.push(effect.clone());
                d.insert(Some(d.layers[0].id), 0, group).unwrap();
            } else {
                d.node_mut(id).unwrap().appearance.effects.push(effect.clone());
            }
            let n = d.node(id).unwrap().clone();
            let mut sc = Scratch::new(d.clone(), Default::default());
            let budget = sc.symbol_nodes_left;
            sc.plain(&n);
            let used = budget - sc.symbol_nodes_left;
            assert!(used > 50 && !sc.live_refused, "{}: {used} objects", effect.id);

            for (page, refused) in pages.iter().zip(refused) {
                let mut sc = Scratch::new(d.clone(), Default::default());
                // Room for all but the mask with 50 squares.
                sc.symbol_nodes_left = used - 40;

                sc.plain_in(&n, Some(OutlineOutput::new(std::slice::from_ref(page), &d, id)));

                assert_eq!(sc.live_refused, refused, "{} around the placement: {around}, page {page:?}", effect.id);
            }
        }
    }
}

/// The outlines of type with inline graphics share one limit on objects. The graphics of type
/// past it are instances of their symbols, on a perspective plane too, and no more art is built.
#[test]
fn inline_graphics_of_outlined_type_past_the_shared_limit_are_instances() {
    use vectorcraft_doc::{CharStyle, InlineArt, Symbol, TextObject, TextRun};

    let (mut s, _) = crate::tests_persp_select::persp_session();
    let mut d = Document::clone(&s.doc().unwrap().doc);
    let dot = black_square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
    d.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(dot), dynamic: false });
    let layer = d.layers[0].id;
    let texts = [1, 2, 3, 4].map(|row| {
        let mut text = TextObject::point(craft_geom::Point::new(430.0, 100.0 * f64::from(row)), "A", CharStyle::default());
        text.runs.push(TextRun::inline(InlineArt::new("Dot"), CharStyle::default()));
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let id = text.id;
        d.insert(Some(layer), usize::MAX, text).unwrap();
        id
    });
    s.edit("Type", |doc, _| {
        *doc = d;
        Ok(())
    })
    .unwrap();
    s.execute("perspective.attach", &serde_json::json!({"ids": [texts[3].0], "plane": "right"})).unwrap();
    let mut d = Document::clone(&s.doc().unwrap().doc);
    assert!(d.node(texts[3]).unwrap().projection().is_some());

    // Hidden type takes nothing from the type that shows.
    let (mut hidden, mut shaped) = (d.clone(), d.clone());
    hidden.node_mut(texts[0]).unwrap().visible = false;
    let mut spent = LiveClipWork::default();
    outline_text_in_place(&mut hidden, texts[0], &mut spent, &|_| false, &|_| {}).unwrap().unwrap();
    let one = vectorcraft_doc::MAX_SYMBOL_NODES - graphics_left(&spent).1;
    assert!(one > 1 && graphics_left(&spent).0 == vectorcraft_doc::MAX_SYMBOL_NODES, "{one}");

    let mut work = live_clip_work(2 * one + 1);
    let mut instances = vec![];
    for id in texts {
        let out = outline_text_in_place(&mut d, id, &mut work, &|_| false, &|_| {}).unwrap().unwrap();
        let (mut found, mut marked) = (0, 0);
        d.node(out.id).unwrap().walk(&mut |n| {
            found += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. }));
            marked += usize::from(n.extras().inline_art);
        });
        assert_eq!(marked, 0, "the outlines are objects of the document, without the marks of inline graphics");
        instances.push(found);
    }
    assert_eq!(instances, [0, 0, 1, 1]);
    assert_eq!(graphics_left(&work).0, 0, "nothing is left to build more art");

    // A shape effect of type on a plane does not reach instances, so that type stays type.
    shaped.node_mut(texts[3]).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"rotate": 30}),
        visible: true,
    });
    assert!(outline_text_in_place(&mut shaped, texts[3], &mut work, &|_| false, &|_| {}).unwrap().is_none());
    assert!(work.graphics_stay(&shaped, texts[3], true, None));
    assert!(!LiveClipWork::default().graphics_stay(&shaped, texts[3], true, None), "the limit is not reached");
    shaped.node_mut(texts[3]).unwrap().visible = false;
    assert!(!work.shows(&shaped, texts[3]), "hidden type");
    shaped.node_mut(texts[3]).unwrap().visible = true;
    assert!(work.shows(&shaped, texts[3]));

    // The art that type of that kind gets when a graphic passes a limit of its own takes its objects
    // from the shared limit too: one object short, the type stays type and nothing is left.
    let mut past_own = shaped.clone();
    let keys = [0.0, 20.0].map(|x| Arc::new(black_square(&mut past_own, Rect::new(x, 0.0, x + 10.0, 10.0))));
    let blend = Node::new(past_own.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
    past_own.symbols.iter_mut().find(|s| s.name == "Dot").unwrap().art = Arc::new(blend);
    let outline = |left: u64| {
        let (mut d, mut work) = (past_own.clone(), live_clip_work(left));
        let out =
            vectorcraft_doc::live::with_generation_budget(1, || outline_text_in_place(&mut d, texts[3], &mut work, &|_| false, &|_| {})).unwrap();
        (out.is_some(), graphics_left(&work).0, work.graphics_stay(&d, texts[3], true, out.as_ref()))
    };
    let (made, left, _) = outline(vectorcraft_doc::MAX_SYMBOL_NODES);
    let used = vectorcraft_doc::MAX_SYMBOL_NODES - left;
    assert!(made && used > effects::SYMBOL_ART_MAX_NODES, "the graphic passes its own limit: {used}");
    assert_eq!(outline(used), (true, 0, false));
    assert_eq!(outline(used - 1), (false, 0, true));

    // Type at 0% opacity that draws nothing takes from the limit of the type that does not show.
    let mut transparent = shaped.clone();
    transparent.node_mut(texts[3]).unwrap().opacity = 0.0;
    let mut work = live_clip_work(0);
    assert!(!work.shows(&transparent, texts[3]));
    assert!(outline_text_in_place(&mut transparent, texts[3], &mut work, &|_| false, &|_| {}).unwrap().is_some());
    assert!(graphics_left(&work).1 < vectorcraft_doc::MAX_SYMBOL_NODES);

    assert!(outline_text_in_place(&mut shaped, texts[3], &mut LiveClipWork::default(), &|_| false, &|_| {}).unwrap().is_some());
}

#[test]
fn hidden_placed_document_clips_by_its_frame() {
    use crate::tests_links::{Folder, place, session, write};

    let dir = Folder::new("flatten-hidden-placed-clip");
    let mut source = Document::new(100.0, 50.0);
    let art = black_square(&mut source, Rect::new(10.0, 10.0, 20.0, 20.0));
    source.insert(Some(source.layers[0].id), 0, art).unwrap();
    let path = dir.file("source.vectorcraft");
    write(&path, &vectorcraft_format::save_file(&source));

    let mut s = session();
    let id = place(&mut s, &path);
    let mut d = s.doc().unwrap().doc.with_placed_art().into_owned();
    let mut clip = d.node(id).unwrap().clone();
    clip.visible = false;
    clip.set_clipping_path(true);
    let expected = effects::clip_outline(&clip);
    assert!(expected.is_some());
    let shown = black_square(&mut d, Rect::new(-100.0, -100.0, 200.0, 200.0));
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
    let mut sc = Scratch::new(d, Default::default());
    sc.symbol_nodes_left = 0;
    let plain = sc.plain(&group);
    let region = &plain.children().unwrap()[0];
    assert!(matches!(region.kind, NodeKind::Path { .. }));
    assert_eq!(effects::clip_outline(region), expected);
    assert_eq!(region.id, id);
    assert!(!region.visible && region.is_clipping_path() && region.appearance.items.is_empty());
    assert_eq!(sc.symbol_nodes_left, 0);
    assert!(!sc.live_refused && sc.outline_error.is_none());
}
