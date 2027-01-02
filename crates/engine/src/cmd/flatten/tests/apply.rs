use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Knockout, Node, NodeId, NodeKind, PatternDef, Symbol};
use vectorcraft_flatten::art::isolated_doc;
use vectorcraft_flatten::testing::{
    GUIDES_SEEN, KEPT_SEEN, Scratch, coverage_document, drop_overprints, expand_see_through, flatten_document, held_guides, opaque, render_raster,
    split_placed_source_groups,
};
use vectorcraft_flatten::{Applied, FlattenOptions, LiveClipWork, apply, outline_text_in_place, plan, report};
use vectorcraft_render::effects;

use crate::Session;

/// Raster coverage and plain art keep the flat region that type on a perspective plane clips to
/// on the canvas, as the clipping path and in a group that is the clipping path.
#[test]
fn flatten_coverage_keeps_the_clip_of_type_in_perspective() {
    for nested in [false, true] {
        let (mut s, rect) = crate::tests_persp_select::persp_session();
        let mut clip = s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap()["id"].as_u64().unwrap();
        s.execute("perspective.attach", &json!({"ids": [clip], "plane": "right"})).unwrap();
        if nested {
            s.execute("select.set", &json!({"ids": [clip]})).unwrap();
            clip = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        }
        let mask = s.execute("object.clippingMask.make", &json!({"ids": [rect.0, clip]})).unwrap()["id"].as_u64().unwrap();
        let doc = Document::clone(&s.doc().unwrap().doc);
        let masked = doc.node(NodeId(mask)).unwrap();
        let region = |n: &Node| craft_geom::Shape::bounding_box(&effects::clip_outline(n).unwrap().0);
        let want = region(masked);
        let mut covered = masked.clone();
        expand_see_through(&doc, &mut None, &mut covered);
        let plain = Scratch::new(doc.clone(), Default::default()).plain(masked);
        let got = [covered, plain].map(|art| {
            art.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Text(_)), "outlined"));
            region(&art)
        });
        let near = |r: &Rect| [r.x0 - want.x0, r.y0 - want.y0, r.x1 - want.x1, r.y1 - want.y1].iter().all(|d| d.abs() < 0.01);
        assert!(got.iter().all(near), "nested {nested}: coverage and plain art {got:?}, clipped to {want:?}");
    }
}

/// Raster coverage and plain art of a clip group that type clips look as the group does, with
/// and without a fill and stroke of the group's own.
#[test]
fn flatten_coverage_keeps_the_letters_and_paint_of_clipping_type() {
    use crate::tests_typeclip::{TypeClip, outlined, paint_group, picture, same_look, type_clips};

    let _fonts = crate::adding_fonts();
    let mut wrong = vec![];
    let clips = type_clips().into_iter().flat_map(|c| {
        let doc = Document::clone(&c.session.doc().unwrap().doc);
        let mut own = doc.clone();
        paint_group(&mut own, c.mask);
        let painted = TypeClip { name: format!("{}, painted group", c.name), session: Session::new(), mask: c.mask };
        [(c, doc), (painted, own)]
    });
    for (TypeClip { name, mask, .. }, doc) in clips {
        let masked = doc.node(mask).unwrap();
        let before = picture(&isolated_doc(&doc, vec![masked.clone()]));
        let mut covered = masked.clone();
        expand_see_through(&doc, &mut None, &mut covered);
        let plain = Scratch::new(doc.clone(), Default::default()).plain(masked);
        for (what, art) in [("coverage", covered), ("plain art", plain)] {
            assert!(outlined(&art), "{name}: {what}");
            wrong.extend(same_look(&format!("{name}, {what}"), &before, &picture(&isolated_doc(&doc, vec![art]))).err());
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A clip group that is itself the clipping path clips by its type's letters, not by what the
/// type paints.
#[test]
fn flatten_coverage_keeps_the_region_of_a_clip_group_that_clips() {
    use crate::tests_typeclip::{TypeClip, outlined, picture, same_look, type_clips};

    let _fonts = crate::adding_fonts();
    let mut wrong = vec![];
    for TypeClip { name, session: s, mask, .. } in type_clips() {
        let mut doc = Document::clone(&s.doc().unwrap().doc);
        let art = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(400.0, 250.0, 700.0, 500.0)),
            vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let mut outer = Node::group(doc.alloc_id(), vec![Arc::new(doc.node(mask).unwrap().clone()), Arc::new(art)]);
        outer.set_clips(true);
        let before = picture(&isolated_doc(&doc, vec![outer.clone()]));
        let mut covered = outer.clone();
        expand_see_through(&doc, &mut None, &mut covered);
        let plain = Scratch::new(doc.clone(), Default::default()).plain(&outer);
        let id = outer.id;
        doc = isolated_doc(&doc, vec![outer]);
        let o = FlattenOptions { text_to_outlines: true, ..FlattenOptions::default() };
        let p = plan(&doc, &[id], &o, true, None).unwrap();
        apply(&mut doc, &mut vectorcraft_doc::Selection::default(), p, &o, &mut HashSet::new(), &mut Applied::default()).unwrap();
        let kept = doc.node(id).unwrap().clone();
        for (what, art) in [("coverage", covered), ("plain art", plain), ("kept art", kept)] {
            assert!(outlined(&art.children().unwrap()[0].children().unwrap()[0]), "{name}: {what}");
            wrong.extend(same_look(&format!("{name}, {what}"), &before, &picture(&isolated_doc(&doc, vec![art]))).err());
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// See-through brush art covers its area fully in an image without alpha, and counts as covered
/// where hard edges keep or drop whole pixels: on a plain stroke, and on one in an envelope that
/// is drawn by itself, by a symbol, by a pattern tile or by a placed document.
#[test]
fn flatten_coverage_normalizes_see_through_brush_art() {
    use crate::tests_links::{Folder, session, write};
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
    use vectorcraft_doc::live::EnvelopeKind;

    let dir = Folder::new("flatten-coverage-brush-art");
    let region = Rect::new(0.0, 0.0, 100.0, 50.0);
    let plain = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    for holder in ["stroke", "envelope", "symbol", "pattern", "placed document"] {
        let mut doc = Document::new(region.width(), region.height());
        let mut tip = Node::path(doc.alloc_id(), shapes::rectangle(region), plain.clone());
        tip.opacity = 0.4;
        let kind = BrushKind::Art(ArtBrush { art: tip, colorization: Colorization::None, ..Default::default() });
        vectorcraft_brush::store(&mut doc, &[Brush { name: "Pale".into(), kind }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Pale".into());
        let mut art = Node::path(doc.alloc_id(), shapes::line((0.0, 20.0).into(), (100.0, 30.0).into()), look);
        if holder != "stroke" {
            let kind = EnvelopeKind::Warp { style: "arch".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
            let envelope = NodeKind::Envelope {
                content: vec![Arc::new(art)],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::default(),
            };
            art = Node::new(doc.alloc_id(), envelope);
        }
        if holder == "symbol" {
            doc.symbols.push(Symbol { name: "Line".into(), art: Arc::new(art), dynamic: false });
            art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Default::default() });
        } else if holder == "pattern" {
            let mut tile = PatternDef::new("Tile", vec![Arc::new(art)]);
            tile.tile = region;
            doc.patterns.push(tile);
            let paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
            art = Node::path(doc.alloc_id(), shapes::rectangle(region), Appearance::basic(paint, Paint::None, 0.0));
        } else if holder == "placed document" {
            let path = dir.file("line.vectorcraft");
            doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
            write(&path, &vectorcraft_format::save_file(&doc));
            let mut s = session();
            let placed = s.execute("file.place", &json!({"path": path, "at": [50, 25]})).unwrap();
            doc = s.doc().unwrap().doc.with_placed_art().into_owned();
            art = doc.node(NodeId(placed["ids"][0].as_u64().unwrap())).unwrap().clone();
        }
        // In the brush art, clear of the 1 pt line that the stroke draws without its brush.
        let pixel = |options: &FlattenOptions| coverage_png(&doc, std::slice::from_ref(&art), region, options).get_pixel(51, 13).0;
        let flat = pixel(&FlattenOptions { preserve_alpha: false, anti_alias: true, ..Default::default() });
        assert!(flat[3] == 255 && flat[0].abs_diff(153) <= 2, "{holder}: the brush art flattens opaque over white, got {flat:?}");
        let kept = pixel(&FlattenOptions { preserve_alpha: true, anti_alias: false, ..Default::default() });
        assert!(kept[3].abs_diff(102) <= 2 && kept[0] <= 2, "{holder}: hard edges keep the alpha of the brush art, got {kept:?}");
    }
}

/// Check that a stroke with a scatter brush covers as much when `tip`, given the opacity of its
/// art, makes art at 40% as when it makes opaque art, in an image without alpha. The document can
/// hold more art, which is drawn with the stroke.
fn assert_brush_art_covers_fully(case: &str, tip: &dyn Fn(f32) -> (Document, Node, Vec<Node>)) {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let cover = |opacity| {
        let (mut doc, art, mut drawn) = tip(opacity);
        vectorcraft_brush::store(&mut doc, &[Brush { name: "Tip".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Tip".into());
        drawn.push(Node::path(doc.alloc_id(), shapes::line((50.0, 50.0).into(), (150.0, 50.0).into()), look));
        let doc = crate::cmd::links::with_brush_art(&doc).with_placed_art().into_owned();
        flatten_coverage_png(&doc, &drawn, Rect::new(0.0, 0.0, 200.0, 100.0))
    };
    let (pale, opaque) = (cover(0.4), cover(1.0));
    // More than the 1 pt line that the stroke draws without its brush.
    let covered = opaque.pixels().filter(|p| p.0[3] == 255).count();
    assert!(covered > 1000, "{case}: the brush paints its art, {covered} pixels covered");
    let differs = pale.enumerate_pixels().find(|(x, y, p)| p.0[3].abs_diff(opaque.get_pixel(*x, *y).0[3]) > 2);
    assert_eq!(differs, None, "{case}: the see-through brush art covers its area fully");
}

/// The opacity of the art in a document placed in brush art leaves the coverage.
#[test]
fn flatten_coverage_normalizes_documents_placed_in_brush_art() {
    use crate::tests_links::{Folder, place, session, write};

    let dir = Folder::new("flatten-coverage-brush-placed");
    assert_brush_art_covers_fully("placed document", &|opacity| {
        let path = dir.file(&format!("tip-{opacity}.vectorcraft"));
        let mut file = Document::new(40.0, 40.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut art = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
        art.opacity = opacity;
        file.insert(Some(file.layers[0].id), 0, art).unwrap();
        write(&path, &vectorcraft_format::save_file(&file));
        let mut s = session();
        let id = place(&mut s, &path);
        let doc = s.doc().unwrap().doc.as_ref().clone();
        let tip = doc.node(id).unwrap().clone();
        (doc, tip, vec![])
    });
}

/// Flatten without preserving alpha and decode the padded raster.
fn flatten_coverage_png(doc: &Document, art: &[Node], region: Rect) -> image::RgbaImage {
    let options = FlattenOptions { preserve_alpha: false, anti_alias: true, ..Default::default() };
    coverage_png(doc, art, region, &options)
}

/// Decode the padded raster of the art flattened with the given options.
fn coverage_png(doc: &Document, art: &[Node], region: Rect, options: &FlattenOptions) -> image::RgbaImage {
    let raster = render_raster(doc, art, region, 72.0, None, options).unwrap();
    image::load_from_memory_with_format(&raster.blob.bytes, image::ImageFormat::Png).unwrap().to_rgba8()
}

/// Coverage renders live placed effects in file coordinates under uneven scales and turns.
#[test]
fn coverage_preserves_placed_effect_axes() {
    use crate::tests_links::{Folder, place, session, write};
    use vectorcraft_doc::Effect;

    fn transform_effect(n: &Node) -> Option<&Effect> {
        n.appearance
            .effects
            .iter()
            .find(|e| e.id == "distort.transform" && e.visible)
            .or_else(|| n.children()?.iter().find_map(|c| transform_effect(c)))
    }

    let dir = Folder::new("flatten-placed-transform-effect");
    for symbol in [false, true] {
        let path = dir.file(&format!("source-{symbol}.vectorcraft"));
        let mut source = Document::new(100.0, 50.0);
        let mut art = Node::path(
            source.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        art.opacity = 0.5;
        art.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        if symbol {
            source.symbols.push(vectorcraft_doc::Symbol { name: "Moved".into(), art: Arc::new(art), dynamic: false });
            art = Node::new(source.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Default::default() });
        }
        source.insert(Some(source.layers[0].id), 0, art).unwrap();
        write(&path, &vectorcraft_format::save_file(&source));
        for (cmd, params, fallback) in [
            ("object.scale", json!({"sx": 100, "sy": 400}), true),
            ("object.rotate", json!({"angle": 90}), true),
            ("object.scale", json!({"sx": 200, "sy": 200}), false),
        ] {
            let mut s = session();
            let id = place(&mut s, &path);
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute(cmd, &params).unwrap();
            let d = s.doc().unwrap().doc.with_placed_art().into_owned();
            let n = d.node(id).unwrap();
            let (coverage, normalize_while_rendering) = coverage_document(&d, std::slice::from_ref(n));
            assert_eq!(normalize_while_rendering, fallback, "symbol {symbol}, {cmd} {params}");
            if !fallback {
                let move_h = transform_effect(&coverage.layers[0]).unwrap().params["moveH"].as_f64().unwrap();
                assert!((move_h - 10.0).abs() < 1e-6, "symbol {symbol}: moveH {move_h}");
            }
        }
    }
}

/// A Tints brush tints a color linked to a swatch in the swatch's own color model and an unlinked
/// one in RGB. The opacity mask on a placed document covers what the canvas shows when the placed
/// file defines a swatch of the same name differently.
#[test]
fn coverage_keeps_the_tints_of_a_placed_documents_own_opacity_mask() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
    use vectorcraft_color::Swatch;
    use vectorcraft_doc::OpacityMask;

    use crate::tests_links::{Folder, place, session, write};

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-coverage-mask-tints");
    let path = dir.file("source.vectorcraft");
    let ink = |color| Swatch { name: "Ink".into(), paint: Paint::solid(color), global: true, spot: true };
    let solid =
        |d: &mut Document, r: Rect, color| Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    let mut source = Document::new(100.0, 50.0);
    source.swatches.push(ink(Color::BLACK));
    let art = solid(&mut source, Rect::new(0.0, 0.0, 100.0, 50.0), Color::BLACK);
    source.insert(Some(source.layers[0].id), 0, art).unwrap();
    write(&path, &vectorcraft_format::save_file(&source));

    let mut s = session();
    let id = place(&mut s, &path);
    let mut host = s.doc().unwrap().doc.as_ref().clone();
    let lab = Color::lab(50.0, 75.0, 60.0);
    host.swatches.push(ink(lab));
    let half = solid(&mut host, Rect::new(0.0, -25.0, 100.0, 25.0), Color::rgb(0.5, 0.5, 0.5));
    let kind = BrushKind::Art(ArtBrush { art: half, colorization: Colorization::Tints, ..Default::default() });
    vectorcraft_brush::store(&mut host, &[Brush { name: "Half".into(), kind }]);
    let mut look = Appearance::basic(Paint::None, Paint::Solid { color: lab, swatch: Some("Ink".into()), tint: 1.0 }, 1.0);
    look.stroke_mut().unwrap().brush = Some("Half".into());
    // The 100 by 50 page is centered on (200, 150).
    let line = shapes::line(craft_geom::Point::new(150.0, 150.0), craft_geom::Point::new(250.0, 150.0));
    let mask = Node::path(host.alloc_id(), line, look);
    host.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));

    let d = host.with_placed_art().into_owned();
    let n = d.node(id).unwrap().clone();
    let (coverage, normalize_while_rendering) = coverage_document(&d, std::slice::from_ref(&n));
    assert!(!normalize_while_rendering, "coverage draws the placed document's prepared art");
    let mut renderer = vectorcraft_render::Renderer::new();
    let mut alpha = |d: &Document| renderer.render_region(d, Rect::new(140.0, 110.0, 260.0, 190.0), 1.0, false).pixel(60, 40)[3];
    let want = alpha(&isolated_doc(&d, vec![n]));
    assert!((1..255).contains(&want), "the mask shows part of the art: {want}");
    // The art is opaque, so its coverage is the mask's value.
    let got = alpha(&coverage);
    assert!(got.abs_diff(want) <= 1, "coverage {got}, drawn {want}");
}

#[test]
fn flatten_coverage_defers_placed_effects_until_paint_is_opaque() {
    use crate::tests_links::{Folder, session, write};

    let dir = Folder::new("flatten-coverage-effect-order");
    let path = dir.file("source.vectorcraft");
    let mut source = Document::new(20.0, 20.0);
    let mut shape = Node::path(
        source.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0),
    );
    shape.appearance.fill_mut().unwrap().opacity = 0.25;
    shape.appearance.stroke_mut().unwrap().opacity = 0.25;
    shape.appearance.effects.push(vectorcraft_doc::Effect {
        id: "threeD.extrude".into(),
        params: json!({"render": {"mode": "rendered", "quality": "low"}}),
        visible: true,
    });
    source.insert(Some(source.layers[0].id), 0, shape).unwrap();
    write(&path, &vectorcraft_format::save_file(&source));
    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": path, "at": [10, 10]})).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let doc = s.doc().unwrap().doc.with_placed_art().into_owned();
    let mut actual = doc.node(id).unwrap().clone();
    let mut expected = vectorcraft_doc::live::expanded_group(&actual, None);
    opaque(&mut expected);
    expand_see_through(&doc, &mut None, &mut actual);
    opaque(&mut actual);
    let region = Rect::new(-30.0, -30.0, 70.0, 70.0);
    let mut renderer = vectorcraft_render::Renderer::new();
    let want = renderer.render_region(&isolated_doc(&doc, vec![expected]), region, 1.0, false);
    let got = renderer.render_region(&isolated_doc(&doc, vec![actual]), region, 1.0, false);
    assert!(want.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0), "the effect paints visible art");
    assert!(got.pixels == want.pixels, "coverage evaluates the effect with opaque source paint");
}

#[test]
fn flatten_coverage_keeps_placed_knockout_and_soft_effects() {
    use crate::tests_links::{Folder, session, write};

    let dir = Folder::new("flatten-coverage-knockout");
    let path = dir.file("source.vectorcraft");
    let mut source = Document::new(20.0, 20.0);
    let mut shape = Node::path(
        source.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    shape.opacity = 0.25;
    shape.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
    source.insert(Some(source.layers[0].id), 0, shape).unwrap();
    write(&path, &vectorcraft_format::save_file(&source));
    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": path, "at": [10, 10]})).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let doc = s.doc().unwrap().doc.with_placed_art().into_owned();
    // The art of a placement never knocks itself out.
    for (set, knockout) in [(Knockout::On, Knockout::Off), (Knockout::Neutral, Knockout::Neutral), (Knockout::Off, Knockout::Off)] {
        let mut n = doc.node(id).unwrap().clone();
        n.knockout = set;
        let mut scratch = None;
        expand_see_through(&doc, &mut scratch, &mut n);
        assert!(n.is_container(), "translucent source art is exposed");
        assert_eq!(n.knockout, knockout, "coverage keeps the placement's compositing boundary");
        opaque(&mut n);
        let image = vectorcraft_render::Renderer::new().render_region(&isolated_doc(&doc, vec![n]), Rect::new(-5.0, -5.0, 25.0, 25.0), 1.0, false);
        assert_eq!(image.pixel(15, 15)[3], 255, "the source interior is opaque");
        assert!((1..255).contains(&image.pixel(5, 15)[3]), "soft edges remain partial");
    }
}

#[test]
fn a_flattened_sublayer_gives_its_ruler_guides_to_its_layer() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let sub = NodeId(s.execute("layer.newSublayer", &json!({"parent": layer.0})).unwrap()["id"].as_u64().unwrap());
    s.execute("layer.setCurrent", &json!({"id": sub.0})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("transparency.set", &json!({"ids": [r], "opacity": 50})).unwrap();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let g = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 5.0, angle: 0.0, artboard: None });
    let g = d.insert(Some(sub), usize::MAX, g).unwrap();
    let flat = flatten_document(&s.doc().unwrap().doc, &FlattenOptions::default()).unwrap().unwrap();
    assert!(flat.node(sub).is_none(), "the sublayer became flat art");
    assert!(flat.node(g).is_some_and(Node::is_ruler_guide), "its guide is kept");
    assert_eq!(flat.parent_of(g), Some(layer));
    assert_eq!(flat.children(Some(layer)).and_then(|c| c.last()).map(|c| c.id), Some(g));
}

/// The guides of a sublayer and of its sublayers are gathered in paint order with the layer
/// that holds it, looking at the sublayer and each child of it and of its sublayers once.
/// Other roots give none.
#[test]
fn held_guides_look_at_each_node_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let sublayer =
        |s: &mut Session, parent: NodeId| NodeId(s.execute("layer.newSublayer", &json!({"parent": parent.0})).unwrap()["id"].as_u64().unwrap());
    let rect = |s: &mut Session, on: NodeId| {
        s.execute("layer.setCurrent", &json!({"id": on.0})).unwrap();
        NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap())
    };
    let sub = sublayer(&mut s, layer);
    let deep = sublayer(&mut s, sub);
    let empty = sublayer(&mut s, layer);
    let (a, b, c) = (rect(&mut s, sub), rect(&mut s, deep), rect(&mut s, empty));
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut guide = |on: NodeId, pos: f64| {
        let g = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos, angle: 0.0, artboard: None });
        d.insert(Some(on), usize::MAX, g).unwrap()
    };
    let (g1, g2, g3) = (guide(sub, 1.0), guide(deep, 2.0), guide(sub, 3.0));
    let doc = &s.doc().unwrap().doc;
    let ids = |n: &Node| {
        let mut v = vec![];
        n.walk(&mut |c| v.push(c.id));
        v
    };
    assert_eq!(ids(doc.node(sub).unwrap()), vec![sub, deep, b, g2, a, g1, g3]);
    let run = |roots: &[NodeId]| {
        GUIDES_SEEN.with(|v| v.borrow_mut().clear());
        let got: Vec<_> = held_guides(doc, roots.iter().copied()).into_iter().map(|(p, g)| (p, g.id)).collect();
        (got, GUIDES_SEEN.with(|v| v.take()))
    };
    // Every node of the sublayer is looked at once, and the guides keep their paint order.
    assert_eq!(run(&[sub]), (vec![(layer, g2), (layer, g1), (layer, g3)], vec![sub, deep, b, g2, a, g1, g3]));
    // A sublayer that holds none gives none; a path holds none; a missing root and a top-level
    // layer, which has no parent, are skipped.
    assert_eq!(run(&[empty]), (vec![], vec![empty, c]));
    assert_eq!(run(&[a]), (vec![], vec![a]));
    assert_eq!(run(&[NodeId(u64::MAX), layer]), (vec![], vec![]));
    // A deeper sublayer gives its guides to the sublayer that holds it.
    assert_eq!(run(&[deep, deep]).0, vec![(sub, g2), (sub, g2)]);
}

/// The objects [`kept_session`] makes.
struct KeptArt {
    /// Each group with its stroked rectangle (its fill overprints) and its stroked type.
    groups: Vec<(NodeId, NodeId, NodeId)>,
    /// A stroked rectangle and stroked type with an overprint, on their own.
    rect: NodeId,
    text: NodeId,
    /// A stroked compound path and its pieces.
    compound: NodeId,
    pieces: Vec<NodeId>,
    /// A group holding an unstroked rectangle and a hidden stroked rectangle.
    hidden_group: NodeId,
    hidden: NodeId,
    /// An unstroked rectangle.
    plain: NodeId,
}

#[test]
fn flatten_overlapping_repeat_sources_across_parents_and_preview() {
    let _lock = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = || {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let text = s.execute("text.create", &json!({"x": 40, "y": 90, "text": "Hi", "size": 48})).unwrap()["id"].as_u64().unwrap();
        s.edit("Translucent type", |d, _| {
            d.node_mut(NodeId(text)).unwrap().opacity = 0.5;
            Ok(())
        })
        .unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let repeat = s.execute("object.repeat.grid", &json!({"rows": 1, "cols": 2, "hSpacing": -24})).unwrap()["id"].as_u64().unwrap();
        (s, repeat, text)
    };
    let (mut reference, repeat, _) = fixture();
    reference.execute("object.repeat.expand", &json!({"ids": [repeat]})).unwrap();
    let mut copies = vec![];
    reference.doc().unwrap().doc.node(NodeId(repeat)).unwrap().walk(&mut |n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            copies.push(n.id.0);
        }
    });
    assert_eq!(copies.len(), 2);
    let mut independent = reference.doc().unwrap().doc.as_ref().clone();
    let root_ids: Vec<_> = copies.iter().copied().map(NodeId).collect();
    let parents: Vec<_> = root_ids
        .iter()
        .map(|id| {
            let ancestors = independent.ancestry(*id).unwrap();
            ancestors[ancestors.len() - 2]
        })
        .collect();
    assert_ne!(parents[0], parents[1]);
    let empty_group = Node::group(independent.alloc_id(), vec![]);
    independent.insert(Some(parents[0]), 1, empty_group).unwrap();
    assert_eq!(
        split_placed_source_groups(&independent, &root_ids, &[None, None], &[false, false], vec![vec![0, 1]], &[]).unwrap(),
        vec![(vec![0, 1], false)]
    );
    for parent in parents {
        independent.node_mut(parent).unwrap().opacity = 0.5;
    }
    assert_eq!(
        split_placed_source_groups(&independent, &root_ids, &[None, None], &[false, false], vec![vec![0, 1]], &[]).unwrap(),
        vec![(vec![0], false), (vec![1], false)]
    );
    let params = json!({"ids": copies, "textToOutlines": true, "highlight": "outlinedText"});
    let expected_preview = reference.execute("flattener.preview", &params).unwrap();
    reference.execute("object.flattenTransparency", &json!({"ids": copies, "textToOutlines": true})).unwrap();
    let (mut actual, _, text) = fixture();
    let before = actual.doc().unwrap().doc.clone();
    let params = json!({"ids": [text], "textToOutlines": true, "highlight": "outlinedText"});
    let preview = actual.execute("flattener.preview", &params).unwrap();
    assert_eq!(preview["counts"], expected_preview["counts"]);
    let regions = preview["regions"].as_array().unwrap();
    let expected_regions = expected_preview["regions"].as_array().unwrap();
    assert_eq!(regions.len(), 2);
    assert_eq!(regions.len(), expected_regions.len());
    for (region, expected) in regions.iter().zip(expected_regions) {
        assert_eq!(region["bounds"], expected["bounds"]);
        assert!(region.get("id").is_none());
    }
    assert_eq!(actual.doc().unwrap().doc, before);
    actual.execute("object.flattenTransparency", &json!({"ids": [text], "textToOutlines": true})).unwrap();
    let region = Rect::new(0., 0., 300., 200.);
    let mut renderer = vectorcraft_render::Renderer::new();
    let expected = renderer.render_region(&reference.doc().unwrap().doc, region, 1., false);
    let got = renderer.render_region(&actual.doc().unwrap().doc, region, 1., false);
    assert_eq!(got.pixels, expected.pixels);
}

/// A document without transparency: `n` groups, then the other objects of [`KeptArt`].
fn kept_session(n: usize) -> (Session, KeptArt) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = |v: serde_json::Value| NodeId(v["id"].as_u64().unwrap());
    let rect = |s: &mut Session, x: f64| id(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap());
    let text = |s: &mut Session, x: f64| {
        let t = id(s.execute("text.create", &json!({"x": x, "y": 80, "text": "Hi", "size": 24})).unwrap());
        s.execute("paint.setStroke", &json!({"color": "#000000", "ids": [t.0]})).unwrap();
        t
    };
    let select = |s: &mut Session, ids: &[NodeId]| {
        s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    };
    let overprint = |s: &mut Session, on: NodeId| {
        s.execute("attributes.set", &json!({"ids": [on.0], "overprintFill": true})).unwrap();
    };
    let unstroked = |s: &mut Session, on: NodeId| {
        s.execute("paint.setStroke", &json!({"none": true, "ids": [on.0]})).unwrap();
    };
    let mut groups = vec![];
    for i in 0..n {
        let x = (i % 10) as f64 * 30.0;
        let (r, t) = (rect(&mut s, x), text(&mut s, x));
        overprint(&mut s, r);
        select(&mut s, &[r, t]);
        groups.push((id(s.execute("object.group", &json!({})).unwrap()), r, t));
    }
    let (r, t) = (rect(&mut s, 0.0), text(&mut s, 100.0));
    overprint(&mut s, t);
    let (a, b) = (rect(&mut s, 200.0), rect(&mut s, 210.0));
    select(&mut s, &[a, b]);
    let compound = id(s.execute("object.compoundPath.make", &json!({})).unwrap());
    s.execute("paint.setStroke", &json!({"color": "#000000", "ids": [compound.0]})).unwrap();
    let pieces = s.doc().unwrap().doc.node(compound).unwrap().children().unwrap().iter().map(|c| c.id).collect();
    let (shown, hidden) = (rect(&mut s, 300.0), rect(&mut s, 310.0));
    unstroked(&mut s, shown);
    select(&mut s, &[shown, hidden]);
    let hidden_group = id(s.execute("object.group", &json!({})).unwrap());
    s.execute("object.hide", &json!({"ids": [hidden.0]})).unwrap();
    let plain = rect(&mut s, 350.0);
    unstroked(&mut s, plain);
    (s, KeptArt { groups, rect: r, text: t, compound, pieces, hidden_group, hidden, plain })
}

/// Every option on: type and strokes outlined, overprints dropped.
fn outlining() -> FlattenOptions {
    FlattenOptions { text_to_outlines: true, strokes_to_outlines: true, preserve_overprints: false, ..FlattenOptions::default() }
}

/// The top-level objects of `d`'s first layer, in paint order.
fn top_level(d: &Document) -> Vec<NodeId> {
    d.layers[0].children().unwrap().iter().map(|c| c.id).collect()
}

fn sorted(mut ids: Vec<NodeId>) -> Vec<NodeId> {
    ids.sort();
    ids
}

/// The nodes [`Kept::of`] looked at while `f` ran, sorted.
fn kept_seen_by(f: impl FnOnce()) -> Vec<NodeId> {
    KEPT_SEEN.with(|v| v.borrow_mut().clear());
    f();
    sorted(KEPT_SEEN.with(|v| v.take()))
}

/// The Flattener Preview, `object.flattenTransparency` and flattening a whole document each look
/// at every node of the objects without transparency once, with type and strokes outlined and
/// overprints dropped, an object they leave as it is included.
#[test]
fn kept_objects_are_looked_at_once() {
    let (mut s, _) = kept_session(100);
    let o = outlining();
    let doc = s.doc().unwrap().doc.clone();
    let roots = top_level(&doc);
    let mut nodes = vec![];
    for r in &roots {
        doc.node(*r).unwrap().walk(&mut |c| nodes.push(c.id));
    }
    nodes.sort();
    assert_eq!(nodes.len(), 309);
    let preview = kept_seen_by(|| drop(report(&doc, &roots, &o).unwrap()));
    assert!(preview == nodes, "the preview looked at {} nodes of {}", preview.len(), nodes.len());
    let whole = kept_seen_by(|| drop(flatten_document(&doc, &o).unwrap().unwrap()));
    assert!(whole == nodes, "flattening the document looked at {} nodes of {}", whole.len(), nodes.len());
    let ids: Vec<u64> = roots.iter().map(|r| r.0).collect();
    let command = kept_seen_by(|| {
        s.execute("object.flattenTransparency", &json!({"ids": ids, "textToOutlines": true, "strokesToOutlines": true, "preserveOverprints": false}))
            .unwrap();
    });
    assert!(command == nodes, "object.flattenTransparency looked at {} nodes of {}", command.len(), nodes.len());
}

/// [`apply`]'s outlining of `kept` (objects of `d` without transparency) with `o`, done as a
/// walk of each object for each option: → the ids standing for them, in paint order.
fn outlined_walk_by_walk(d: &mut Document, kept: &[NodeId], o: &FlattenOptions) -> Vec<NodeId> {
    let brushes = if o.strokes_to_outlines { vectorcraft_brush::library(d) } else { vec![] };
    let mut ids = vec![];
    for &root in kept {
        let mut id = root;
        if o.text_to_outlines {
            let mut texts = vec![];
            d.node(id).unwrap().walk(&mut |c| {
                if matches!(c.kind, NodeKind::Text(_)) {
                    texts.push(c.clone());
                }
            });
            for t in texts {
                let Some(out) = outline_text_in_place(d, t.id, &mut LiveClipWork::default(), &|_| false, &|_| {}).unwrap() else { continue };
                if d.node(root).is_none() {
                    id = out.id;
                }
            }
        }
        if o.strokes_to_outlines {
            id = crate::cmd::pathops::outline_strokes_under(d, &brushes, id, &Default::default(), &mut |_, _| false).unwrap().0;
        }
        if !o.preserve_overprints {
            drop_overprints(d.node_mut(id).unwrap());
        }
        ids.push(id);
    }
    ids.sort_by_key(|id| d.index_path(*id));
    ids
}

/// With each mix of the text, stroke and overprint options, the objects without transparency
/// end as a walk of each of them for each option leaves them: the same art, ids and selection.
#[test]
fn kept_objects_change_as_a_walk_per_option_changes_them() {
    let (s, _) = kept_session(3);
    let doc = Document::clone(&s.doc().unwrap().doc);
    let roots = top_level(&doc);
    for bits in 0..8u8 {
        let o = FlattenOptions {
            text_to_outlines: bits & 1 != 0,
            strokes_to_outlines: bits & 2 != 0,
            preserve_overprints: bits & 4 != 0,
            ..FlattenOptions::default()
        };
        let p = plan(&doc, &roots, &o, true, None).unwrap();
        assert!(p.flat.is_empty(), "{o:?}");
        // In the order the plan's groups come in.
        let kept = p.kept.clone();
        assert_eq!(sorted(kept.clone()), sorted(roots.clone()), "{o:?}");
        let mut once = doc.clone();
        let mut sel = vectorcraft_doc::Selection::default();
        let (ids, ..) = apply(&mut once, &mut sel, p, &o, &mut HashSet::new(), &mut Applied::default()).unwrap();
        let mut walked = doc.clone();
        let want = outlined_walk_by_walk(&mut walked, &kept, &o);
        assert_eq!(ids, want, "{o:?}");
        assert!(once == walked, "{o:?}");
        assert_eq!(once == doc, bits == 4, "{o:?}: only with every option off does nothing change");
    }
}

/// The Flattener Preview lists the kept objects the options change, and of those the type and
/// the stroked paths that show and are not pieces of a compound path.
#[test]
fn the_preview_lists_what_the_options_change_in_kept_objects() {
    let (s, a) = kept_session(2);
    let doc = &s.doc().unwrap().doc;
    let roots = top_level(doc);
    let r = report(doc, &roots, &outlining()).unwrap();
    let (g, rects, texts): (Vec<_>, Vec<_>, Vec<_>) =
        (a.groups.iter().map(|g| g.0).collect(), a.groups.iter().map(|g| g.1).collect(), a.groups.iter().map(|g| g.2).collect());
    assert_eq!(r.affected, [g.clone(), vec![a.rect, a.text, a.compound, a.hidden_group]].concat());
    // Both lists come in the order the plan's groups do.
    assert_eq!(sorted(r.text.clone()), sorted([texts, vec![a.text]].concat()));
    assert_eq!(sorted(r.strokes.clone()), sorted([rects, vec![a.rect, a.compound]].concat()));
    assert!(!r.strokes.contains(&a.hidden) && !r.strokes.iter().any(|id| a.pieces.contains(id)) && !r.affected.contains(&a.plain));
    // Dropping overprints alone changes the objects that overprint.
    let o = FlattenOptions { preserve_overprints: false, ..FlattenOptions::default() };
    let r = report(doc, &roots, &o).unwrap();
    assert_eq!((r.affected, r.text, r.strokes), ([g, vec![a.text]].concat(), vec![], vec![]));
    // With every option off, nothing.
    assert!(report(doc, &roots, &FlattenOptions::default()).unwrap().affected.is_empty());
}

/// In a file without transparency with Clip Complex Regions on, art under a group's opaque
/// image within one of its pixels joins the group, also where a long image is made at a lower
/// resolution and its pixels are wider than at the preset's.
#[test]
fn art_under_the_edge_of_a_long_opaque_image_joins_its_group() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 31000, "height": 100})).unwrap();
    let rect = |s: &mut Session, x: f64, w: f64| {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": w, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setStroke", &json!({"none": true, "ids": [id]})).unwrap();
        NodeId(id)
    };
    // 0.5 pt left of A: wider than a pixel at 300 ppi, narrower than one of a 30,000 pt image.
    let d = rect(&mut s, 40.0, 19.5);
    let a = rect(&mut s, 60.0, 40.0);
    let t = rect(&mut s, 95.0, 30_000.0);
    s.execute("transparency.set", &json!({"ids": [t.0], "opacity": 50})).unwrap();
    let o = FlattenOptions { no_transparency: Some(Default::default()), clip_complex_regions: true, ..FlattenOptions::default() };
    let doc = &s.doc().unwrap().doc;
    let long = plan(doc, &[d, a, t], &o, false, None).unwrap();
    assert!(long.kept.is_empty(), "{:?}", long.kept);
    assert_eq!(long.flat.iter().map(|f| f.roots.clone()).collect::<Vec<_>>(), vec![vec![d, a, t]]);
    // Short, the image has 300 ppi pixels: D stays.
    let short = rect(&mut s, 95.0, 40.0);
    s.execute("transparency.set", &json!({"ids": [short.0], "opacity": 50})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(plan(doc, &[d, a, short], &o, false, None).unwrap().kept, vec![d]);
    // 100,000 pt long, its pixels are over 3 pt wide: art 3 pt away, whose reach doesn't touch
    // A's, joins too.
    let far = rect(&mut s, 40.0, 17.0);
    let longer = rect(&mut s, 95.0, 100_000.0);
    s.execute("transparency.set", &json!({"ids": [longer.0], "opacity": 50})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let p = plan(doc, &[far, a, longer], &o, false, None).unwrap();
    assert!(p.kept.is_empty(), "{:?}", p.kept);
    assert_eq!(p.flat.iter().map(|f| f.roots.clone()).collect::<Vec<_>>(), vec![vec![far, a, longer]]);
}

/// The opaque image that a CMYK document prints with covers what is under the edges of its art,
/// so art under them joins its group. An image with its own transparency, in an RGB document or
/// with Preserve Alpha, leaves that art as it is.
#[test]
fn art_under_the_edge_of_an_image_for_print_joins_its_group() {
    for (mode, preserve_alpha, joins) in [("cmyk", false, true), ("cmyk", true, false), ("rgb", false, false)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": mode})).unwrap();
        let mut rect = |x: f64, y: f64, w: f64| {
            let params = json!({"x": x, "y": y, "width": w, "height": 40});
            let id = s.execute("shape.rectangle", &params).unwrap()["id"].as_u64().unwrap();
            s.execute("paint.setStroke", &json!({"none": true, "ids": [id]})).unwrap();
            NodeId(id)
        };
        // A lies over a corner of D, and the see-through T over the far side of A alone.
        let (d, a, t) = (rect(40.0, 80.0, 25.0), rect(60.0, 50.0, 45.0), rect(100.0, 50.0, 40.0));
        s.execute("transparency.set", &json!({"ids": [t.0], "opacity": 50})).unwrap();
        let o = FlattenOptions { ink_images: true, preserve_alpha, ..Default::default() };
        let p = plan(&s.doc().unwrap().doc, &[d, a, t], &o, false, None).unwrap();
        let flat: Vec<Vec<NodeId>> = p.flat.iter().map(|f| f.roots.clone()).collect();
        let want = if joins { (vec![], vec![vec![d, a, t]]) } else { (vec![d], vec![vec![a, t]]) };
        assert_eq!((p.kept, flat), want, "{mode}, alpha {preserve_alpha}");
    }
}
