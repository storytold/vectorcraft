//! #3784: File Handling › Warn When Type Runs Over an Artboard's Edge. Off by default; on, the exports that crop to
//! their artboards name the type cut off at an edge, measured as it is drawn.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

const LONG: &str = "This line is much too long for a 300 pt wide artboard";

/// A 300 × 200 pt document, with the warning turned on or off.
fn session(on: bool) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    warn(&mut s, on);
    s
}

fn warn(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "warnTypeOverArtboardEdge", "value": on})).unwrap();
}

/// Point type at (x, y) in 24 pt.
fn point(s: &mut Session, x: f64, y: f64, text: &str) -> NodeId {
    NodeId(s.execute("text.create", &json!({"x": x, "y": y, "text": text, "size": 24})).unwrap()["id"].as_u64().unwrap())
}

/// The bounds of the glyphs of type `id`.
fn glyphs(s: &Session, id: NodeId) -> craft_geom::Rect {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    vectorcraft_render::effects::outline_text(n).and_then(|o| o.geometric_bounds()).unwrap()
}

/// The warnings of `document.export {format, …options}` about type over an artboard's edge.
fn edge_warnings(s: &mut Session, format: &str, options: &Value) -> Vec<String> {
    let mut p = json!({ "format": format });
    if let (Some(p), Some(o)) = (p.as_object_mut(), options.as_object()) {
        p.extend(o.clone());
    }
    let v = s.execute("document.export", &p).unwrap();
    v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|w| w.contains("text object") && w.contains("edge"))
        .map(str::to_string)
        .collect()
}

/// The exports that crop to the artboards, with the options that pick the first one.
fn cropping() -> [(&'static str, Value); 9] {
    [
        ("pdf", json!({})),
        ("png", json!({})),
        ("jpg", json!({})),
        ("tiff", json!({})),
        ("emf", json!({})),
        ("hpgl", json!({})),
        ("svg", json!({"range": "1"})),
        ("eps", json!({"useArtboards": true, "range": "1"})),
        ("pdf", json!({"range": "1"})),
    ]
}

fn one(id: NodeId) -> String {
    format!("1 text object runs over the edge of its artboard: the part past the edge isn't drawn in the export (id {})", id.0)
}

/// Off by default, no export warns; turned on, every export that crops does; off again, none does. A WMF writes
/// the art past the edge whole and never warns.
#[test]
fn the_warning_is_off_by_default_and_follows_the_preference() {
    assert!(!Session::new().prefs.warn_type_over_artboard_edge, "off by default");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point(&mut s, 20.0, 100.0, LONG);
    for on in [false, true, false] {
        warn(&mut s, on);
        for (format, options) in cropping() {
            let expected = if on { vec![one(id)] } else { vec![] };
            assert_eq!(edge_warnings(&mut s, format, &options), expected, "{on}: {format} {options}");
        }
        assert_eq!(edge_warnings(&mut s, "wmf", &json!({})), Vec::<String>::new(), "{on}: wmf");
    }
}

/// A PDF with printer's marks clips the art at the bleed box, short of the marks: type cut off there runs over
/// the page's edge, though the sheet holds it.
#[test]
fn a_pdf_with_printers_marks_judges_type_by_its_bleed_box() {
    let mut s = session(true);
    let id = point(&mut s, 100.0, 100.0, "W");
    // The glyph's right side 3 pt past the right edge.
    let dx = 303.0 - glyphs(&s, id).x1;
    s.execute("object.move", &json!({"ids": [id.0], "dx": dx, "dy": 0})).unwrap();
    assert!(glyphs(&s, id).x0 < 300.0, "the glyph runs over the edge: {:?}", glyphs(&s, id));
    let marks = json!({"marks": {"trim": true, "registration": true}});
    assert_eq!(edge_warnings(&mut s, "pdf", &marks), [one(id)], "no bleed: cut at the artboard");
    let mut bled = marks.clone();
    bled["bleed"] = json!({"useDocument": false, "top": 0, "bottom": 0, "left": 0, "right": 2});
    assert_eq!(edge_warnings(&mut s, "pdf", &bled), [one(id)], "cut at the bleed, 2 pt out");
    bled["bleed"]["right"] = json!(6);
    assert_eq!(edge_warnings(&mut s, "pdf", &bled), Vec::<String>::new(), "the bleed holds it");
}

/// Type that its own Transform effect draws elsewhere is judged where it is drawn: scaled up from inside the
/// artboard over its edge, it is named.
#[test]
fn type_scaled_by_its_own_effect_is_judged_where_it_is_drawn() {
    let mut s = session(true);
    let id = point(&mut s, 100.0, 100.0, "Fits");
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), Vec::<String>::new());
    let scale = json!({"effect": "distort.transform", "params": {"scaleH": 800, "scaleV": 800}, "ids": [id.0], "item": null});
    s.execute("effect.apply", &scale).unwrap();
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, &options), [one(id)], "{format} {options}");
    }
}

/// The stroke of one run paints round that run's letters only: a wide stroke on the letters far from the edge
/// leaves the unstroked ones near it inside, and the same stroke on those near the edge takes them over it.
#[test]
fn each_runs_stroke_is_measured_on_that_run_alone() {
    let mut s = session(true);
    let id = point(&mut s, 100.0, 100.0, "HH      HH");
    // The first letter 3 pt inside the left edge.
    let dx = 3.0 - glyphs(&s, id).x0;
    s.execute("object.move", &json!({"ids": [id.0], "dx": dx, "dy": 0})).unwrap();
    let stroke = |s: &mut Session, start: usize, end: usize| {
        let style = json!({"id": id.0, "start": start, "end": end, "stroke": "#000000", "strokeWidth": 20, "strokeOptions": {"join": "round"}});
        s.execute("text.setRangeStyle", &style).unwrap();
    };
    stroke(&mut s, 8, 10);
    let ink = glyphs(&s, id);
    assert!(ink.x0 > 0.0 && ink.x1 + 10.0 < 300.0, "{ink:?}");
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, &options), Vec::<String>::new(), "{format} {options}");
    }
    stroke(&mut s, 0, 2);
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), [one(id)]);
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// What object `id` paints, its effects applied.
fn painted(s: &Session, id: NodeId) -> craft_geom::Rect {
    let d = &s.doc().unwrap().doc;
    vectorcraft_render::painted_bounds(d, d.node(id).unwrap()).unwrap()
}

/// Groups `ids`. → the group.
fn group(s: &mut Session, ids: &[NodeId]) -> NodeId {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    id_of(&s.execute("object.group", &json!({})).unwrap())
}

/// Gives object `id` `effect` with `params`.
fn effect(s: &mut Session, id: NodeId, effect: &str, params: Value) {
    s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [id.0], "item": null})).unwrap();
}

/// Changes object `id` of the document in place.
fn edit(s: &mut Session, id: NodeId, f: impl FnOnce(&mut vectorcraft_doc::Node)) {
    f(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap());
}

/// Gives object `id` a black stroke of its own.
fn stroke(s: &mut Session, id: NodeId) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{AppearanceItem, StrokeLayer};
    edit(s, id, |n| n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0))));
}

/// No export that crops names any type.
fn none_named(s: &mut Session, why: &str) {
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(s, format, &options), Vec::<String>::new(), "{why}: {format} {options}");
    }
}

/// Type that paints nothing (the invisible text of a scanned PDF) isn't drawn, so it isn't named: on its own,
/// after a visible run inside the edge, and in a group whose effect draws it.
#[test]
fn type_that_paints_nothing_is_left_alone() {
    let mut s = session(true);
    let id = point(&mut s, 20.0, 100.0, LONG);
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), [one(id)]);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "fill": "none", "stroke": "none"})).unwrap();
    none_named(&mut s, "unpainted");
    // "This" painted, inside the edge; the rest unpainted, past it.
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": 4, "fill": "#000000"})).unwrap();
    none_named(&mut s, "a visible run inside");
    // "artboard" painted too, past the edge: named.
    let end = LONG.len();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": end - 8, "end": end, "fill": "#000000"})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), [one(id)]);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": end - 8, "end": end, "fill": "none"})).unwrap();
    // In a group whose Transform effect scales it a little, measured in the art the group draws.
    let g = group(&mut s, &[id]);
    effect(&mut s, g, "distort.transform", json!({"scaleH": 99, "scaleV": 99}));
    assert!(painted(&s, g).x0 > 0.0, "{:?}", painted(&s, g));
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), Vec::<String>::new());
    assert_eq!(edge_warnings(&mut s, "png", &json!({})), Vec::<String>::new());
}

/// The bounds of the shaded faces the 3D effect of `id` draws.
fn solid(s: &Session, id: NodeId) -> craft_geom::Rect {
    let d = &s.doc().unwrap().doc;
    vectorcraft_render::effects::solid_art_in(Some(d), d.node(id).unwrap()).and_then(|a| a.geometric_bounds()).unwrap()
}

/// Moves `target` (type `id` or the group holding it, which carries a 3D effect) so that the letters lie 3 pt
/// inside the artboard's edge on the side the solid reaches furthest past them.
fn sides_over_the_edge(s: &mut Session, id: NodeId, target: NodeId) {
    let (g, b) = (glyphs(s, id), solid(s, target));
    let sides = [(b.x1 - g.x1, 297.0 - g.x1, 0.0), (g.x0 - b.x0, 3.0 - g.x0, 0.0), (b.y1 - g.y1, 0.0, 197.0 - g.y1), (g.y0 - b.y0, 0.0, 3.0 - g.y0)];
    let (reach, dx, dy) = sides.into_iter().fold((f64::MIN, 0.0, 0.0), |a, c| if c.0 > a.0 { c } else { a });
    assert!(reach > 10.0, "the sides reach past the letters: {g:?} {b:?}");
    s.execute("object.move", &json!({"ids": [target.0], "dx": dx, "dy": dy})).unwrap();
    let (g, b) = (glyphs(s, id), solid(s, target));
    assert!(g.x0 > 0.0 && g.y0 > 0.0 && g.x1 < 300.0 && g.y1 < 200.0, "the letters inside: {g:?}");
    assert!(b.x0 < -3.0 || b.y0 < -3.0 || b.x1 > 303.0 || b.y1 > 203.0, "the solid over the edge: {b:?}");
}

/// Type with a 3D effect is drawn as its solid: extruded type whose letters lie inside the edge but whose sides
/// run over it is named, with an Extrude & Bevel of its own and of the group it is in.
#[test]
fn extruded_type_is_judged_by_its_solid() {
    let extrude = json!({"depth": 120});
    for of_group in [false, true] {
        let mut s = session(true);
        let id = point(&mut s, 120.0, 110.0, "H");
        let target = if of_group { group(&mut s, &[id]) } else { id };
        effect(&mut s, target, "threeD.extrude", extrude.clone());
        sides_over_the_edge(&mut s, id, target);
        assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), [one(id)], "{of_group}");
        assert_eq!(edge_warnings(&mut s, "png", &json!({})), [one(id)], "{of_group}");
    }
}

/// In a group with a 3D effect, only the solid built from the type counts for it: another member's solid over
/// the edge doesn't name type well inside it.
#[test]
fn another_members_solid_over_the_edge_leaves_type_in_the_group_alone() {
    let mut s = session(true);
    let id = point(&mut s, 120.0, 110.0, "H");
    let rect = id_of(&s.execute("shape.rectangle", &json!({"x": -40, "y": 80, "width": 80, "height": 40})).unwrap());
    let g = group(&mut s, &[rect, id]);
    effect(&mut s, g, "threeD.extrude", json!({"depth": 20}));
    let b = solid(&s, g);
    assert!(b.x0 < 0.0, "the rectangle's solid over the edge: {b:?}");
    let t = glyphs(&s, id);
    assert!(t.x0 > 60.0 && t.y0 > 60.0 && t.x1 < 240.0 && t.y1 < 140.0, "the type well inside: {t:?}");
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), Vec::<String>::new());
}

/// Area type 20 pt from the top with a black frame 400 pt wide, filled and stroked, past the right edge.
fn framed(s: &mut Session, text: &str) -> NodeId {
    use vectorcraft_color::{Color, Paint};
    let id = id_of(&s.execute("text.create", &json!({"x": 20, "y": 40, "text": text, "size": 24, "area": {"width": 400, "height": 60}})).unwrap());
    edit(s, id, |n| {
        let vectorcraft_doc::NodeKind::Text(t) = &mut n.kind else { panic!("area type") };
        t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0)));
    });
    assert!(painted(s, id).x1 > 400.0, "the frame paints past the edge: {:?}", painted(s, id));
    id
}

/// Area type's painted frame is not type: a filled frame past the edge with every letter inside it is left
/// alone, with or without a Transform effect of the type's own, also one that makes a copy (the frame of each
/// copy is left out).
#[test]
fn a_painted_frame_past_the_edge_is_left_out() {
    let transforms = [None, Some(json!({"moveH": -2})), Some(json!({"moveH": -2, "copies": 1}))];
    for transform in transforms {
        let mut s = session(true);
        let id = framed(&mut s, "Short");
        if let Some(params) = &transform {
            effect(&mut s, id, "distort.transform", params.clone());
        }
        none_named(&mut s, &format!("{transform:?}"));
        // Words that fill the frame's first line still cross it, whatever the font.
        s.execute("text.setText", &json!({"id": id.0, "text": "ab ".repeat(15).trim_end()})).unwrap();
        assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), [one(id)], "{transform:?}");
    }
}

/// A group with a stroke and a drop shadow of its own draws its members with their own effects: the containers
/// in it are judged as they draw. Type in a subgroup that a Transform effect moves over the edge, and warped type
/// (an envelope) bent over it, are named.
#[test]
fn containers_in_a_painted_group_with_a_shadow_are_judged_as_they_draw() {
    let mut s = session(true);
    let id = point(&mut s, 200.0, 100.0, "Moved");
    let dx = 280.0 - glyphs(&s, id).x1;
    s.execute("object.move", &json!({"ids": [id.0], "dx": dx, "dy": 0})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), Vec::<String>::new());
    let sub = group(&mut s, &[id]);
    effect(&mut s, sub, "distort.transform", json!({"moveH": 40}));
    let outer = group(&mut s, &[sub]);
    stroke(&mut s, outer);
    effect(&mut s, outer, "stylize.dropShadow", json!({}));
    assert!(painted(&s, outer).x1 > 300.0, "{:?}", painted(&s, outer));
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, &options), [one(id)], "moved: {format} {options}");
    }

    let mut s = session(true);
    let id = point(&mut s, 50.0, 30.0, "Warped type");
    let top = glyphs(&s, id).y0;
    s.execute("object.move", &json!({"ids": [id.0], "dx": 0, "dy": 4.0 - top})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), Vec::<String>::new());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let envelope = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 100})).unwrap());
    let outer = group(&mut s, &[envelope]);
    stroke(&mut s, outer);
    effect(&mut s, outer, "stylize.dropShadow", json!({}));
    assert!(painted(&s, envelope).y0 < 0.0, "{:?}", painted(&s, envelope));
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), [one(id)], "warped");
    assert_eq!(edge_warnings(&mut s, "png", &json!({})), [one(id)], "warped");
}

/// A rectangle over the right edge, and type over it in front.
fn rectangle_and_type(s: &mut Session) -> (NodeId, NodeId) {
    let rect = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 340, "height": 100})).unwrap());
    let id = point(s, 20.0, 100.0, LONG);
    assert_eq!(edge_warnings(s, "pdf", &json!({})), [one(id)]);
    (rect, id)
}

/// A compound shape draws the area its members make: type that it subtracts from a rectangle draws no letters, so
/// it isn't named; added to the rectangle, it is.
#[test]
fn type_in_a_compound_shape_is_judged_by_the_area_it_draws() {
    let mut s = session(true);
    let (rect, id) = rectangle_and_type(&mut s);
    s.execute("select.set", &json!({"ids": [rect.0, id.0]})).unwrap();
    let shape = id_of(&s.execute("object.compoundShape.make", &json!({"mode": "subtract"})).unwrap());
    assert!(painted(&s, shape).x1 > 300.0, "the shape over the edge: {:?}", painted(&s, shape));
    none_named(&mut s, "subtracted");
    s.execute("object.compoundShape.setMode", &json!({"mode": "add", "ids": [id.0]})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), [one(id)], "added");
}

/// A Pathfinder effect draws its result in place of its members: type that Subtract cuts out of a rectangle
/// draws no letters, so it isn't named.
#[test]
fn type_a_pathfinder_effect_cuts_away_is_left_alone() {
    let mut s = session(true);
    let (rect, id) = rectangle_and_type(&mut s);
    let g = group(&mut s, &[rect, id]);
    effect(&mut s, g, "pathfinder.subtract", json!({}));
    none_named(&mut s, "subtracted");
}

/// An opacity mask that clips hides what lies outside its art: type over the edge whose mask ends inside the
/// artboard isn't named. With the mask disabled, it is.
#[test]
fn type_an_opacity_mask_hides_past_the_edge_is_left_alone() {
    let mut s = session(true);
    let id = point(&mut s, 20.0, 100.0, LONG);
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 290, "height": 200})).unwrap());
    s.execute("transparency.makeOpacityMask", &json!({"ids": [id.0, mask.0], "clip": true})).unwrap();
    none_named(&mut s, "masked");
    s.execute("transparency.disableOpacityMask", &json!({"id": id.0})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), [one(id)], "mask disabled");
}

/// A document that draws deeper than it may nest is exported on a deep thread, which must read the preference as
/// the command's thread does: type over the edge is warned about there too. The depth comes from a symbol whose
/// art is 21 deep, placed 12 deep in the layer (33 drawn, past MAX_DEPTH), so the type stays where it is.
#[test]
fn a_deep_export_warns_of_type_over_the_edge_too() {
    use std::sync::Arc;
    use vectorcraft_doc::{Node, NodeKind, Symbol};

    let mut s = session(true);
    let id = point(&mut s, 20.0, 100.0, LONG);
    s.edit("Place a deep symbol instance", |d, _sel| {
        // The symbol's art: an empty group in 20 groups, 21 deep, within MAX_DEPTH on its own.
        let mut art = Node::group(d.alloc_id(), vec![]);
        for _ in 0..20 {
            art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        }
        d.symbols.push(Symbol { name: "deep".into(), art: Arc::new(art), dynamic: false });
        // The instance, in 10 groups of the layer: 12 deep, so 12 + 21 = 33 drawn.
        let mut outer = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "deep".into(), xf: Default::default() });
        for _ in 0..10 {
            outer = Node::group(d.alloc_id(), vec![Arc::new(outer)]);
        }
        d.insert(d.default_layer(), usize::MAX, outer)?;
        Ok(())
    })
    .unwrap();
    assert!(vectorcraft_doc::depth::draws_past_max_depth(&s.doc().unwrap().doc), "the export needs a deep thread");
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), vec![one(id)]);
}
