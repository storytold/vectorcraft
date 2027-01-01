//! Object → Vector Halftone.

use serde_json::json;
use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{AppearanceItem, FillLayer, Node, StrokeLayer};

use crate::tests_adjust::{fill_hex, node, red_rect, session};
use crate::tests_menucmds::{place_undecodable_png, warns_undecoded};
use crate::*;

#[test]
fn halftone_turns_art_into_dots_by_tone() {
    let mut s = session();
    let id = red_rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("object.vectorHalftone", &json!({"frequency": 18})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert!(s.doc().unwrap().doc.node(id).is_none(), "the original is replaced");
    let g = node(&s, NodeId(r["id"].as_u64().unwrap()));
    let dots = r["dots"].as_u64().unwrap();
    // 60 pt at 18 lpi (4 pt cells) turned 45°: about 225 cells, all black.
    assert!((180..=320).contains(&dots), "{dots}");
    let ch = g.children().unwrap();
    assert_eq!(ch.len(), 1);
    let (pd, b) = (ch[0].path_data().unwrap(), ch[0].geometric_bounds().unwrap());
    assert!(pd.subpaths.len() as u64 >= dots / 2);
    // Clipped to the art.
    assert!(b.x0 >= 19.9 && b.y0 >= 19.9 && b.x1 <= 80.1 && b.y1 <= 80.1, "{b:?}");
}

/// A straight line has no area of its own: its dots are clipped to its stroke, not to nothing.
#[test]
fn halftone_turns_a_stroked_line_into_dots_in_its_stroke() {
    let mut s = session();
    s.execute("shape.line", &json!({"x1": 20, "y1": 50, "x2": 80, "y2": 50})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 12})).unwrap();
    let r = s.execute("object.vectorHalftone", &json!({"frequency": 18})).unwrap();
    assert!(r["dots"].as_u64().is_some_and(|dots| dots > 0), "{r}");
    let b = node(&s, NodeId(r["id"].as_u64().unwrap())).geometric_bounds().unwrap();
    assert!((b.height() - 12.0).abs() < 0.5 && (b.width() - 60.0).abs() < 0.5, "{b:?}");
}

/// An outward contour gradient paints around the square and the type that have it: the dots go as far
/// as the paint does, and Clip to Art does not remove them.
#[test]
fn halftone_keeps_the_dots_of_an_outward_gradient() {
    let type_at = json!({"x": 40, "y": 60, "text": "Hi", "size": 40});
    for (create, params) in [("shape.rectangle", json!({"x": 40, "y": 40, "width": 40, "height": 40})), ("text.create", type_at)] {
        let mut s = session();
        let id = NodeId(s.execute(create, &params).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"gradient": {"kind": "contour", "contour": {"direction": "outward", "distance": 12}}})).unwrap();
        let own = node(&s, id).geometric_bounds().unwrap();
        let r = s.execute("object.vectorHalftone", &json!({"frequency": 24})).unwrap();
        assert!(r["dots"].as_u64().is_some_and(|dots| dots > 0), "{create}: {r}");
        let b = node(&s, NodeId(r["id"].as_u64().unwrap())).geometric_bounds().unwrap();
        assert!(b.x0 < own.x0 - 6.0 && b.x1 > own.x1 + 6.0, "{create}: {b:?} around {own:?}");
        let most = own.inflate(12.5, 12.5);
        assert!(b.x0 >= most.x0 && b.y0 >= most.y0 && b.x1 <= most.x1 && b.y1 <= most.y1, "{create}: {b:?} around {own:?}");
    }
}

/// Letters keep the dots around them when their type has a graphic between them.
#[test]
fn halftone_keeps_the_dots_around_type_with_an_inline_graphic() {
    let mut s = session();
    red_rect(&mut s);
    s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
    let id = s.execute("text.create", &json!({"x": 100, "y": 60, "text": "HH", "size": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"gradient": {"kind": "contour", "contour": {"direction": "outward", "distance": 12}}})).unwrap();
    s.execute("text.insertInline", &json!({"id": id, "at": 1, "symbol": "Mark"})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    // The type's own effect moves the letters and what they paint.
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveV": 90}})).unwrap();
    let own = node(&s, NodeId(id)).geometric_bounds().unwrap();
    let r = s.execute("object.vectorHalftone", &json!({"frequency": 24})).unwrap();
    let b = node(&s, NodeId(r["id"].as_u64().unwrap())).geometric_bounds().unwrap();
    assert!(b.x0 < own.x0 - 6.0 && b.x1 > own.x1 + 6.0 && b.y1 > own.y1 + 80.0, "{b:?} around {own:?}");
}

/// A graphic in moved type keeps the dots around it when no letter has such a gradient, also when the
/// graphic is a symbol that places the one with the gradient.
#[test]
fn halftone_keeps_the_dots_around_a_moved_inline_graphic() {
    for graphic in ["Mark", "Around"] {
        let mut s = session();
        red_rect(&mut s);
        s.execute("paint.setFill", &json!({"gradient": {"kind": "contour", "contour": {"direction": "outward", "distance": 12}}})).unwrap();
        s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let kind = NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY };
        let art = std::sync::Arc::new(Node::new(doc.alloc_id(), kind));
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Around".into(), art, dynamic: false });
        let id = s.execute("text.create", &json!({"x": 100, "y": 60, "text": "HH", "size": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.insertInline", &json!({"id": id, "at": 2, "symbol": graphic})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveV": 150}})).unwrap();
        let r = s.execute("object.vectorHalftone", &json!({"frequency": 24})).unwrap();
        let b = node(&s, NodeId(r["id"].as_u64().unwrap())).geometric_bounds().unwrap();
        // The moved baseline is at 210, where the letters and the graphic end.
        assert!(b.y0 > 150.0 && b.y1 > 214.0, "{graphic}: {b:?}");
    }
}

/// The gradient of scaled type is scaled with it, and its dots reach as far.
#[test]
fn halftone_keeps_the_dots_of_scaled_type_with_an_outward_gradient() {
    let mut s = session();
    let id = NodeId(s.execute("text.create", &json!({"x": 40, "y": 60, "text": "H", "size": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"gradient": {"kind": "contour", "contour": {"direction": "outward", "distance": 10}}})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("type") };
    t.xf *= craft_geom::Affine::scale(3.0);
    let own = node(&s, id).geometric_bounds().unwrap();
    let r = s.execute("object.vectorHalftone", &json!({"frequency": 24})).unwrap();
    let b = node(&s, NodeId(r["id"].as_u64().unwrap())).geometric_bounds().unwrap();
    assert!(b.x0 < own.x0 - 20.0 && b.x1 > own.x1 + 20.0, "{b:?} around {own:?}");
}

#[test]
fn halftone_samples_outward_gradients_where_geometry_effects_move_them() {
    for case in ["type fill row", "type stroke row", "path fill row", "path stroke row", "path object", "group member paint", "group own paint"] {
        let mut s = session();
        let id = if case.starts_with("type") {
            NodeId(s.execute("text.create", &json!({"x": 40, "y": 60, "text": "H", "size": 40})).unwrap()["id"].as_u64().unwrap())
        } else {
            red_rect(&mut s)
        };
        let target = if case.starts_with("group") { NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap()) } else { id };
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let n = doc.node_mut(if case == "group own paint" { target } else { id }).unwrap();
        let contour = ContourGradient { distance: 12.0, direction: ContourDirection::Outward, ..Default::default() };
        let paint = Paint::Gradient(Box::new(GradientPaint {
            contour: Some(contour),
            ..GradientPaint::new(Gradient { kind: GradientKind::Contour, ..Default::default() })
        }));
        if let NodeKind::Text(t) = &mut n.kind {
            t.runs[0].style.fill = Paint::None;
        }
        n.appearance.items = vec![if case.contains("stroke") {
            AppearanceItem::Stroke(StrokeLayer::new(paint, 4.0))
        } else {
            AppearanceItem::Fill(FillLayer::new(paint))
        }];
        let item = if case.ends_with("row") { json!(0) } else { serde_json::Value::Null };
        s.execute("effect.apply", &json!({"ids": [target.0], "effect": "distort.transform", "item": item, "params": {"moveH": 150}})).unwrap();
        let own = node(&s, target).geometric_bounds().unwrap();
        let r = s.execute("object.vectorHalftone", &json!({"frequency": 24})).unwrap_or_else(|err| panic!("{case}: {err}"));
        let b = node(&s, NodeId(r["id"].as_u64().unwrap())).geometric_bounds().unwrap();
        assert!(b.x1 > own.x1 + 150.0, "{case}: {b:?} around {own:?}");
    }
}

#[test]
fn halftone_says_when_an_image_could_not_be_decoded() {
    for mode in ["mono", "cmyk"] {
        let mut s = session();
        let id = red_rect(&mut s);
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        let cut = place_undecodable_png(&mut s);
        s.execute("select.set", &json!({"ids": [id.0, cut.0]})).unwrap();
        let r = s.execute("object.vectorHalftone", &json!({"frequency": 18, "mode": mode})).unwrap();
        assert!(warns_undecoded(&r), "{mode}: {r}");
    }
}

#[test]
fn halftone_options() {
    let mut s = session();
    let id = red_rect(&mut s);
    // Red art in CMYK: magenta and yellow screens, no cyan or black.
    let r = s.execute("object.vectorHalftone", &json!({"mode": "cmyk", "shape": "square", "keepOriginal": true})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).is_some(), "the original is kept");
    let g = node(&s, NodeId(r["id"].as_u64().unwrap()));
    let inks: Vec<String> = g.children().unwrap().iter().map(|c| fill_hex(c)).collect();
    assert_eq!(inks.len(), 2, "{inks:?}");
    // test-lint: allow all-unguarded inks, asserted above, holds the fill of each of the two children
    assert!(g.children().unwrap().iter().all(|c| c.blend == vectorcraft_color::BlendMode::Multiply));
    // Light art gets no dots; inverted, it does.
    let mut s = session();
    let id = red_rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    assert!(s.execute("object.vectorHalftone", &json!({})).is_err());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert!(s.execute("object.vectorHalftone", &json!({"invert": true, "shape": "line"})).is_ok());
    // Bad input is refused.
    for bad in [json!({"frequency": 0}), json!({"shape": "star"}), json!({"mode": "rgb"}), json!({"color": "nope"})] {
        let mut s = session();
        red_rect(&mut s);
        assert!(s.execute("object.vectorHalftone", &bad).is_err(), "{bad}");
    }
}

/// The hex colors of the strokes in `n`, bottom to top.
fn stroke_colors(n: &Node) -> Vec<String> {
    let own = n.appearance.items.iter().filter_map(|i| match i {
        AppearanceItem::Stroke(s) => s.paint.color().map(|c| c.to_hex()),
        AppearanceItem::Fill(_) => None,
    });
    own.chain(n.children().into_iter().flatten().flat_map(|c| stroke_colors(c))).collect()
}

fn ids_in(n: &Node, ids: &mut Vec<u64>) {
    ids.push(n.id.0);
    n.children().into_iter().flatten().for_each(|c| ids_in(c, ids));
}

#[test]
fn halftone_keeps_a_white_stroke_as_a_stroke() {
    let mut s = session();
    let a = red_rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ffffff"})).unwrap();
    // A second rectangle covers a part of the stroke, which leaves the rest in a clip group.
    let b = NodeId(s.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 60, "height": 30})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let r = s.execute("object.vectorHalftone", &json!({"frequency": 18})).unwrap();
    let g = node(&s, NodeId(r["id"].as_u64().unwrap()));
    let ch = g.children().unwrap();
    assert_eq!(ch.len(), 2, "the dots and the stroke above them");
    assert!(stroke_colors(&ch[0]).is_empty());
    assert_eq!(stroke_colors(&ch[1]), ["#ffffff"]);
    let mut ids = vec![];
    ids_in(&g, &mut ids);
    let count = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), count, "every object has an id of its own");

    // Nothing but a white stroke, or one around a white fill: the stroke, and no dots.
    for fill in [json!({"none": true}), json!({"color": "#ffffff"})] {
        let mut s = session();
        red_rect(&mut s);
        s.execute("paint.setFill", &fill).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#ffffff"})).unwrap();
        let r = s.execute("object.vectorHalftone", &json!({"frequency": 18})).unwrap();
        assert_eq!(r["dots"], 0, "{fill}");
        assert_eq!(stroke_colors(&node(&s, NodeId(r["id"].as_u64().unwrap()))), ["#ffffff"], "{fill}");
    }

    // A black stroke is halftoned: no stroke is left.
    let mut s = session();
    red_rect(&mut s);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let r = s.execute("object.vectorHalftone", &json!({"frequency": 18})).unwrap();
    assert!(stroke_colors(&node(&s, NodeId(r["id"].as_u64().unwrap()))).is_empty());
}

/// Two frames with white strokes in a knockout group, and a white object outside it: nothing is dark
/// enough for dots, and the strokes stay strokes.
#[test]
fn halftone_keeps_the_white_strokes_of_a_knockout_group_beside_other_art() {
    let mut s = session();
    let ids = [(10, false), (60, false), (110, true)].map(|(x, filled)| {
        let made = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap();
        let (fill, stroke) =
            if filled { (json!({"color": "#ffffff"}), json!({"none": true})) } else { (json!({"none": true}), json!({"color": "#ffffff"})) };
        s.execute("paint.setFill", &fill).unwrap();
        s.execute("paint.setStroke", &stroke).unwrap();
        made["id"].as_u64().unwrap()
    });
    s.execute("select.set", &json!({"ids": ids[..2]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(group).unwrap().knockout = vectorcraft_doc::Knockout::On;
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let r = s.execute("object.vectorHalftone", &json!({"frequency": 18})).unwrap();
    assert_eq!(r["dots"], 0);
    assert_eq!(stroke_colors(&node(&s, NodeId(r["id"].as_u64().unwrap()))), ["#ffffff", "#ffffff"]);
}

#[test]
fn a_live_halftones_white_stroke_is_exported_and_expanded() {
    let mut s = session();
    red_rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ffffff"})).unwrap();
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"frequency": 18}})).unwrap();
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap()["text"].as_str().unwrap().to_lowercase();
    assert!(svg.contains("stroke=\"#fff"), "{svg}");
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let art = s.doc().unwrap().doc.layers.iter().flat_map(|l| stroke_colors(l)).collect::<Vec<_>>();
    assert_eq!(art, ["#ffffff"]);
}

#[test]
fn expanding_halftoned_symbol_instances_gives_each_stroke_its_own_id() {
    let mut s = session();
    red_rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ffffff"})).unwrap();
    let first = s.execute("symbol.new", &json!({"name": "Outlined square"})).unwrap()["id"].as_u64().unwrap();
    let second = s.execute("symbol.place", &json!({"name": "Outlined square", "x": 140, "y": 100})).unwrap()["id"].as_u64().unwrap();
    let groups = [first, second].map(|id| {
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap()
    });
    s.execute("select.set", &json!({"ids": groups})).unwrap();
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"frequency": 18}})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();

    let doc = &s.doc().unwrap().doc;
    for id in groups {
        let group = doc.node(NodeId(id)).unwrap();
        assert!(group.appearance.effects.is_empty());
        assert_eq!(stroke_colors(group), ["#ffffff"]);
    }
    let mut ids = std::collections::HashSet::new();
    let mut unique = |n: &Node| assert!(ids.insert(n.id), "duplicate ID {}", n.id.0);
    doc.walk(&mut unique);
    for symbol in &doc.symbols {
        symbol.art.walk(&mut unique);
    }
}

fn halftone_over_the_stroke_cut_limit() -> Session {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{FillLayer, StrokeLayer};

    let mut s = session();
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 8, "height": 8})).unwrap()["id"].as_u64().unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let items = &mut doc.node_mut(NodeId(id)).unwrap().appearance.items;
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::WHITE), 1.0));
    *items = vec![fill.clone(), stroke];
    items.extend(std::iter::repeat_n(fill, 4097));

    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"frequency": 18, "clip": false}})).unwrap();
    s
}

#[test]
fn expanding_a_halftone_warns_when_white_strokes_stay_in_the_dots() {
    use vectorcraft_render::addons::halftone::UNCUT_STROKES_WARNING;

    let mut s = halftone_over_the_stroke_cut_limit();
    let result = s.execute("effect.expandAppearance", &json!({})).unwrap();
    assert_eq!(result["warning"], json!(UNCUT_STROKES_WARNING));
    assert_eq!(result["warningDetails"], json!([UNCUT_STROKES_WARNING]));
}

#[test]
fn exporting_a_halftone_to_svg_warns_when_white_strokes_stay_in_the_dots() {
    use vectorcraft_render::addons::halftone::UNCUT_STROKES_WARNING;

    let result = halftone_over_the_stroke_cut_limit().execute("document.export", &json!({"format": "svg"})).unwrap();
    assert!(result["warnings"].as_array().unwrap().contains(&json!(UNCUT_STROKES_WARNING)));
}

#[test]
fn exports_warn_about_white_strokes_in_the_dots_only_for_the_art_they_show() {
    use vectorcraft_render::addons::halftone::UNCUT_STROKES_WARNING;

    let mut s = halftone_over_the_stroke_cut_limit();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 200, "height": 200})).unwrap();
    // A halftone whose white stroke is separated.
    s.execute("shape.rectangle", &json!({"x": 1020, "y": 20, "width": 40, "height": 40})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ffffff"})).unwrap();
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"frequency": 18}})).unwrap();
    // A brush whose art has no halftone.
    s.execute("shape.rectangle", &json!({"x": 1100, "y": 100, "width": 40, "height": 40})).unwrap();
    s.execute("brush.apply", &json!({"name": "Charcoal"})).unwrap();
    for format in ["pdf", "eps", "emf", "svg"] {
        for (artboard, warns) in [(0, true), (1, false)] {
            let result = s.execute("document.export", &json!({"format": format, "artboard": artboard})).unwrap();
            let warned = result["warnings"].as_array().is_some_and(|w| w.contains(&json!(UNCUT_STROKES_WARNING)));
            assert_eq!(warned, warns, "{format}, artboard {artboard}: {}", result["warnings"]);
        }
    }
}

/// Whether `command` with `params` warns about white strokes left in halftone dots.
fn warns_uncut(s: &mut Session, command: &str, params: serde_json::Value) -> bool {
    use vectorcraft_render::addons::halftone::UNCUT_STROKES_WARNING;

    let result = s.execute(command, &params).unwrap();
    result["warnings"].as_array().is_some_and(|w| w.contains(&json!(UNCUT_STROKES_WARNING)))
}

/// [`halftone_over_the_stroke_cut_limit`] with a second artboard at x 1000, whose square has a
/// Radial Blur: an SVG export then prepares the effects of the whole document. With the halftone's id.
fn halftone_beside_a_blur() -> (Session, NodeId) {
    let mut s = halftone_over_the_stroke_cut_limit();
    let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 200, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 1050, "y": 50, "width": 20, "height": 20})).unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}})).unwrap();
    (s, id)
}

#[test]
fn an_svg_whose_effects_are_prepared_warns_about_white_strokes_only_for_the_art_it_writes() {
    let (mut s, id) = halftone_beside_a_blur();
    for (artboard, warns) in [(0, true), (1, false)] {
        assert_eq!(warns_uncut(&mut s, "document.export", json!({"format": "svg", "artboard": artboard})), warns, "artboard {artboard}");
    }
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().visible = false;
    for hidden in [true, false] {
        assert_eq!(warns_uncut(&mut s, "document.export", json!({"format": "svg", "hiddenLayers": hidden})), hidden, "hiddenLayers {hidden}");
    }
}

#[test]
fn an_svg_warns_about_white_strokes_in_a_symbol_only_when_it_is_placed() {
    use vectorcraft_doc::{Effect, NodeKind, Symbol};

    for placed in [true, false] {
        let mut s = halftone_over_the_stroke_cut_limit();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let id = doc.layers[0].children().unwrap()[0].id;
        // The blur makes an image of the dots. It is on a group around them: on the object itself it
        // would be part of the art that the dots are made from, whose white strokes are never cut out.
        let dots = doc.remove(id).unwrap();
        let mut art = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![dots], clip: false });
        art.appearance.effects.push(Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true });
        doc.symbols.push(Symbol { name: "Dots".into(), art: std::sync::Arc::new(art), dynamic: false });
        if placed {
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dots".into(), xf: craft_geom::Affine::IDENTITY });
            doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
        }
        assert_eq!(warns_uncut(&mut s, "document.export", json!({"format": "svg"})), placed, "placed {placed}");
    }
}

#[test]
fn a_legacy_ai_warns_about_white_strokes_only_for_the_objects_it_writes() {
    let mut s = halftone_over_the_stroke_cut_limit();
    let (layer, id) = {
        let layer = &s.doc().unwrap().doc.layers[0];
        (layer.id, layer.children().unwrap()[0].id)
    };
    let set = |s: &mut Session, id: NodeId, visible: bool, opacity: f32| {
        let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        (node.visible, node.opacity) = (visible, opacity);
    };
    let warned = |s: &mut Session, hidden: &str| warns_uncut(s, "file.saveCopy", json!({"format": "ai", "aiVersion": "7", "hiddenObjects": hidden}));
    assert!(warned(&mut s, "omit"), "a visible object");
    set(&mut s, id, false, 1.0);
    for (hidden, warns) in [("layer", true), ("visible", true), ("omit", false)] {
        assert_eq!(warned(&mut s, hidden), warns, "hiddenObjects {hidden}");
    }
    // A hidden layer is written with its hidden objects.
    set(&mut s, layer, false, 1.0);
    assert!(warned(&mut s, "omit"), "a hidden layer");
    // An object at opacity 0 is not written.
    set(&mut s, layer, true, 1.0);
    set(&mut s, id, true, 0.0);
    assert!(!warned(&mut s, "layer"), "opacity 0");
    // The effect of a group does not draw its hidden members.
    s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow"})).unwrap();
    for (visible, warns) in [(true, true), (false, false)] {
        set(&mut s, id, visible, 1.0);
        assert_eq!(warned(&mut s, "omit"), warns, "in a group with an effect, visible {visible}");
    }
}

#[test]
fn exports_ignore_white_strokes_in_the_dots_of_a_hidden_clipping_path() {
    use vectorcraft_doc::NodeKind;

    let (mut s, id) = halftone_beside_a_blur();
    let square = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 8, "height": 8})).unwrap();
    let square = NodeId(square["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut dots = doc.remove(id).unwrap();
    std::sync::Arc::make_mut(&mut dots).visible = false;
    let square = doc.remove(square).unwrap();
    let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![dots, square], clip: true });
    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
    assert!(!warns_uncut(&mut s, "document.export", json!({"format": "svg", "hiddenLayers": false})), "svg");
    assert!(!warns_uncut(&mut s, "file.saveCopy", json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "omit"})), "ai");
}

#[test]
fn exports_ignore_white_strokes_in_the_inline_graphics_of_hidden_clipping_type() {
    use vectorcraft_doc::{NodeKind, Symbol};

    let (mut s, id) = halftone_beside_a_blur();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let dots = std::sync::Arc::new(doc.node(id).unwrap().clone());
    doc.symbols.push(Symbol { name: "Dots".into(), art: dots, dynamic: false });
    // The dots of this hidden object are made for every export and written by none.
    doc.node_mut(id).unwrap().visible = false;
    let text = NodeId(s.execute("text.create", &json!({"x": 20, "y": 60, "text": "Clip", "size": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("text.insertInline", &json!({"id": text.0, "at": 0, "symbol": "Dots"})).unwrap();
    let square = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 40, "width": 40, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let members = vec![doc.remove(text).unwrap(), doc.remove(square).unwrap()];
    let group = Node::new(doc.alloc_id(), NodeKind::Group { children: members, clip: true });
    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
    for visible in [true, false] {
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(text).unwrap().visible = visible;
        assert_eq!(warns_uncut(&mut s, "document.export", json!({"format": "svg", "hiddenLayers": false})), visible, "svg, visible {visible}");
        let ai = json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "omit"});
        assert_eq!(warns_uncut(&mut s, "file.saveCopy", ai), visible, "ai, visible {visible}");
    }
}

#[test]
fn an_svg_tiny_warns_about_white_strokes_in_a_mask_drawn_into_an_image() {
    use vectorcraft_doc::{Effect, OpacityMask};

    let mut s = halftone_over_the_stroke_cut_limit();
    let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    let square = NodeId(s.execute("shape.rectangle", &json!({"x": 16, "y": 16, "width": 16, "height": 16})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let dots = doc.remove(id).unwrap();
    let mut masked = doc.remove(square).unwrap();
    std::sync::Arc::make_mut(&mut masked).extras_mut().mask = Some(Box::new(OpacityMask::new(Node::clone(&dots), false)));
    let mut group = Node::group(doc.alloc_id(), vec![masked]);
    group.appearance.effects.push(Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true });
    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
    for profile in ["svg11", "tiny12"] {
        assert!(warns_uncut(&mut s, "document.export", json!({"format": "svg", "profile": profile})), "{profile}");
    }
}

#[test]
fn an_svg_tiny_ignores_white_strokes_in_masks_outside_its_images() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Effect, FillLayer, NodeKind, OpacityMask, Symbol};

    // The dots on the first artboard and the blur on the second are prepared for every export. The
    // masked square on the second artboard decides.
    let (mut s, id) = halftone_beside_a_blur();
    let square = NodeId(s.execute("shape.rectangle", &json!({"x": 1100, "y": 50, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let dots = doc.node(id).unwrap().clone();
    let mut masked = doc.remove(square).unwrap();
    std::sync::Arc::make_mut(&mut masked).extras_mut().mask = Some(Box::new(OpacityMask::new(dots, false)));
    doc.symbols.push(Symbol { name: "Masked".into(), art: masked.clone(), dynamic: false });
    let layer = doc.layers[0].id;
    let group = NodeKind::Group { children: vec![masked], clip: false };
    let instance = NodeKind::SymbolInstance { symbol: "Masked".into(), xf: craft_geom::Affine::IDENTITY };
    // Only the fill of a group with a blurred fill is an image. Its members are not in it.
    for (name, kind, blurred) in [
        ("group", &group, "nothing"),
        ("group", &group, "object"),
        ("group", &group, "fill"),
        ("symbol", &instance, "nothing"),
        ("symbol", &instance, "object"),
    ] {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut art = Node::new(doc.alloc_id(), kind.clone());
        let blur = Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true };
        match blurred {
            "object" => art.appearance.effects.push(blur),
            "fill" => {
                let mut fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
                fill.effects_mut().push(blur);
                art.appearance.items.push(fill);
            }
            _ => {}
        }
        let id = art.id;
        doc.insert(Some(layer), 0, art).unwrap();
        for (profile, warns) in [("svg11", true), ("tiny12", blurred == "object")] {
            let params = json!({"format": "svg", "artboard": 1, "profile": profile});
            assert_eq!(warns_uncut(&mut s, "document.export", params), warns, "{name}, blurred {blurred}, {profile}");
        }
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).remove(id).unwrap();
    }
}

#[test]
fn an_svg_tiny_checks_a_halftone_with_the_masks_its_dots_are_made_from() {
    use vectorcraft_doc::OpacityMask;

    let (mut s, id) = halftone_beside_a_blur();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    // A masked member's white strokes are only sampled for the dots of its group, never cut out.
    let mut member = doc.node(id).unwrap().clone();
    member.id = doc.alloc_id();
    member.transform(craft_geom::Affine::translate((1080.0, 0.0)), false);
    let halftone = std::mem::take(&mut member.appearance.effects);
    let mut mask = Node::clone(&member);
    mask.id = doc.alloc_id();
    mask.appearance.items.truncate(1);
    member.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
    let mut group = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(member)]);
    group.appearance.effects = halftone;
    let group_id = group.id;
    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
    for masked in [true, false] {
        if !masked {
            let group = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(group_id).unwrap();
            std::sync::Arc::make_mut(&mut group.children_mut().unwrap()[0]).extras_mut().mask = None;
        }
        for profile in ["svg11", "tiny12"] {
            let params = json!({"format": "svg", "artboard": 1, "profile": profile});
            assert_eq!(warns_uncut(&mut s, "document.export", params), !masked, "masked {masked}, {profile}");
        }
    }
}

#[test]
fn exports_count_white_strokes_in_enabled_masks_and_hidden_symbol_roots() {
    use vectorcraft_doc::{NodeKind, OpacityMask, Symbol};

    // The dots on the first artboard are made for every export; the second one's art decides.
    let (mut s, id) = halftone_beside_a_blur();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut dots = doc.node(id).unwrap().clone();
    dots.visible = false;
    doc.symbols.push(Symbol { name: "Dots".into(), art: std::sync::Arc::new(dots.clone()), dynamic: false });
    dots.visible = true;
    let blurred = doc.layers[0].children().unwrap().iter().find(|n| n.id != id).unwrap().id;
    let layer = doc.layers[0].id;
    for (disabled, warns) in [(true, false), (false, true)] {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mask = OpacityMask { disabled, ..OpacityMask::new(dots.clone(), false) };
        doc.node_mut(blurred).unwrap().extras_mut().mask = Some(Box::new(mask));
        assert_eq!(warns_uncut(&mut s, "document.export", json!({"format": "emf", "artboard": 1})), warns, "disabled {disabled}");
    }
    // The dots are a symbol that only a disabled mask places, then one that is drawn.
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let xf = craft_geom::Affine::translate((1000.0, 0.0));
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dots".into(), xf });
    let mask = OpacityMask { disabled: true, ..OpacityMask::new(instance.clone(), false) };
    doc.node_mut(blurred).unwrap().extras_mut().mask = Some(Box::new(mask));
    assert!(!warns_uncut(&mut s, "document.export", json!({"format": "emf", "artboard": 1})), "symbol in a disabled mask");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(blurred).unwrap().extras_mut().mask = None;
    doc.insert(Some(layer), 0, instance).unwrap();
    assert!(warns_uncut(&mut s, "document.export", json!({"format": "emf", "artboard": 1})), "hidden symbol root");
}

/// PDF 1.4 has no layers, so createLayers doesn't write a hidden layer there, except in a PDF/A file
/// that a long page raises to PDF 1.6.
#[test]
fn a_pdf_warns_about_white_strokes_on_a_hidden_layer_only_when_it_writes_the_layer() {
    use vectorcraft_render::addons::halftone::UNCUT_STROKES_WARNING;

    let mut s = halftone_over_the_stroke_cut_limit();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    let mut check = |width: f64, standard: &str, compatibility: &str, warns: bool| {
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, width, 600.0);
        let p = json!({"format": "pdf", "createLayers": true, "preserveEditing": false, "standard": standard, "compatibility": compatibility});
        let result = s.execute("document.export", &p).unwrap();
        let warned = result["warnings"].as_array().is_some_and(|w| w.contains(&json!(UNCUT_STROKES_WARNING)));
        assert_eq!(warned, warns, "{standard}, PDF {compatibility}, {width} pt wide: {}", result["warnings"]);
    };
    check(800.0, "none", "1.7", true);
    check(800.0, "none", "1.4", false);
    check(800.0, "pdfA2b", "1.4", false);
    check(17_000.0, "pdfA2b", "1.4", true);
}

#[test]
fn a_web_export_warns_about_white_strokes_in_the_dots_only_for_its_slices() {
    use vectorcraft_render::addons::halftone::UNCUT_STROKES_WARNING;

    let mut s = halftone_over_the_stroke_cut_limit();
    let mut slice = |at: f64| s.execute("object.slice.create", &json!({"x": at, "y": at, "width": 60, "height": 60})).unwrap()["id"].clone();
    let (over, away) = (slice(0.0), slice(100.0));
    for (id, warns) in [(over.clone(), true), (away, false)] {
        s.execute("object.slice.select", &json!({"slices": [id.clone()]})).unwrap();
        let layout = s.execute("slice.list", &json!({})).unwrap()["slices"].as_array().unwrap().clone();
        let number = layout.iter().find(|a| a["id"] == id).unwrap()["number"].clone();
        for (command, params) in [
            ("document.exportForWeb", json!({"slices": "selected"})),
            ("document.exportForWeb.preview", json!({"slice": number})),
            ("webExport.optimizeToFileSize", json!({"desiredK": 100, "use": "currentSlice"})),
        ] {
            let result = s.execute(command, &params).unwrap();
            assert_eq!(result["warnings"].as_array().unwrap().contains(&json!(UNCUT_STROKES_WARNING)), warns, "{command}");
        }
    }
    let warned = |s: &mut Session, slices: &str| {
        let result = s.execute("document.exportForWeb", &json!({"slices": slices, "output": "html"})).unwrap();
        result["warnings"].as_array().unwrap().contains(&json!(UNCUT_STROKES_WARNING))
    };
    // A slice without an image does not show the dots.
    s.execute("object.slice.select", &json!({"slices": [over]})).unwrap();
    s.execute("object.slice.options", &json!({"kind": "noImage"})).unwrap();
    for slices in ["all", "selected"] {
        assert!(!warned(&mut s, slices), "{slices}");
    }
    // Without slices the image shows them.
    assert!(warned(&mut s, "none"));
}

#[test]
fn a_web_export_gives_no_warning_about_white_strokes_on_a_template_layer() {
    use vectorcraft_render::addons::halftone::UNCUT_STROKES_WARNING;

    let mut s = halftone_over_the_stroke_cut_limit();
    let halftone = s.doc().unwrap().doc.layers[0].children().unwrap()[0].appearance.clone();
    let layer = s.execute("layer.new", &json!({"name": "Trace"})).unwrap()["id"].clone();
    let copy = s.execute("shape.rectangle", &json!({"x": 120, "y": 120, "width": 8, "height": 8})).unwrap()["id"].as_u64().unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(copy)).unwrap().appearance = halftone;
    let slice = s.execute("object.slice.create", &json!({"x": 100, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
    for template in [false, true] {
        s.execute("layer.setProps", &json!({"id": layer, "template": template})).unwrap();
        s.execute("object.slice.select", &json!({"slices": [slice]})).unwrap();
        let result = s.execute("document.exportForWeb", &json!({"slices": "selected"})).unwrap();
        assert_eq!(result["warnings"].as_array().unwrap().contains(&json!(UNCUT_STROKES_WARNING)), !template);
    }
}

/// The dot path Vector Halftone makes from a gray square with `params`.
fn dots_of(params: serde_json::Value) -> craft_geom::PathData {
    let mut s = session();
    red_rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
    let r = s.execute("object.vectorHalftone", &params).unwrap();
    let g = node(&s, NodeId(r["id"].as_u64().unwrap()));
    g.children().unwrap()[0].path_data().unwrap().clone()
}

#[test]
fn halftone_styles_set_the_shape_and_angle_unless_given() {
    assert_eq!(dots_of(json!({"frequency": 18, "style": "gridDots"})), dots_of(json!({"frequency": 18, "shape": "circle", "angle": 0})));
    assert_eq!(dots_of(json!({"frequency": 18, "style": "gridAngle"})), dots_of(json!({"frequency": 18, "shape": "euclidean", "angle": 45})));
    assert_eq!(dots_of(json!({"frequency": 18, "style": "grid"})), dots_of(json!({"frequency": 18, "shape": "euclidean", "angle": 0})));
    assert_ne!(dots_of(json!({"frequency": 18, "style": "grid"})), dots_of(json!({"frequency": 18})));
    // A given shape or angle wins over the style's.
    assert_eq!(dots_of(json!({"frequency": 18, "style": "grid", "shape": "circle"})), dots_of(json!({"frequency": 18, "angle": 0})));
    assert_ne!(dots_of(json!({"frequency": 18, "style": "grid", "shape": "circle"})), dots_of(json!({"frequency": 18, "style": "grid"})));
    assert_eq!(dots_of(json!({"frequency": 18, "style": "gridDots", "angle": 45})), dots_of(json!({"frequency": 18, "style": "gridDotsAngle"})));
    assert_eq!(dots_of(json!({"frequency": 18, "style": "mergingDots"})), dots_of(json!({"frequency": 18, "shape": "merging", "angle": 0})));
    assert_eq!(dots_of(json!({"frequency": 18, "style": "mergingDotsAngle"})), dots_of(json!({"frequency": 18, "shape": "merging", "angle": 45})));
    // An unknown style is refused and leaves the document as it was.
    let mut s = session();
    red_rect(&mut s);
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("object.vectorHalftone", &json!({"style": "checker"})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
}

/// The styles for the other dot shapes draw the dots of the shape and angle they name.
#[test]
fn halftone_shape_styles_draw_their_shape_and_angle() {
    for (style, shape, angle) in
        [("gridSquares", "square", 0), ("gridDiamondsAngle", "diamond", 45), ("gridLines", "line", 0), ("gridChainsAngle", "elliptical", 45)]
    {
        let named = dots_of(json!({"frequency": 18, "style": style}));
        assert_eq!(named, dots_of(json!({"frequency": 18, "shape": shape, "angle": angle})), "{style}");
        assert_ne!(named, dots_of(json!({"frequency": 18, "shape": shape, "angle": 45 - angle})), "{style}: the angle matters");
    }
    // The error names the new styles.
    let mut s = session();
    red_rect(&mut s);
    let err = s.execute("object.vectorHalftone", &json!({"style": "gridSquare"})).unwrap_err().to_string();
    assert!(err.contains("gridSquaresAngle") && err.contains("gridChains"), "{err}");
}

#[test]
fn halftone_refuses_null_and_non_string_styles() {
    for style in [json!(null), json!(42), json!(true), json!([]), json!({})] {
        let mut s = session();
        red_rect(&mut s);
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let result = s.execute("object.vectorHalftone", &json!({"style": style}));
        assert!(matches!(result, Err(EngineError::BadParams { .. })), "{style}: {result:?}");
        assert_eq!(s.doc().unwrap().doc, before, "{style}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{style}");
    }
    assert_eq!(dots_of(json!({"style": "custom"})), dots_of(json!({})));
}

/// The live effect refuses an unknown style when applied or edited, and leaves the document as it
/// was; a known style in another letter case is taken.
#[test]
fn halftone_effect_refuses_an_unknown_style() {
    const HALFTONE: &str = "addon.color.halftone";
    let mut s = session();
    let id = red_rect(&mut s);
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("effect.apply", &json!({"effect": HALFTONE, "params": {"style": "gridDot"}})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("effect.apply", &json!({"effect": HALFTONE, "params": {"style": "GRIDDOTS"}})).unwrap();
    let applied = s.doc().unwrap().doc.clone();
    let err = s.execute("effect.setParams", &json!({"index": 0, "params": {"style": "gridDot"}})).unwrap_err().to_string();
    assert!(err.contains("gridDiamondsAngle"), "{err}");
    assert_eq!(s.doc().unwrap().doc, applied);
    s.execute("effect.setParams", &json!({"index": 0, "params": {"style": "custom"}})).unwrap();
    // The styles for the other shapes are taken too, in any letter case.
    s.execute("effect.setParams", &json!({"index": 0, "params": {"style": "GRIDLINESANGLE"}})).unwrap();
    assert_eq!(node(&s, id).appearance.effects[0].params["style"], json!("GRIDLINESANGLE"));
    // The Merging Dots styles are taken too.
    s.execute("effect.setParams", &json!({"index": 0, "params": {"style": "MergingDots"}})).unwrap();
    let mut s = session();
    red_rect(&mut s);
    s.execute("effect.apply", &json!({"effect": HALFTONE, "params": {"style": "mergingDotsAngle"}})).unwrap();
}

/// Hybrid screening changes the dots of light art; an unknown screening or a smallest dot out of
/// range is refused by the command and by the live effect, and leaves the document as it was.
#[test]
fn halftone_takes_hybrid_screening_and_refuses_bad_values() {
    let light = |params: serde_json::Value| {
        let mut s = session();
        red_rect(&mut s);
        s.execute("paint.setFill", &json!({"color": "#f2f2f2"})).unwrap();
        let r = s.execute("object.vectorHalftone", &params).unwrap();
        node(&s, NodeId(r["id"].as_u64().unwrap())).children().unwrap()[0].path_data().unwrap().clone()
    };
    let am = light(json!({"frequency": 18}));
    assert_eq!(light(json!({"frequency": 18, "screening": "AM"})), am);
    let hybrid = light(json!({"frequency": 18, "screening": "hybrid", "minDot": 12}));
    assert!(hybrid.subpaths.len() < am.subpaths.len(), "{} dots for {}", hybrid.subpaths.len(), am.subpaths.len());
    for bad in [
        json!({"screening": "fm"}),
        json!({"screening": "fm", "minDot": null}),
        json!({"screening": 1}),
        json!({"screening": true}),
        json!({"screening": "hybrid", "minDot": 0.5}),
        json!({"screening": "hybrid", "minDot": 21}),
        json!({"minDot": "10"}),
        json!({"minDot": true}),
        json!({"minDot": []}),
        json!({"minDot": {}}),
        json!({"screening": []}),
        json!({"screening": {}}),
        json!({"minDot": 21}),
        json!({"screening": "am", "minDot": 0.5}),
    ] {
        let mut s = session();
        let id = red_rect(&mut s);
        let before = s.doc().unwrap().doc.clone();
        assert!(matches!(s.execute("object.vectorHalftone", &bad), Err(EngineError::BadParams { .. })), "{bad}");
        assert!(s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": bad})).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().doc, before, "{bad} changed the document");
        s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"screening": "hybrid"}})).unwrap();
        let applied = s.doc().unwrap().doc.clone();
        assert!(s.execute("effect.setParams", &json!({"index": 0, "params": bad})).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().doc, applied, "{bad} changed the effect");
        assert_eq!(node(&s, id).appearance.effects[0].params["screening"], json!("hybrid"));
    }
}

/// Scattered screening follows its spread and seed and not the shape or the angle; the command and
/// the live effect refuse settings out of range, given with any screening, and leave the document as
/// it was; a saved effect draws the same dots after it is opened again.
#[test]
fn halftone_takes_scattered_screening_and_refuses_bad_values() {
    let scattered = dots_of(json!({"frequency": 18, "screening": "scattered"}));
    let defaults = json!({"frequency": 18, "screening": "Scattered", "spread": 50, "seed": 0, "shape": "square", "angle": 10});
    assert_eq!(dots_of(defaults), scattered);
    assert_eq!(dots_of(json!({"frequency": 18, "screening": "scattered", "spread": null, "seed": null})), scattered);
    let mut s = session();
    let id = red_rect(&mut s);
    let nulls = json!({"screening": "scattered", "spread": null, "seed": null});
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": nulls})).unwrap();
    let applied = vectorcraft_render::effects::addons::halftone::Halftone::of(&node(&s, id)).unwrap().screening;
    assert_eq!(applied, vectorcraft_render::effects::addons::halftone::Screening::Scattered { spread: 0.5, seed: 0 });
    s.execute("effect.setParams", &json!({"index": 0, "params": {"spread": 70, "seed": 12}})).unwrap();
    let changed = vectorcraft_render::effects::addons::halftone::Halftone::of(&node(&s, id)).unwrap().screening;
    assert_eq!(changed, vectorcraft_render::effects::addons::halftone::Screening::Scattered { spread: 0.7, seed: 12 });
    s.execute("effect.setParams", &json!({"index": 0, "params": nulls})).unwrap();
    let live = vectorcraft_render::effects::addons::halftone::Halftone::of(&node(&s, id)).unwrap().screening;
    assert_eq!(live, vectorcraft_render::effects::addons::halftone::Screening::Scattered { spread: 0.5, seed: 0 });
    assert_ne!(dots_of(json!({"frequency": 18})), scattered);
    assert_ne!(dots_of(json!({"frequency": 18, "screening": "scattered", "seed": 1})), scattered);
    assert_ne!(dots_of(json!({"frequency": 18, "screening": "scattered", "spread": 90})), scattered);
    for bad in [
        json!({"screening": "scattered", "spread": 100.5}),
        json!({"screening": "scattered", "spread": "50"}),
        json!({"screening": "am", "spread": -1}),
        json!({"screening": "scattered", "seed": 1.5}),
        json!({"screening": "scattered", "seed": -1}),
        json!({"screening": "scattered", "seed": 1_000_000}),
        json!({"seed": "1"}),
    ] {
        let mut s = session();
        let id = red_rect(&mut s);
        let before = s.doc().unwrap().doc.clone();
        assert!(matches!(s.execute("object.vectorHalftone", &bad), Err(EngineError::BadParams { .. })), "{bad}");
        assert!(s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": bad})).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().doc, before, "{bad} changed the document");
        s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"screening": "scattered"}})).unwrap();
        let applied = s.doc().unwrap().doc.clone();
        assert!(s.execute("effect.setParams", &json!({"index": 0, "params": bad})).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().doc, applied, "{bad} changed the effect");
        assert_eq!(node(&s, id).appearance.effects[0].params["screening"], json!("scattered"));
    }
}

/// A live scattered halftone keeps its settings in a saved file and expands to the same dots when
/// the file is opened again.
#[test]
fn scattered_halftone_draws_the_same_dots_after_reopening() {
    use vectorcraft_render::effects::addons::halftone::halftone_art;
    let mut s = session();
    let id = red_rect(&mut s);
    let params = json!({"frequency": 18, "screening": "scattered", "spread": 70, "seed": 12, "mode": "cmyk"});
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": params})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let art = |d: &vectorcraft_doc::Document| halftone_art(d, d.node(id).unwrap()).expect("dots");
    let dots = art(doc);
    assert!(dots.children().is_some_and(|c| c.len() == 2), "magenta and yellow");
    let reopened = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(reopened.node(id).unwrap().appearance.effects, doc.node(id).unwrap().appearance.effects);
    assert_eq!(art(&reopened), dots);
}

/// Null screening values use their defaults when applying and editing a live effect.
#[test]
fn halftone_effect_null_screening_uses_defaults() {
    use vectorcraft_render::effects::addons::halftone::{Halftone, Screening};
    for params in
        [json!({"screening": "hybrid", "minDot": null}), json!({"screening": null, "minDot": null}), json!({"screening": null, "minDot": 12})]
    {
        let mut s = session();
        let id = red_rect(&mut s);
        s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": params})).unwrap();
        let screening = |s: &Session| Halftone::of(&node(s, id)).unwrap().screening;
        let expected = if params["screening"] == "hybrid" { Screening::Hybrid { min_dot: 0.1 } } else { Screening::Am };
        assert_eq!(screening(&s), expected, "apply {params}");
        s.execute("effect.setParams", &json!({"index": 0, "params": {"screening": "hybrid", "minDot": 20}})).unwrap();
        s.execute("effect.setParams", &json!({"index": 0, "params": params})).unwrap();
        assert_eq!(screening(&s), expected, "setParams {params}");
        // Other numeric fields still reject null before any edit.
        let before = s.doc().unwrap().doc.clone();
        assert!(s.execute("effect.setParams", &json!({"index": 0, "params": {"frequency": null}})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn halftone_refuses_a_param_of_the_wrong_type() {
    for bad in [
        json!({"frequency": "60"}),
        json!({"angle": "30"}),
        json!({"shape": 1}),
        json!({"mode": true}),
        json!({"invert": "true"}),
        json!({"clip": "false"}),
        json!({"keepOriginal": 1}),
        json!({"color": 0}),
    ] {
        let mut s = session();
        let id = red_rect(&mut s);
        let before = s.doc().unwrap().doc.clone();
        assert!(s.execute("object.vectorHalftone", &bad).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().doc, before, "{bad} changed the document");
        assert!(s.doc().unwrap().doc.node(id).is_some());
    }
    // A null is refused; every value left out takes its default.
    let mut s = session();
    red_rect(&mut s);
    assert!(s.execute("object.vectorHalftone", &json!({"frequency": null})).is_err());
    assert!(s.execute("object.vectorHalftone", &json!({})).is_ok());
    // Saved steps still accept null optional values as defaults.
    let p = json!({"frequency": null, "angle": null, "shape": null, "mode": null, "color": null, "invert": null, "clip": null, "keepOriginal": null, "screening": null, "minDot": null});
    assert!(s.replay("object.vectorHalftone", &p).is_ok());
}

/// A hole smaller than one cell stays clear in both forms of halftone output. Disabling
/// Clip to Art fills it, which confirms that the source samples alone cannot preserve it.
#[test]
fn halftone_keeps_a_compound_hole_inside_one_cell() {
    use craft_geom::hit::fill_contains;
    use craft_geom::{FillRule, PathData, Point, Rect, shapes};
    for live in [false, true] {
        for clip in [false, true] {
            for rule in [FillRule::EvenOdd, FillRule::NonZero] {
                let mut s = session();
                let id = red_rect(&mut s);
                s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
                let mut outline = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)).to_bezpath();
                let hole = shapes::rectangle(Rect::new(41.2, 41.2, 41.4, 41.4)).to_bezpath();
                outline.extend(if rule == FillRule::NonZero { hole.reverse_subpaths() } else { hole });
                std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().kind =
                    NodeKind::Path { path: PathData::from_bezpath(&outline), rule, live: None, clipping: false, guide: false };
                let params = json!({"shape": "merging", "frequency": 18, "angle": 0, "clip": clip});
                let g = if live {
                    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": params})).unwrap();
                    let d = &s.doc().unwrap().doc;
                    vectorcraft_render::addons::halftone::art(d, d.node(id).unwrap()).unwrap()
                } else {
                    let result = s.execute("object.vectorHalftone", &params).unwrap();
                    node(&s, NodeId(result["id"].as_u64().unwrap()))
                };
                let paths: Vec<_> = g.children().unwrap().iter().filter_map(|n| n.path_data()).collect();
                assert!(!paths.is_empty());
                let covered = |p| paths.iter().any(|path| fill_contains(&path.to_bezpath(), FillRule::NonZero, p));
                assert_eq!(covered(Point::new(41.3, 41.3)), !clip, "live {live}, clip {clip}, {rule:?}");
                assert!(covered(Point::new(42.0, 42.0)), "the surrounding ink stays");
            }
        }
    }
}

/// Euclidean and Elliptical cells just below half tone with corners past it (where a 45% gray meets
/// a 60% one, on a screen turned 45°) become paths with no overlapping parts, through Object ›
/// Vector Halftone and through Expand Appearance of the live effect: no two parts of a path cover
/// each other, no two holes do, and each path's parts less its holes add up to the area it fills.
#[test]
fn halftone_paths_to_edit_have_no_overlapping_parts() {
    use craft_geom::{FillRule, PathData, Rect, Shape, shapes};
    use craft_pathops::BoolOp;
    let no_overlaps = |g: &vectorcraft_doc::Node, what: &str| {
        let paths: Vec<_> = g.children().unwrap().iter().filter_map(|n| n.path_data().cloned()).collect();
        assert!(!paths.is_empty(), "{what}");
        for path in paths {
            // A hole runs the other way round from the parts around it. The parts that run one
            // way must not cover each other, nor must the holes. The path then fills the parts
            // less the holes plus twice any hole area outside the parts, so the parts less the
            // holes add up to the area the path fills only when every hole lies inside ink.
            let page = shapes::rectangle(Rect::new(-100.0, -100.0, 300.0, 300.0));
            let filled = |path: &PathData| {
                craft_pathops::boolean(path, FillRule::NonZero, &page, FillRule::NonZero, BoolOp::Intersect).to_bezpath().area().abs()
            };
            let largest = path.subpaths.iter().map(|s| s.area()).fold(0.0_f64, |a, b| if b.abs() > a.abs() { b } else { a });
            let (outer, holes): (Vec<_>, Vec<_>) = path.subpaths.iter().cloned().partition(|s| s.area().signum() == largest.signum());
            for (kind, subpaths) in [("parts", outer), ("holes", holes)] {
                let sum: f64 = subpaths.iter().map(|s| s.area().abs()).sum();
                let covered = if subpaths.is_empty() { 0.0 } else { filled(&PathData::new(subpaths)) };
                assert!((sum - covered).abs() < 1e-3 * sum.max(1.0), "{what}: {kind} of {sum} cover {covered}");
            }
            let parts = largest.signum() * path.subpaths.iter().map(|s| s.area()).sum::<f64>();
            let fill = filled(&path);
            assert!(fill > 0.0 && (parts - fill).abs() < 1e-3 * fill, "{what}: parts less holes {parts} for a fill of {fill}");
        }
    };
    for shape in ["euclidean", "elliptical"] {
        for live in [false, true] {
            let mut s = session();
            let mut ids = vec![];
            for (x, gray) in [(20, "#8c8c8c"), (60, "#666666")] {
                let r = s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 40, "height": 60})).unwrap();
                ids.push(r["id"].as_u64().unwrap());
                s.execute("paint.setFill", &json!({"color": gray})).unwrap();
                s.execute("paint.setStroke", &json!({"none": true})).unwrap();
            }
            let g = NodeId(s.execute("object.group", &json!({"ids": ids})).unwrap()["id"].as_u64().unwrap());
            let params = json!({"shape": shape, "frequency": 18, "angle": 45, "clip": false});
            let dots = if live {
                s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": params})).unwrap();
                s.execute("effect.expandAppearance", &json!({})).unwrap();
                node(&s, g)
            } else {
                let r = s.execute("object.vectorHalftone", &params).unwrap();
                node(&s, NodeId(r["id"].as_u64().unwrap()))
            };
            no_overlaps(&dots, &format!("{shape}, live {live}"));
        }
    }
}

/// The ink screens of red art in CMYK (magenta and yellow) with `params` over 18 lpi square dots,
/// as their fill colors and paths.
fn cmyk_inks_of(params: serde_json::Value) -> Vec<(String, craft_geom::PathData)> {
    let mut s = session();
    red_rect(&mut s);
    let mut p = json!({"frequency": 18, "mode": "cmyk", "shape": "square"});
    if let (Some(p), Some(given)) = (p.as_object_mut(), params.as_object()) {
        p.extend(given.clone());
    }
    let r = s.execute("object.vectorHalftone", &p).unwrap();
    let g = node(&s, NodeId(r["id"].as_u64().unwrap()));
    g.children().unwrap().iter().map(|c| (fill_hex(c), c.path_data().unwrap().clone())).collect()
}

#[test]
fn halftone_cmyk_inks_take_their_own_angles_and_can_be_hidden() {
    let classic = cmyk_inks_of(json!({}));
    assert_eq!(classic.len(), 2, "red art has magenta and yellow screens");
    let given = json!({"cyanAngle": -30, "magentaAngle": 30, "yellowAngle": -45, "blackAngle": 0, "cyanVisible": true, "blackVisible": true});
    assert_eq!(cmyk_inks_of(given), classic, "the default ink angles are the classic ones");
    // Magenta turned level: its dots move, yellow's stay.
    let level = cmyk_inks_of(json!({"magentaAngle": -45}));
    assert_eq!(level.len(), 2);
    assert_eq!(level[0], classic[0], "yellow keeps its screen");
    assert_ne!(level[1].1, classic[1].1, "magenta's screen turned");
    // The ink angle counts from the screen angle.
    assert_eq!(cmyk_inks_of(json!({"angle": 0, "magentaAngle": 75}))[1], classic[1]);
    // A hidden ink draws no dots.
    assert_eq!(cmyk_inks_of(json!({"yellowVisible": false})), vec![classic[1].clone()], "only magenta is left");
    // With the inks the art has hidden, the refusal names the inks rather than the tone.
    let mut s = session();
    red_rect(&mut s);
    let err = s.execute("object.vectorHalftone", &json!({"mode": "cmyk", "magentaVisible": false, "yellowVisible": false})).unwrap_err();
    assert!(err.to_string().contains("the shown inks have no dots"), "{err}");
    // A white stroke that would be left alone does not hide that.
    s.execute("paint.setStroke", &json!({"color": "#ffffff"})).unwrap();
    let err = s.execute("object.vectorHalftone", &json!({"mode": "cmyk", "magentaVisible": false, "yellowVisible": false})).unwrap_err();
    assert!(err.to_string().contains("the shown inks have no dots"), "{err}");
    // Art with no ink on any screen is too light, whichever inks are hidden.
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    let err = s.execute("object.vectorHalftone", &json!({"mode": "cmyk", "magentaVisible": false})).unwrap_err();
    assert!(err.to_string().contains("too light for any dots"), "{err}");
}

/// `effect.setParams` with the values a live halftone already has, its ink defaults included, is no
/// edit and records no undo step; a changed ink is one.
#[test]
fn halftone_unchanged_ink_settings_record_no_undo_step() {
    let mut s = session();
    let id = red_rect(&mut s);
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"mode": "cmyk", "magentaAngle": 15}})).unwrap();
    let applied = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for same in [json!({"blackVisible": true}), json!({"magentaAngle": 15.0, "cyanAngle": -30}), json!({"frequency": 20, "mode": "cmyk"})] {
        let r = s.execute("effect.setParams", &json!({"index": 0, "params": same})).unwrap();
        assert_eq!(r["ids"], json!([]), "{same}");
        assert_eq!(s.doc().unwrap().doc, applied, "{same} changed the effect");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{same} recorded an undo step");
    }
    // The visibility the effect already has is no change either.
    s.execute("effect.setParams", &json!({"index": 0, "visible": true, "params": {"blackVisible": true}})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "repeating the effect's visibility recorded an undo step");
    s.execute("effect.setParams", &json!({"index": 0, "params": {"blackVisible": false}})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    // A file can store the angle as text and the switch as a number: they are the values that are drawn too.
    let stored = &mut std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.effects[0].params;
    stored["magentaAngle"] = json!("15 deg");
    stored["blackVisible"] = json!(0);
    let loaded = s.doc().unwrap().doc.clone();
    let r = s.execute("effect.setParams", &json!({"index": 0, "params": {"magentaAngle": 15, "blackVisible": false}})).unwrap();
    assert_eq!((r["ids"].clone(), s.doc().unwrap().history.undo.len()), (json!([]), undo + 1));
    assert_eq!(s.doc().unwrap().doc, loaded, "the stored values stay");
    // An edit of another value is not refused for the stored switch.
    s.execute("effect.setParams", &json!({"index": 0, "params": {"frequency": 30}})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2);
}

#[test]
fn halftone_inks_refuse_bad_values_and_all_four_hidden() {
    let mut hidden = json!({"mode": "cmyk", "cyanVisible": false, "magentaVisible": false, "yellowVisible": false, "blackVisible": false});
    for bad in
        [hidden.clone(), json!({"cyanAngle": "10"}), json!({"magentaVisible": 1}), json!({"blackAngle": null}), json!({"yellowVisible": "false"})]
    {
        let mut s = session();
        red_rect(&mut s);
        let before = s.doc().unwrap().doc.clone();
        assert!(matches!(s.execute("object.vectorHalftone", &bad), Err(EngineError::BadParams { .. })), "{bad}");
        assert!(s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": bad})).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().doc, before, "{bad} changed the document");
    }
    // A CMYK edit cannot hide the last visible ink.
    let mut s = session();
    let id = red_rect(&mut s);
    let three = json!({"mode": "CmYk", "cyanVisible": false, "magentaVisible": false, "yellowVisible": false});
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": three})).unwrap();
    let applied = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let err = s.execute("effect.setParams", &json!({"index": 0, "params": {"blackVisible": false}})).unwrap_err();
    assert!(matches!(err, EngineError::BadParams { .. }), "{err}");
    assert_eq!(s.doc().unwrap().doc, applied, "the refused edit changed the effect");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "the refused edit recorded an undo step");
    // An edit with an ink value of the wrong type is refused too.
    for bad in [json!({"cyanAngle": "10"}), json!({"magentaVisible": 1})] {
        let err = s.execute("effect.setParams", &json!({"index": 0, "params": bad})).unwrap_err();
        assert!(matches!(err, EngineError::BadParams { .. }), "{bad}: {err}");
        assert_eq!(s.doc().unwrap().doc, applied, "{bad} changed the effect");
    }
    // Showing another ink in the same edit lets black be hidden.
    s.execute("effect.setParams", &json!({"index": 0, "params": {"blackVisible": false, "magentaVisible": true}})).unwrap();
    let inks = vectorcraft_render::effects::addons::halftone::Halftone::of(&node(&s, id)).unwrap().inks;
    assert_eq!(inks.map(|i| i.visible), [false, true, false, false]);

    // Mono screens read no inks, so all four may be hidden; switching such an effect to CMYK is refused.
    hidden["mode"] = json!("mono");
    let mut mono = session();
    red_rect(&mut mono);
    mono.execute("object.vectorHalftone", &hidden).unwrap();
    red_rect(&mut mono);
    mono.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": hidden})).unwrap();

    s.execute("effect.setParams", &json!({"index": 0, "params": hidden})).unwrap();
    let mono_effect = vectorcraft_render::effects::addons::halftone::Halftone::of(&node(&s, id)).unwrap();
    assert!(mono_effect.mono && mono_effect.inks.iter().all(|ink| !ink.visible));
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let err = s.execute("effect.setParams", &json!({"index": 0, "params": {"mode": "CmYk"}})).unwrap_err();
    assert!(matches!(err, EngineError::BadParams { .. }), "{err}");
    assert!(err.to_string().contains("at least one of cyanVisible"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before, "the refused mode change changed the effect");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "the refused mode change recorded an undo step");
}

/// A stored CMYK halftone with every ink hidden, which the commands refuse and the effect draws
/// with all four inks, takes edits: the inks an edit leaves out are stored as shown.
#[test]
fn halftone_edits_of_stored_cmyk_with_every_ink_hidden_show_the_inks_left_out() {
    use vectorcraft_render::effects::addons::halftone::Halftone;
    // A file can store the switch as a number.
    for (off, edit, want) in [
        (json!(false), json!({"frequency": 30}), [true, true, true, true]),
        (json!(false), json!({"cyanVisible": false}), [false, true, true, true]),
        (json!(false), json!({"magentaVisible": true, "blackVisible": false}), [true, true, true, false]),
        (json!(0), json!({"cyanVisible": false}), [false, true, true, true]),
    ] {
        let hidden = json!({"mode": "cmyk", "cyanVisible": off, "magentaVisible": off, "yellowVisible": off, "blackVisible": off});
        let mut s = session();
        let id = red_rect(&mut s);
        s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"mode": "cmyk"}})).unwrap();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.effects[0].params = hidden;
        s.execute("effect.setParams", &json!({"index": 0, "params": edit})).unwrap_or_else(|e| panic!("{edit}: {e}"));
        let inks = Halftone::of(&node(&s, id)).unwrap().inks;
        assert_eq!(inks.map(|i| i.visible), want, "{edit}");
    }
}

/// Repeating a value of a stored CMYK halftone with every ink hidden, or showing an ink that it draws anyway, changes
/// nothing: no undo step, and the stored settings stay.
#[test]
fn repeating_a_value_of_stored_cmyk_with_every_ink_hidden_records_no_step() {
    let hidden =
        json!({"mode": "cmyk", "frequency": 30, "cyanVisible": false, "magentaVisible": false, "yellowVisible": false, "blackVisible": false});
    let mut s = session();
    let id = red_rect(&mut s);
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"mode": "cmyk"}})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.effects[0].params = hidden.clone();
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let n = steps(&s);
    for same in [json!({"frequency": 30}), json!({"cyanVisible": true})] {
        s.execute("effect.setParams", &json!({"index": 0, "params": same})).unwrap();
        assert_eq!((steps(&s), &node(&s, id).appearance.effects[0].params), (n, &hidden), "{same}");
    }
    s.execute("effect.setParams", &json!({"index": 0, "params": {"cyanVisible": false}})).unwrap();
    assert_eq!(steps(&s), n + 1, "hiding an ink that is drawn is a change");
}

/// `effect.setParams` with `params: {}` and a `visible` across several effects keeps the stored inks
/// of an effect whose visibility it leaves as it was, while it shows another one.
#[test]
fn halftone_visibility_edit_of_several_effects_keeps_inks_of_an_effect_it_leaves_as_it_was() {
    let hidden = json!({"mode": "cmyk", "cyanVisible": false, "magentaVisible": false, "yellowVisible": false, "blackVisible": false});
    let mut s = session();
    let shown = red_rect(&mut s);
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"mode": "cmyk"}})).unwrap();
    let off = red_rect(&mut s);
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"mode": "cmyk"}})).unwrap();
    {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(shown).unwrap().appearance.effects[0].params = hidden.clone();
        doc.node_mut(off).unwrap().appearance.effects[0].visible = false;
    }
    s.execute("select.set", &json!({"ids": [shown.0, off.0]})).unwrap();
    s.execute("effect.setParams", &json!({"index": 0, "visible": true, "params": {}})).unwrap();
    assert!(node(&s, off).appearance.effects[0].visible, "the hidden effect is shown");
    assert_eq!(node(&s, shown).appearance.effects[0].params, hidden, "the stored inks of the effect already shown changed");
}
