//! A path whose live-effect plug-in paints its pieces draws each piece's brushed stroke along that
//! piece, at the piece's stroke width. Culling leaves room for that brush art past each piece, in a
//! symbol instance and a live object too, and Object › Rasterize measures it.

use std::cell::Cell;
use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, SubPath};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeKind, Symbol};

use crate::{RenderOptions, Renderer};

const BRUSH: &str = "3 pt. Round";

/// A 20 × 20 square at `x`, 40.
fn square_at(x: f64) -> PathData {
    PathData::single(SubPath::polyline(&[Point::new(x, 40.0), Point::new(x + 20.0, 40.0), Point::new(x + 20.0, 60.0), Point::new(x, 60.0)], true))
}

/// Installs live-effect plug-in `id`, which declares `paintOutput` and returns one piece: the
/// square at 120, 40 with a black stroke 10 pt wide.
fn install(id: &str) {
    use vectorcraft_plugins::wat as tpl;
    let paint = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    let output = json!({"objects": [{"path": square_at(120.0), "strokes": [{"paint": paint, "width": 10.0}]}]}).to_string();
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
    let module = wat::parse_str(tpl::returning(&manifest, &output)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
}

/// Installs live-effect plug-in `id`, which declares `appearanceOutput` too and returns the piece
/// of [`install`] with `opacity` and `effects`.
fn install_dressed(id: &str, opacity: f64, effects: &serde_json::Value) {
    use vectorcraft_plugins::wat as tpl;
    let paint = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    let piece = json!({"path": square_at(120.0), "strokes": [{"paint": paint, "width": 10.0}], "opacity": opacity, "effects": effects});
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
    );
    let module = wat::parse_str(tpl::returning(&manifest, &json!({"objects": [piece]}).to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
}

/// A document whose brush `3 pt. Round` paints a round nib 10 pt across for each point of stroke
/// weight: 100 pt across on a piece's 10 pt stroke, reaching from 70 to 190 across the piece.
fn document() -> Document {
    let mut d = Document::new(300.0, 100.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == BRUSH).map(|b| &mut b.kind) else {
        panic!("the {BRUSH} brush")
    };
    c.size = 10.0;
    vectorcraft_brush::store(&mut d, &lib);
    d
}

/// The square at 0, 40 with a black 1 pt stroke, painted by the brush when `brushed`, with
/// live-effect plug-in `plugin` as its own effect, or as its stroke's when `on_stroke`.
fn source(d: &mut Document, plugin: &str, on_stroke: bool, brushed: bool) -> Node {
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let effect = Effect { id: format!("plugin.{plugin}"), params: json!({}), visible: true };
    let stroke = ap.stroke_mut().unwrap();
    stroke.brush = brushed.then(|| BRUSH.to_string());
    if on_stroke {
        stroke.effects = vec![effect];
    } else {
        ap.effects = vec![effect];
    }
    Node::path(d.alloc_id(), square_at(0.0), ap)
}

/// `d` with `n` added to its first layer.
fn with(mut d: Document, n: Node) -> Document {
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// Does a new renderer draw `d` dark at (`x` + 5, 50), in a view of 10 × 20 pt from (`x`, 40)?
fn dark_at(d: &Document, x: f64) -> bool {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let img = Renderer::new().render(d, 10, 20, Affine::translate((-x, -40.0)), &opts);
    let p = img.pixel(5, 10);
    (p[0] as u32 + p[1] as u32 + p[2] as u32) < 200
}

/// The brush art of the piece reaches 50 pt past it, to 190; the room left for the source's 1 pt
/// brushed stroke ends at 169. A view from 175 shows that art whether the plug-in is the path's own
/// effect or its stroke's, and culling leaves `16 × 10 + 8` pt past the piece's 10 pt stroke. A
/// renderer that draws the whole document draws it there too.
#[test]
fn a_painted_piece_is_culled_by_its_own_brush_art() {
    for (id, on_stroke) in [("test.render.paintedbrush.object", false), ("test.render.paintedbrush.stroke", true)] {
        install(id);
        let mut d = document();
        let n = source(&mut d, id, on_stroke, true);
        let d = with(d, n.clone());
        assert!(dark_at(&d, 175.0), "on the stroke: {on_stroke}; the brush art past the source's room is drawn");
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let whole = Renderer::new().render(&d, 300, 100, Affine::IDENTITY, &opts).pixel(180, 50);
        assert!((whole[0] as u32 + whole[1] as u32 + whole[2] as u32) < 200, "on the stroke: {on_stroke}; {whole:?}");
        let b = crate::brush_fx::cull_bounds(&d.symbol_boxes(), &n).unwrap();
        assert!(b.x0 <= -52.9 && b.x1 >= 312.9 && b.y0 <= -132.9 && b.y1 >= 232.9, "on the stroke: {on_stroke}; {b:?}");
        vectorcraft_plugins::registry::remove(id);
    }
}

/// Object › Rasterize measures the brush art drawn along the piece, from 70 to 190, and not the
/// brush art of the source, which is not drawn.
#[test]
fn a_painted_piece_s_brush_art_is_in_its_drawn_bounds() {
    const ID: &str = "test.render.paintedbrush.crop";
    install(ID);
    let mut d = document();
    let n = source(&mut d, ID, false, true);
    let d = with(d, n.clone());
    let b = crate::drawn_bounds(&d, &n).unwrap();
    assert!(b.x0 > 65.0 && b.x0 < 75.0 && b.x1 > 185.0 && b.x1 < 195.0, "{b:?}");
    vectorcraft_plugins::registry::remove(ID);
}

/// The pieces a plug-in paints come out of the budget of a measure of made brush art, which gives no
/// bounds when they do not fit.
#[test]
fn painted_brush_art_takes_objects_from_the_budget() {
    const ID: &str = "test.render.paintedbrush.budget";
    install(ID);
    let mut d = document();
    let n = source(&mut d, ID, false, true);
    let symbols = d.symbol_boxes();
    let left = Cell::new(16);
    let within = crate::fx::made_brush_art_bounds(&symbols, &n, &left);
    let past = crate::fx::made_brush_art_bounds(&symbols, &n, &Cell::new(1));
    vectorcraft_plugins::registry::remove(ID);

    assert!(within.is_some_and(|b| b.is_some()), "within the budget: {within:?}");
    assert!(left.get() < 16, "the painted art takes objects: {}", left.get());
    assert_eq!(past, None, "past the budget");
}

/// The bounds an export crops to hold the brush art of a piece, from 70 to 190, but not of a piece
/// at 0% opacity, also when the piece is in a group for its own Offset Path effect.
#[test]
fn a_piece_at_no_opacity_adds_no_brush_art_to_the_output_bounds() {
    const ID: &str = "test.render.paintedbrush.opacity";
    for effects in [json!([]), json!([{"id": "path.offsetPath", "params": {"offset": 1.0}}])] {
        for opacity in [0.5, 0.0] {
            install_dressed(ID, opacity, &effects);
            let mut d = document();
            let n = source(&mut d, ID, false, true);
            let d = with(d, n);
            let (output, plain) = (crate::encode::output_bounds(&d).unwrap(), crate::encode::art_bounds(&d).unwrap());
            let what = format!("opacity {opacity}, effects {effects}: {output:?}, {plain:?}");
            assert!(plain.x0 > 100.0 && plain.x1 < 160.0, "{what}");
            if opacity > 0.0 {
                assert!(output.x0 < 75.0 && output.x1 > 185.0, "{what}");
            } else {
                assert_eq!(output, plain, "{what}");
            }
            vectorcraft_plugins::registry::remove(ID);
        }
    }
}

/// The bounds an export crops to hold the shadow of a piece's brush art, 100 pt to the right of the
/// art from 70 to 190, also when the shadow is on the group made for the piece's Offset Path effect.
#[test]
fn a_piece_s_own_shadow_is_in_the_output_bounds() {
    const ID: &str = "test.render.paintedbrush.shadow";
    let shadow = json!({"id": "stylize.dropShadow", "params": {"x": 100.0, "y": 0.0, "blur": 0.0}});
    for effects in [json!([shadow]), json!([{"id": "path.offsetPath", "params": {"offset": 1.0}}, shadow])] {
        install_dressed(ID, 1.0, &effects);
        let mut d = document();
        let n = source(&mut d, ID, false, true);
        let output = crate::encode::output_bounds(&with(d, n)).unwrap();
        vectorcraft_plugins::registry::remove(ID);
        assert!(output.x0 < 75.0 && output.x1 > 285.0 && output.x1 < 340.0, "effects {effects}: {output:?}");
    }
}

/// An instance of a symbol whose art is the path, and a one-by-one grid repeat of it, are drawn
/// where the piece's brush art reaches.
#[test]
fn a_symbol_and_a_repeat_holding_a_painted_path_are_culled_by_its_pieces_brush_art() {
    const ID: &str = "test.render.paintedbrush.held";
    install(ID);
    let mut d = document();
    let art = source(&mut d, ID, false, true);
    d.symbols.push(Symbol { dynamic: false, name: "Painted".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Painted".into(), xf: Affine::IDENTITY });
    let d = with(d, instance);
    assert!(dark_at(&d, 175.0), "an instance");
    let mut d = document();
    let held = source(&mut d, ID, false, true);
    let kind = vectorcraft_doc::RepeatKind::Grid {
        h_spacing: 0.0,
        v_spacing: 0.0,
        rows: 1,
        cols: 1,
        grid_type: vectorcraft_doc::TileType::Grid,
        flip_rows: false,
        flip_cols: false,
    };
    let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind, source: vec![Arc::new(held)] }));
    let d = with(d, repeat);
    assert!(dark_at(&d, 175.0), "a repeat");
    vectorcraft_plugins::registry::remove(ID);
}

/// The room an instance leaves for the pieces' brush art is measured once for a symbol's art: the
/// second instance measured with the same boxes measures no art.
#[test]
fn the_pieces_brush_width_is_measured_once_for_a_symbol() {
    const ID: &str = "test.render.paintedbrush.once";
    install(ID);
    let mut d = document();
    let art = source(&mut d, ID, false, true);
    d.symbols.push(Symbol { dynamic: false, name: "Painted".into(), art: Arc::new(art) });
    let instance =
        |d: &mut Document, x: f64| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Painted".into(), xf: Affine::translate((x, 0.0)) });
    let (a, b) = (instance(&mut d, 0.0), instance(&mut d, 30.0));
    let symbols = d.symbol_boxes();
    assert_eq!(crate::brush_fx::pad(&symbols, &a), 168.0, "16 × the piece's 10 pt + 8");
    let measured = symbols.art_measured();
    assert_eq!(crate::brush_fx::pad(&symbols, &b), 168.0);
    assert_eq!(symbols.art_measured(), measured);
    vectorcraft_plugins::registry::remove(ID);
}

/// The square at 0, 40 with a black 1 pt stroke painted by the brush, without effects.
fn brushed_path(d: &mut Document) -> Node {
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = Some(BRUSH.to_string());
    Node::path(d.alloc_id(), square_at(0.0), ap)
}

/// A group leaves the room each member's brushed strokes leave for brush art, as the renderer
/// measures the group by its members: a plain brushed path (`16 × 1 + 8` pt past its 1 pt stroke),
/// a painted path (the room past its piece), and the brushed path in a group with an effect of its
/// own.
#[test]
fn a_group_is_culled_by_its_members_brush_art() {
    const ID: &str = "test.render.paintedbrush.group";
    install(ID);
    for painted in [false, true] {
        let mut d = document();
        let member = if painted { source(&mut d, ID, false, true) } else { brushed_path(&mut d) };
        let g = Node::group(d.alloc_id(), vec![Arc::new(member.clone())]);
        let d = with(d, g);
        let g = d.layers[0].children().unwrap()[0].clone();
        let symbols = d.symbol_boxes();
        let own = crate::brush_fx::cull_bounds(&symbols, &member);
        assert!(own.is_some_and(|b| b.x0 < -24.0), "painted: {painted}; {own:?}");
        assert_eq!(crate::brush_fx::cull_bounds(&symbols, &g), own, "painted: {painted}");
        assert_eq!(crate::painted_bounds(&d, &g), own, "painted: {painted}");
        assert_eq!(Renderer::new().bounds_of(&symbols, &g), own, "painted: {painted}");
    }
    vectorcraft_plugins::registry::remove(ID);
    // A 4 pt stroke leaves `16 × 4 + 8` pt, past the crop marks. An empty effect id stands for a
    // stroke of the group's own.
    for effect in ["adjust.hueSaturation", "cropMarks", ""] {
        let mut d = document();
        let mut member = brushed_path(&mut d);
        member.appearance.stroke_mut().unwrap().width = 4.0;
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(member.clone())]);
        if effect.is_empty() {
            g.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
        } else {
            g.appearance.effects = vec![Effect { id: effect.into(), params: json!({}), visible: true }];
        }
        let d = with(d, g);
        let g = d.layers[0].children().unwrap()[0].clone();
        assert!(crate::fx::has_object_fx(&g), "{effect}: an effect of the group's own");
        let own = crate::brush_fx::cull_bounds(&d.symbol_boxes(), &member).unwrap();
        assert!(own.x0 <= -73.9, "{own:?}");
        let b = crate::painted_bounds(&d, &g);
        assert!(b.is_some_and(|b| b.union(own) == b), "{effect}: {b:?} holds {own:?}");
    }
}

/// Add takes the part of a brushed path a clip hides. Its result is culled with room for the full
/// path's brush art, while effect bounds reach the full path without that room, also through a
/// renderer.
#[test]
fn a_pathfinder_result_is_culled_by_its_brush_art_and_its_effect_bounds_leave_none() {
    let mut d = document();
    let member = brushed_path(&mut d);
    // The clipping path covers the left half of the brushed path and hides the right half.
    let mut clip = Node::path(
        d.alloc_id(),
        craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 40.0, 10.0, 60.0)),
        Appearance::basic(Paint::None, Paint::None, 0.0),
    );
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member.clone())], clip: true });
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
    g.appearance.effects = vec![Effect { id: "pathfinder.add".into(), params: json!({}), visible: true }];
    let d = with(d, g);
    let g = d.layers[0].children().unwrap()[0].clone();
    let symbols = d.symbol_boxes();
    let own = crate::brush_fx::cull_bounds(&symbols, &member).unwrap();
    let painted = crate::painted_bounds(&d, &g);
    assert!(painted.is_some_and(|b| b.union(own) == b), "{painted:?} holds {own:?}");
    let effect = crate::effect_bounds(&symbols, &g);
    assert!(effect.is_some_and(|b| b.x0 > -1.0 && b.x1 < 21.0), "{effect:?}");
    let geometry = member.geometric_bounds().unwrap();
    assert!(effect.is_some_and(|b| b.union(geometry) == b), "{effect:?} holds the full path: {geometry:?}");
    assert_eq!(Renderer::new().effect_bounds(&symbols, &g), effect);
}

/// Effect bounds of a group with a Drop Shadow exclude brush room from nested Pathfinder results.
#[test]
fn a_shadow_groups_effect_bounds_leave_no_brush_room_for_a_nested_pathfinder_result() {
    let mut d = document();
    let member = brushed_path(&mut d);
    // The clipping path covers the left half of the brushed path and hides the right half.
    let mut clip = Node::path(
        d.alloc_id(),
        craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 40.0, 10.0, 60.0)),
        Appearance::basic(Paint::None, Paint::None, 0.0),
    );
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
    let mut united = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
    united.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
    let mut outer = Node::group(d.alloc_id(), vec![Arc::new(united)]);
    // A zero-offset shadow exercises the ancestor without the conservative margin for its offset.
    outer.appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 0, "y": 0, "blur": 0, "opacity": 100}),
        visible: true,
    });
    let d = with(d, outer);
    let outer = d.layers[0].children().unwrap()[0].clone();
    let symbols = d.symbol_boxes();
    let effect = crate::effect_bounds(&symbols, &outer);
    assert!(effect.is_some_and(|b| b.x0 > -1.0 && b.x1 < 21.0), "the zero-offset shadow adds no horizontal brush room: {effect:?}");
    assert_eq!(
        Renderer::new().effect_bounds(&symbols, &outer),
        crate::effect_bounds(&symbols, &outer),
        "a renderer's effect bounds leave no brush room, as the effect bounds do"
    );
}

/// A layer leaves the room its members' brushed strokes leave for brush art.
#[test]
fn a_layer_is_culled_by_its_members_brush_art() {
    let mut d = document();
    let member = brushed_path(&mut d);
    let d = with(d, member.clone());
    let layer = d.layers[0].clone();
    let symbols = d.symbol_boxes();
    let own = crate::brush_fx::cull_bounds(&symbols, &member);
    assert!(own.is_some_and(|b| b.x0 <= -24.4 && b.x1 >= 44.4), "{own:?}");
    assert_eq!(crate::brush_fx::cull_bounds(&symbols, &layer), own);
    assert_eq!(crate::painted_bounds(&d, &layer), own);
    assert_eq!(Renderer::new().bounds_of(&symbols, &layer), own);
}

/// Pieces without a brushed stroke are culled by the pieces alone, as before.
#[test]
fn painted_pieces_without_a_brush_take_no_room_for_one() {
    const ID: &str = "test.render.paintedbrush.plain";
    install(ID);
    let mut d = document();
    let n = source(&mut d, ID, false, false);
    let d = with(d, n.clone());
    let symbols = d.symbol_boxes();
    let b = crate::brush_fx::cull_bounds(&symbols, &n);
    assert_eq!(b, crate::fx::cull_bounds(&symbols, &n));
    assert!(b.is_some_and(|b| b.x0 > 100.0 && b.x1 < 150.0), "{b:?}");
    vectorcraft_plugins::registry::remove(ID);
}

#[test]
fn a_retained_unpainted_path_keeps_the_paint_its_plugin_supplies() {
    const ID: &str = "test.render.retained-output";
    let mut d = document();
    let mut n = source(&mut d, ID, false, false);
    n.appearance.items.clear();
    let mask = Node::path(d.alloc_id(), square_at(0.0), Appearance::basic(Paint::None, Paint::None, 0.0));
    let layer = Arc::make_mut(&mut d.layers[0]);
    *layer.children_mut().unwrap() = vec![Arc::new(mask), Arc::new(n)];
    layer.set_clips(true);
    layer.appearance.effects.push(Effect { id: "pathfinder.trap".into(), params: json!({}), visible: true });
    let mut renderer = Renderer::new();
    for installed in [false, true, false] {
        if installed {
            install(ID);
        } else {
            vectorcraft_plugins::registry::remove(ID);
        }
        let symbols = d.symbol_boxes();
        for bounds in [crate::effect_bounds(&symbols, &d.layers[0]), renderer.effect_bounds(&symbols, &d.layers[0]), crate::encode::art_bounds(&d)] {
            assert_eq!(bounds.is_some_and(|b| b.x1 >= 145.0), installed, "only an installed painting effect supplies the distant art: {bounds:?}");
        }
        let image = renderer.render(&d, 300, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
        assert_eq!(image.pixel(120, 50)[3] > 0, installed, "the retained path paints only through its available effect");
    }
}

/// A brush edit invalidates bounds measured from a frame's solid art, including parent bounds.
#[test]
fn review11_frame_solid_bounds_follow_brush_library() {
    for container in ["text", "group", "symbol"] {
        let mut d = document();
        let mut ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
        ap.fill_mut().unwrap().effects.push(Effect { id: "threeD.extrude".into(), params: json!({"depth": 10}), visible: true });
        ap.stroke_mut().unwrap().brush = Some(BRUSH.into());
        let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "", vectorcraft_doc::CharStyle::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: square_at(100.0) };
        t.type_path_paint = Some(Box::new(ap));
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let root = match container {
            "group" => Node::group(d.alloc_id(), vec![Arc::new(text)]),
            "symbol" => {
                d.symbols.push(Symbol { dynamic: false, name: "Frame".into(), art: Arc::new(text) });
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Frame".into(), xf: Affine::IDENTITY })
            }
            _ => text,
        };
        d.insert(Some(d.layers[0].id), 0, root).unwrap();
        let root = d.layers[0].children().unwrap()[0].clone();
        let mut r = Renderer::new();
        r.check_symbols(&d);
        let before = r.bounds_of(&d.symbol_boxes(), &root).unwrap();
        let mut lib = vectorcraft_brush::library(&d);
        let vectorcraft_brush::BrushKind::Calligraphic(c) = &mut lib.iter_mut().find(|b| b.name == BRUSH).unwrap().kind else { panic!("brush") };
        c.size = 80.0;
        vectorcraft_brush::store(&mut d, &lib);
        r.check_symbols(&d);
        let after = r.bounds_of(&d.symbol_boxes(), &root).unwrap();
        let fresh = Renderer::new().bounds_of(&d.symbol_boxes(), &root).unwrap();
        assert!(fresh.width() > before.width());
        assert_eq!(after, fresh);
    }
}
