//! Brushed strokes in the art a version 7 file writes: that of live objects, pattern tiles and
//! placed files. [`write`] compares the page each file prints with the canvas.

use vectorcraft_color::BlendMode;
use vectorcraft_doc::live::EnvelopeKind;
use vectorcraft_doc::pattern::{PatternDef, RepeatKind, TileType, pattern_paint};
use vectorcraft_doc::{AppearanceItem, Document, FillLayer, Node, NodeKind, RepeatSpec, StrokeLayer, Symbol};

use super::{
    Affine, Arc, DEEP_ART, HiddenObjects, LegacyAiOptions, MAX_NEST, Paint, RASTER_FX, Rect, STROKES, TILES_KNOCK_OUT, Writer, export_legacy_ai, red,
    shape, shapes, write,
};
use crate::brush_samples::{brushed, place, placed, put, with_nibs};

/// The live objects that [`live`] makes.
const LIVE: [&str; 3] = ["envelope", "blend", "repeat"];

/// An envelope that bends nothing, a blend or a repeat, by the name `kind`, whose art is outlines
/// 40 pt high with the brush `brush`.
fn live(doc: &mut Document, kind: &str, brush: &str) -> Node {
    let art = Arc::new(brushed(doc, brush, 20.0));
    let made = match kind {
        "envelope" => NodeKind::Envelope {
            content: vec![art],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 100.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        },
        "blend" => NodeKind::Blend { children: vec![art, Arc::new(brushed(doc, brush, 200.0))], spec: Box::default() },
        "repeat" => {
            let grid =
                RepeatKind::Grid { h_spacing: 40.0, v_spacing: 0.0, rows: 1, cols: 2, grid_type: TileType::Grid, flip_rows: false, flip_cols: false };
            NodeKind::Repeat(RepeatSpec { kind: grid, source: vec![art] })
        }
        other => panic!("no live object {other}"),
    };
    Node::new(doc.alloc_id(), made)
}

/// The height of the filled paths in the version 7 file of `doc`, and whether a warning says that
/// strokes are written as outlines.
fn drawn(doc: &Document) -> (f64, bool) {
    let out = write(doc);
    let mut bounds: Option<Rect> = None;
    crate::import(&out.bytes).unwrap().document.walk(|n| {
        if matches!(n.kind, NodeKind::Path { clipping: false, .. } | NodeKind::Compound { .. }) && n.appearance.fill().is_some() {
            bounds = craft_geom::union_opt(bounds, n.geometric_bounds());
        }
    });
    (bounds.expect("filled paths").height(), out.warnings.iter().any(|w| w == STROKES))
}

/// A brushed path in a live object is written as the art of its brush: 40 pt and the 12 pt nib,
/// where an outline of its 1 pt stroke is 41 pt high.
#[test]
fn brushed_paths_in_live_objects_are_written_as_their_brush_art() {
    for kind in LIVE {
        let mut doc = with_nibs(&[("Nib", 12.0)]);
        let node = live(&mut doc, kind, "Nib");
        put(&mut doc, node);
        let (height, outlined) = drawn(&doc);
        assert!((height - 52.0).abs() < 0.5 && !outlined, "{kind}: {height} high, outlined: {outlined}");
    }
}

/// The file holds the art of a live object without the raster effects on it, those on a live object in a
/// repeat included, with a warning. There is none for a hidden effect, and none for a geometry effect,
/// which reshapes the art that is written.
#[test]
fn raster_effects_in_live_objects_are_left_out_with_a_warning() {
    let effect = |id: &str, params, visible| vectorcraft_doc::Effect { id: id.into(), params, visible };
    let shadow = |visible| effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 0}), visible);
    let offset = effect("path.offsetPath", serde_json::json!({"offset": 5}), true);
    let mut doc = Document::new(300.0, 100.0);
    let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), red(), Paint::None);
    type Make = fn(Vec<Arc<Node>>) -> NodeKind;
    let kinds: [Make; 3] = [
        |content| NodeKind::Envelope {
            content,
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 100.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        },
        |children| NodeKind::Blend { children, spec: Box::default() },
        |source| NodeKind::Repeat(RepeatSpec::grid(source, 5.0, 5.0)),
    ];
    for (made, name) in kinds.into_iter().zip(LIVE) {
        for (effect, in_repeat, warned) in [
            (shadow(true), false, true),
            (shadow(false), false, false),
            (offset.clone(), false, false),
            (shadow(true), true, true),
            (shadow(false), true, false),
        ] {
            let mut doc = doc.clone();
            let mut art = square.clone();
            if !in_repeat {
                art.appearance.effects.push(effect.clone());
            }
            let mut second = art.clone();
            second.id = doc.alloc_id();
            second.transform(Affine::translate((100.0, 0.0)), vectorcraft_doc::Scaling::default());
            let mut live = Node::new(doc.alloc_id(), made(vec![Arc::new(art), Arc::new(second)]));
            if in_repeat {
                live.appearance.effects.push(effect.clone());
                live = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(live)], 5.0, 5.0)));
            }
            put(&mut doc, live);
            let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
            let what = format!("{name}, in a repeat: {in_repeat}, {effect:?}");
            assert_eq!(out.warnings.iter().any(|w| w == RASTER_FX), warned, "{what}: {:?}", out.warnings);
        }
    }
}

#[test]
fn a_lost_shadow_on_a_top_level_layer_is_warned_about_when_it_writes_art() {
    let cases = [
        (false, true, 1.0, 1.0, true),
        (false, false, 1.0, 1.0, true),
        (false, true, 0.0, 1.0, false),
        (false, false, 1.0, 0.0, false),
        (true, true, 1.0, 1.0, true),
    ];
    for (is_template, visible, opacity, art_opacity, warned) in cases {
        let mut doc = Document::new(300.0, 100.0);
        let mut square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), red(), Paint::None);
        square.opacity = art_opacity;
        put(&mut doc, square);
        let layer = Arc::make_mut(&mut doc.layers[0]);
        if let NodeKind::Layer { template, .. } = &mut layer.kind {
            *template = is_template;
        }
        layer.visible = visible;
        layer.opacity = opacity;
        layer.appearance.effects.push(super::effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 0})));
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(
            out.warnings.iter().any(|w| w == RASTER_FX),
            warned,
            "template {is_template}, {visible}, {opacity}, {art_opacity}: {:?}",
            out.warnings
        );
    }
}

#[test]
fn a_lost_shadow_on_an_area_type_frame_is_warned_about() {
    use vectorcraft_doc::{Appearance, TextKind, TextObject};

    for warned in [false, true] {
        let mut doc = Document::new(300.0, 100.0);
        let mut area = TextObject::point(craft_geom::Point::new(20.0, 20.0), "Area type", super::style(14.0, red()));
        area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 40.0)) };
        let mut frame = Appearance::basic(red(), Paint::None, 0.0);
        if warned {
            frame.effects.push(super::effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 0})));
        }
        area.type_path_paint = Some(Box::new(frame));
        let node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(area)));
        put(&mut doc, node);
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == RASTER_FX), warned, "{:?}", out.warnings);
    }
}

/// The repeat in a sublayer of a repeat loses its shadow with a warning, unless its art has no paint, so that
/// the shadow draws nothing.
#[test]
fn a_lost_shadow_in_a_sublayer_of_a_repeat_is_warned_about_only_when_it_draws() {
    for (paint, warned) in [(red(), true), (Paint::None, false)] {
        let mut doc = Document::new(300.0, 100.0);
        let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), paint, Paint::None);
        let mut inner = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(square)], 5.0, 5.0)));
        let shadow = serde_json::json!({"x": 5, "y": 5, "blur": 0});
        inner.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
        let mut sublayer = Node::layer(doc.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(0));
        sublayer.children_mut().unwrap().push(Arc::new(inner));
        let outer = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(sublayer)], 5.0, 5.0)));
        put(&mut doc, outer);
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == RASTER_FX), warned, "{:?}", out.warnings);
    }
}

/// The steps of a blend of repeats are drawn also between hidden repeats, which a file without hidden
/// objects leaves out, and next to one at 0% opacity. They lose the shadow of the nearer repeat with a
/// warning, unless they have no opacity.
#[test]
fn a_lost_shadow_on_the_steps_between_hidden_or_clear_live_objects_is_warned_about() {
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    for (visible, opacities, shadow, warned) in
        [(false, [1.0, 1.0], true, true), (false, [1.0, 1.0], false, false), (true, [0.0, 1.0], true, true), (true, [0.0, 0.0], true, false)]
    {
        let mut doc = Document::new(300.0, 100.0);
        let mut keys = vec![];
        for (at, opacity) in [0.0, 100.0].into_iter().zip(opacities) {
            let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0 + at, 20.0, 40.0 + at, 40.0)), red(), Paint::None);
            let mut key = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(square)], 5.0, 5.0)));
            key.visible = visible;
            key.opacity = opacity;
            // Only the first key has the shadow.
            if at == 0.0 {
                let mut effect = super::effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 0}));
                effect.visible = shadow;
                key.appearance.effects.push(effect);
            }
            keys.push(Arc::new(key));
        }
        let spec = BlendSpec { spacing: BlendSpacing::Steps(4), ..BlendSpec::default() };
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(blend)], 5.0, 5.0)));
        put(&mut doc, repeat);
        let options = LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() };
        let out = export_legacy_ai(&doc, &options).unwrap();
        let what = format!("visible: {visible}, opacities {opacities:?}, shadow: {shadow}");
        assert_eq!(out.warnings.iter().any(|w| w == RASTER_FX), warned, "{what}: {:?}", out.warnings);
    }
}

#[test]
fn legacy_bounding_boxes_reach_the_brush_art_in_an_envelope() {
    let mut doc = with_nibs(&[("Wide nib", 48.0)]);
    let node = live(&mut doc, "envelope", "Wide nib");
    put(&mut doc, node);
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    let text = String::from_utf8_lossy(&out.bytes);
    for key in ["%%HiResBoundingBox:", "%%BoundingBox:"] {
        let line = text.lines().find_map(|l| l.strip_prefix(key)).unwrap();
        let bounds: Vec<f64> = line.split_whitespace().map(|v| v.parse().unwrap()).collect();
        assert!(bounds[0] <= -3.99 && bounds[1] <= 6.01 && bounds[2] >= 83.99 && bounds[3] >= 93.99, "{key} {line}");
    }
}

/// A brushed stroke whose art has more than the file has room for is written as its outline, with a
/// warning.
#[test]
fn brush_art_the_file_has_no_room_for_is_an_outline() {
    let mut doc = with_nibs(&[("Nib", 12.0)]);
    let node = live(&mut doc, "repeat", "Nib");
    put(&mut doc, node);
    for (room, outlined) in [(0, true), (5, true), (100_000, false)] {
        let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
        w.brush_room = room;
        assert!(doc.layers.iter().any(|l| w.layer(l)));
        assert_eq!(w.warnings.iter().any(|w| w == STROKES), outlined, "room for {room}: {:?}", w.warnings);
    }
}

/// The symbols in a brush's art count as the art they are written as: a stroke whose stamps have more
/// than the file has room for, or whose symbols would be too deep to be written, is an outline, with a
/// warning, and none of its stamps is left out.
#[test]
fn the_symbols_in_brush_art_count_as_their_own_art() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let mut doc = Document::new(300.0, 100.0);
    let square = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
    let mut squares: Vec<Arc<Node>> = (0..200).map(|_| Arc::new(square.clone())).collect();
    // An instance at opacity 0 is not written, so it is not too deep.
    let mut clear = Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: "Squares".into(), xf: Affine::IDENTITY });
    clear.opacity = 0.0;
    squares.push(Arc::new(clear));
    let art = Arc::new(Node::group(vectorcraft_doc::NodeId(0), squares));
    doc.symbols.push(Symbol { dynamic: false, name: "Squares".into(), art });
    let art = Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: "Squares".into(), xf: Affine::IDENTITY });
    let stamps = Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
    vectorcraft_brush::store(&mut doc, &[stamps]);
    let node = brushed(&mut doc, "Stamps", 20.0);
    put(&mut doc, node);
    let room = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default()).brush_room;
    for (room, nest, outlined) in [(room, 0, false), (900, 0, true), (room, MAX_NEST - 2, false), (room, MAX_NEST - 1, true)] {
        let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
        (w.brush_room, w.nest) = (room, nest);
        assert!(doc.layers.iter().any(|l| w.layer(l)));
        let what = format!("room for {room} at {nest}: {:?}", w.warnings);
        assert_eq!(w.warnings.iter().any(|w| w == STROKES), outlined, "{what}");
        assert!(!w.warnings.iter().any(|w| w == DEEP_ART), "{what}");
        // The room is what is left once the art of the symbols is written.
        assert_eq!(room - w.brush_room >= 200, !outlined, "{what}");
    }
}

/// A 10 pt square that Offset Path makes 30 pt high, as the art of the scatter brush "Stamps" in `doc`.
fn with_grown_stamps(doc: &mut Document) {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let mut art = shape(doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
    let params = serde_json::json!({"offset": 10.0});
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
    vectorcraft_brush::store(doc, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
}

/// The live effects in a brush's art are written as they draw: the stamps along an outline 40 pt high reach
/// 15 pt past it on both sides, not 5 pt.
#[test]
fn the_effects_in_brush_art_are_written_as_they_draw() {
    let mut doc = Document::new(300.0, 100.0);
    with_grown_stamps(&mut doc);
    let node = brushed(&mut doc, "Stamps", 20.0);
    put(&mut doc, node);
    let (height, outlined) = drawn(&doc);
    assert!((height - 70.0).abs() < 0.5 && !outlined, "{height} high, outlined: {outlined}");
}

/// What the effects in a brush's art make counts toward the room for brush art: a stroke whose stamps are
/// copied to more than there is room for is an outline, with a warning.
#[test]
fn what_effects_make_in_brush_art_counts_toward_its_room() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    for (copies, outlined) in [(1, false), (200, true)] {
        let mut doc = Document::new(300.0, 100.0);
        let mut art = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
        let params = serde_json::json!({"moveH": 1.0, "copies": copies});
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        vectorcraft_brush::store(&mut doc, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let node = brushed(&mut doc, "Stamps", 20.0);
        put(&mut doc, node);
        let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
        w.brush_room = 2_000;
        assert!(doc.layers.iter().any(|l| w.layer(l)));
        assert_eq!(w.warnings.iter().any(|w| w == STROKES), outlined, "{copies} copies: {:?}", w.warnings);
    }
}

/// Instance of the symbol `name` where its art is.
fn instance(name: &str) -> Node {
    Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
}

/// An envelope that bends `content` and the pattern tiles in it.
fn bent(content: Vec<Arc<Node>>) -> Node {
    let envelope = NodeKind::Envelope {
        content,
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        fidelity: 100.0,
        editing: false,
        options: vectorcraft_doc::live::EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
        frame: Box::new(Affine::IDENTITY),
    };
    Node::new(vectorcraft_doc::NodeId(0), envelope)
}

/// Brush art for `doc` as `case` says: the art of its symbols is blue and its other art red. A placed
/// file in it has the key `key`.
fn stamp(doc: &mut Document, case: &str, key: &str) -> Node {
    let area = Rect::new(0.0, 0.0, 10.0, 10.0);
    let square = shape(doc, shapes::rectangle(area), red(), Paint::None);
    let blue = shape(doc, shapes::rectangle(area), Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)), Paint::None);
    let both = |other: Node| vec![Arc::new(square.clone()), Arc::new(other)];
    let symbol = |name: &str, art: Node| Symbol { dynamic: false, name: name.into(), art: Arc::new(art) };
    doc.symbols.push(symbol("Square", blue.clone()));
    match case {
        "symbol" => instance("Square"),
        "mesh in a symbol" => {
            let at = |u, v| craft_geom::Point::new(10.0 * u, 10.0 * v);
            let mesh = vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &at, &|_, _| vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
            doc.symbols.push(symbol("Mesh", Node::new(vectorcraft_doc::NodeId(0), NodeKind::Mesh(mesh))));
            instance("Mesh")
        }
        "repeated symbol" => Node::new(vectorcraft_doc::NodeId(0), NodeKind::Repeat(RepeatSpec::grid(both(instance("Square")), 5.0, 5.0))),
        "hidden symbol" => {
            let mut hidden = instance("Square");
            hidden.visible = false;
            Node::group(vectorcraft_doc::NodeId(0), both(hidden))
        }
        "bent symbol" => bent(both(instance("Square"))),
        "file" => placed(doc, with_nibs(&[]), vec![square], key),
        "file in a symbol" => {
            let file = placed(doc, with_nibs(&[]), vec![square], key);
            doc.symbols.push(symbol("File", file));
            instance("File")
        }
        "symbol in a file" => {
            let mut source = with_nibs(&[]);
            source.symbols.push(symbol("Own", blue));
            placed(doc, source, vec![instance("Own")], key)
        }
        "tile" | "tile and symbol" | "bent tile" => {
            let art = if case == "tile" { both(instance("Square")) } else { vec![Arc::new(square)] };
            doc.patterns.push(PatternDef { tile: area, ..PatternDef::new("Squares", art) });
            let filled = shape(doc, shapes::rectangle(area), pattern_paint("Squares"), Paint::None);
            match case {
                "tile" => filled,
                "bent tile" => bent(vec![Arc::new(filled)]),
                _ => Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(filled), Arc::new(instance("Square"))]),
            }
        }
        other => panic!("no brush art {other}"),
    }
}

/// Whether a filled path is on a visible layer, its color (blue, or else red) and whether its fill
/// overprints.
type Fill = (bool, &'static str, bool);

/// The filled paths in the version 7 file of `doc`, every combination once and in order.
fn fill_overprints(doc: &Document) -> Vec<Fill> {
    let out = export_legacy_ai(doc, &LegacyAiOptions::default()).unwrap();
    let mut found = vec![];
    for layer in &crate::import(&out.bytes).unwrap().document.layers {
        layer.walk(&mut |n: &Node| {
            if matches!(n.kind, NodeKind::Path { clipping: false, .. })
                && let Some(fill) = n.appearance.fill()
                && let Some(color) = fill.paint.color()
            {
                let [red, _, blue] = vectorcraft_color::cms::active().display_rgb(&color);
                found.push((layer.visible, if blue > red { "blue" } else { "red" }, fill.overprint));
            }
        });
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// The art of an overprinting stroke's brush overprints also where a symbol or a placed file holds it,
/// one in the other, in a live object or as a mesh too, and where a hidden symbol in it is written on the
/// hidden layer. The tiles of a pattern in the art overprint as those of an overprinting fill do: not when
/// they hold a symbol, whose art could blend. A stroke that knocks out, or in a blending mode, leaves the
/// art as it is.
#[test]
fn the_symbols_and_placed_files_in_brush_art_overprint_with_their_stroke() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    // The fills of each case, in order, with whether they follow the stroke in place of the overprint.
    let cases: [(&str, &[Fill]); _] = [
        ("symbol", &[(true, "blue", true)]),
        ("hidden symbol", &[(false, "blue", true), (true, "red", true)]),
        ("bent symbol", &[(true, "blue", true), (true, "red", true)]),
        ("repeated symbol", &[(true, "blue", true), (true, "red", true)]),
        ("mesh in a symbol", &[(true, "blue", true)]),
        ("file", &[(true, "red", true)]),
        ("file in a symbol", &[(true, "red", true)]),
        ("symbol in a file", &[(true, "blue", true)]),
        ("tile", &[(true, "blue", false), (true, "red", false)]),
        ("tile and symbol", &[(true, "blue", true), (true, "red", true)]),
        ("bent tile", &[(true, "red", false)]),
    ];
    for (case, fills) in cases {
        for (overprint, blend) in [(true, BlendMode::Normal), (false, BlendMode::Normal), (true, BlendMode::Multiply)] {
            let mut doc = with_nibs(&[]);
            let art = stamp(&mut doc, case, &format!("legacy-ai-stamps-{case}-{overprint}-{blend:?}"));
            let scatter = Scatter { art, spacing: (50.0, 50.0), colorization: Colorization::None, ..Default::default() };
            vectorcraft_brush::store(&mut doc, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(scatter) }]);
            let mut node = brushed(&mut doc, "Stamps", 20.0);
            let stroke = node.appearance.stroke_mut().unwrap();
            (stroke.overprint, stroke.blend) = (overprint, blend);
            put(&mut doc, node);
            let marked = overprint && blend == BlendMode::Normal;
            let expected: Vec<_> = fills.iter().map(|&(visible, color, follows)| (visible, color, follows && marked)).collect();
            assert_eq!(fill_overprints(&doc), expected, "{case}, overprint {overprint}, {blend:?}");
        }
    }
}

/// Pattern tiles overprint with their fill or stroke in Normal mode. Overlapping colors in a tile can knock out.
#[test]
fn tiles_overprint_with_their_fill() {
    let normal = BlendMode::Normal;
    for (at, stroke, overprint, blend, blue_overprints, red_overprints) in [
        (20.0, false, true, normal, true, true),
        (20.0, false, false, normal, false, false),
        (5.0, false, true, normal, false, true),
        (20.0, true, true, normal, true, true),
        (20.0, true, true, BlendMode::Multiply, false, false),
    ] {
        let mut doc = with_nibs(&[]);
        let red_square = shape(&mut doc, shapes::rectangle(Rect::new(2.0, 2.0, 12.0, 12.0)), red(), Paint::None);
        let blue = Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
        let blue_square = shape(&mut doc, shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0)), blue, Paint::None);
        let tile = Rect::new(0.0, 0.0, 40.0, 40.0);
        doc.patterns.push(PatternDef { tile, ..PatternDef::new("Squares", vec![Arc::new(red_square), Arc::new(blue_square)]) });
        let paint = pattern_paint("Squares");
        let item = if stroke {
            AppearanceItem::Stroke(StrokeLayer { overprint, blend, ..StrokeLayer::new(paint, 40.0) })
        } else {
            AppearanceItem::Fill(FillLayer { overprint, blend, ..FillLayer::new(paint) })
        };
        let mut n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 140.0, 100.0)), Paint::None, Paint::None);
        n.appearance.items = vec![item];
        put(&mut doc, n);
        let what = format!("blue at {at}, stroke {stroke}, overprint {overprint}, {blend:?}");
        assert_eq!(fill_overprints(&doc), [(true, "blue", blue_overprints), (true, "red", red_overprints)], "{what}");
        let warnings = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap().warnings;
        assert_eq!(warnings.contains(&TILES_KNOCK_OUT.to_owned()), blue_overprints != red_overprints, "{what}: {warnings:?}");
    }
}

/// The strokes of a placed file are written with the 8 pt brush of that file, in its live objects
/// too, for a name that the document has for a 24 pt brush and for one it does not have.
#[test]
fn the_strokes_of_a_placed_file_are_written_with_its_brushes() {
    for kind in ["path"].into_iter().chain(LIVE) {
        for own in ["Nib", "Other"] {
            let mut source = with_nibs(&[("Nib", 8.0)]);
            let art = if kind == "path" { brushed(&mut source, "Nib", 20.0) } else { live(&mut source, kind, "Nib") };
            let mut doc = with_nibs(&[(own, 24.0)]);
            place(&mut doc, source, vec![art], &format!("legacy-ai-brushes-{kind}-{own}"));
            let (height, outlined) = drawn(&doc);
            assert!((height - 48.0).abs() < 0.5 && !outlined, "{kind}, {own} in the document: {height} high, outlined: {outlined}");
        }
    }
}

/// Whether the version 7 file of `doc` that leaves out hidden objects, or keeps them on a layer of their
/// own, comes with the warning that data of objects is left out.
fn warns_of_data(doc: &Document, hidden: HiddenObjects) -> bool {
    let out = export_legacy_ai(doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
    out.warnings.iter().any(|w| w == crate::object_data::NOT_IN_LEGACY_FILES)
}

/// Data in the art of a placed file gives a warning where the file holds that art: not in a hidden object
/// that is left out, nor in a hidden placed document that is.
#[test]
fn data_in_the_art_of_a_placed_file_gives_a_warning() {
    for (what, noted, art_shows, file_shows, hidden, found) in [
        ("no note", false, true, true, HiddenObjects::Omit, false),
        ("a note", true, true, true, HiddenObjects::Omit, true),
        ("a hidden object", true, false, true, HiddenObjects::Omit, false),
        ("a hidden file left out", true, true, false, HiddenObjects::Omit, false),
        ("a hidden file kept", true, true, false, HiddenObjects::Layer, true),
    ] {
        let mut source = with_nibs(&[("Nib", 8.0)]);
        let mut frame = brushed(&mut source, "Nib", 20.0);
        if noted {
            frame.edit_attrs(|a| a.note = "Cut twice".into());
        }
        frame.visible = art_shows;
        let plain = brushed(&mut source, "Nib", 100.0);
        let mut doc = with_nibs(&[]);
        let mut file = placed(&mut doc, source, vec![frame, plain], &format!("legacy-ai-noted-file-{what}"));
        file.visible = file_shows;
        put(&mut doc, file);
        assert_eq!(warns_of_data(&doc, hidden), found, "{what}");
    }
}

/// Data in the art of a brush gives a warning where a stroke that shows draws with that brush, in a placed
/// file with the file's own brush too, but not for a brush that no stroke uses.
#[test]
fn data_in_the_art_of_a_brush_gives_a_warning_where_a_stroke_draws_it() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};

    let with_ribbon = |noted: bool| {
        let mut doc = with_nibs(&[]);
        let mut tip = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
        if noted {
            tip.edit_attrs(|a| a.note = "Tip".into());
        }
        let ribbon = Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art: tip, ..ArtBrush::default() }) };
        vectorcraft_brush::store(&mut doc, &[ribbon]);
        doc
    };
    for (what, noted, stroked, shows, found) in [
        ("no note", false, true, true, false),
        ("a stroke", true, true, true, true),
        ("a hidden stroke", true, true, false, false),
        ("no stroke", true, false, true, false),
    ] {
        let mut doc = with_ribbon(noted);
        let mut frame = brushed(&mut doc, "Ribbon", 20.0);
        let stroke = frame.appearance.stroke_mut().unwrap();
        stroke.visible = shows;
        if !stroked {
            stroke.brush = None;
        }
        put(&mut doc, frame);
        assert_eq!(warns_of_data(&doc, HiddenObjects::Omit), found, "{what}");
    }
    for noted in [false, true] {
        let mut source = with_ribbon(noted);
        let frame = brushed(&mut source, "Ribbon", 20.0);
        let mut doc = with_nibs(&[]);
        place(&mut doc, source, vec![frame], &format!("legacy-ai-noted-brush-{noted}"));
        assert_eq!(warns_of_data(&doc, HiddenObjects::Omit), noted, "in a placed file, with a note: {noted}");
    }
}

/// A brushed path in a pattern's tile is written as its brush's art, and those pieces count towards
/// what a file's tiles may hold.
#[test]
fn brushed_paths_in_tiles_are_written_as_their_brush_art() {
    let mut doc = with_nibs(&[("Nib", 12.0)]);
    let art = brushed(&mut doc, "Nib", 20.0);
    doc.patterns.push(PatternDef { tile: Rect::new(10.0, 20.0, 70.0, 80.0), ..PatternDef::new("Frames", vec![Arc::new(art)]) });
    let page = Rect::new(10.0, 20.0, 70.0, 80.0);
    let n = shape(&mut doc, shapes::rectangle(page), pattern_paint("Frames"), Paint::None);
    put(&mut doc, n);
    let (height, outlined) = drawn(&doc);
    assert!(height > 51.5 && !outlined, "{height} high, outlined: {outlined}");
    let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
    // Room for the tiles and a path of four points in each, not for the points of the nib's outline.
    w.tile_work = vectorcraft_effects::TileWork::with_limit(doc.patterns[0].offsets_placed(Affine::IDENTITY, page).len() * 10);
    assert!(doc.layers.iter().any(|l| w.layer(l)));
    assert!(w.warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED), "{:?}", w.warnings);
}
