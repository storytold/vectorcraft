//! Repeater command refusals, boundary roles, and atomic option updates.

use craft_geom::Affine;
use serde_json::{Value, json};
use std::sync::Arc;
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_engine::{Session, UiRequest, ViewInfo};
use vectorcraft_tools::{PointerEvent, PointerKind};

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
    s
}
fn id_of(value: &Value) -> NodeId {
    NodeId(value["id"].as_u64().unwrap())
}
fn rect(s: &mut Session, x: f64, y: f64, width: f64, height: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x":x,"y":y,"width":width,"height":height})).unwrap())
}
fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids":ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
}
fn shapes(s: &mut Session) -> (NodeId, NodeId) {
    let boundary = rect(s, 0.0, 0.0, 100.0, 100.0);
    let art = rect(s, 0.0, 0.0, 10.0, 10.0);
    select(s, &[boundary, art]);
    (boundary, art)
}
fn info(s: &mut Session) -> Value {
    s.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0].clone()
}
fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn repeater_review_duplicate_ids_change_one_repeater_once() {
    let mut s = session();
    shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let before = undo_steps(&s);
    assert_eq!(s.execute("object.repeater.options", &json!({"ids":[id.0,id.0],"extentW":30})).unwrap()["changed"], json!(1));
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(s.execute("object.repeater.options", &json!({"ids":[id.0,id.0],"extentW":30})).unwrap()["changed"], json!(0));
    assert!(s.execute("object.repeater.options", &json!({"ids":[id.0,999999],"extentW":40})).is_err());
    assert_eq!(info(&mut s)["extentW"], json!(30.0));
}

#[test]
fn repeater_review_boundary_cannot_move_or_be_removed_before_release() {
    let mut s = session();
    let (boundary, shape) = shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let layer = s.doc().unwrap().doc.layers[0].id;
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let extra = d.alloc_id();
        let node = vectorcraft_doc::Node::path(
            extra,
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 2.0, 2.0)),
            vectorcraft_doc::Appearance::default_art(),
        );
        d.insert(Some(id), usize::MAX, node).unwrap();
        d.move_node(extra, Some(id), usize::MAX).unwrap();
        let NodeKind::Repeat(spec) = &d.node(id).unwrap().kind else { panic!("a Repeater") };
        assert_eq!(spec.boundary().unwrap().id, boundary);
        assert!(d.remove(boundary).is_err());
    }
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("node.move", &json!({"id":boundary.0,"parent":layer.0})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(info(&mut s)["boundary"], json!(boundary.0));
    assert!(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).remove_many(&[boundary]).is_err());
    assert!(s.execute("node.move", &json!({"id":shape.0,"parent":layer.0})).is_ok());
    select(&mut s, &[id]);
    s.execute("object.repeat.release", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(boundary).is_some());
}

#[test]
fn repeater_review_make_and_options_reject_overflow_without_an_undo_step() {
    let mut s = session();
    let b = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let a = rect(&mut s, 0.0, 0.0, 1.0, 1.0);
    select(&mut s, &[a, b]);
    let before = undo_steps(&s);
    let bad = json!({"extentW":1e308,"extentH":1e308,"content":1000,"spaceX":0,"spaceY":0,"fixedTileCount":true});
    assert!(s.execute("object.repeater.make", &bad).is_err());
    assert_eq!(undo_steps(&s), before);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let before = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &bad).is_err());
    assert_eq!(undo_steps(&s), before);
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}

#[test]
fn repeater_review_make_validates_filled_area_and_final_frame() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    *std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(boundary).unwrap() = vectorcraft_doc::Node::path(
        boundary,
        craft_geom::shapes::line(craft_geom::Point::ZERO, craft_geom::Point::new(80.0, 80.0)),
        vectorcraft_doc::Appearance::default_art(),
    );
    let before = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &json!({"boundary": boundary.0})).is_err());
    assert_eq!(undo_steps(&s), before);
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 1e-10, 10.0);
    let source = rect(&mut s, 20.0, 0.0, 1.0, 1.0);
    select(&mut s, &[boundary, source]);
    s.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap();
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}

#[test]
fn repeater_review_work_limit_refuses_make_and_options_atomically() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    let mut path = craft_geom::BezPath::new();
    path.move_to((-100.0, -100.0));
    path.curve_to((-100.0, 100.0), (100.0, -100.0), (100.0, 100.0));
    path.line_to((100.01, 100.0));
    path.curve_to((100.01, -100.0), (-99.99, 100.0), (-99.99, -100.0));
    path.close_path();
    *std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(boundary).unwrap() =
        vectorcraft_doc::Node::path(boundary, craft_geom::PathData::from_bezpath(&path), vectorcraft_doc::Appearance::default_art());
    let dense = json!({"boundary":boundary.0,"extentW":0.0001,"extentH":0.0001,"spaceX":0,"spaceY":0,"clipped":false});
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &dense).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    s.execute("object.repeater.make", &json!({"boundary":boundary.0})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &dense).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}

fn render(s: &Session) -> vectorcraft_render::Rendered {
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 100, 100, Affine::IDENTITY, &Default::default())
}

#[test]
fn arrange_top_source_is_noop() {
    let mut s = session();
    let (boundary, lower) = shapes(&mut s);
    let source = rect(&mut s, 0.0, 0.0, 8.0, 8.0);
    select(&mut s, &[boundary, lower, source]);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    for ids in [vec![source], vec![source, boundary], vec![boundary]] {
        select(&mut s, &ids);
        s.execute("object.arrange.bringToFront", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_steps(&s), steps);
    }
    select(&mut s, &[lower]);
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn make_rejects_compound_parent() {
    let mut s = session();
    let (boundary, source) = shapes(&mut s);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &json!({"ids": [source.0, boundary.0], "boundary": boundary.0})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    let compound = s.doc().unwrap().selection.objects[0];
    let source = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    s.execute("object.repeater.make", &json!({"ids": [source.0, compound.0], "boundary": compound.0})).unwrap();
}

#[test]
fn nested_options_are_atomic() {
    let mut s = session();
    shapes(&mut s);
    let inner = id_of(
        &s.execute("object.repeater.make", &json!({"extentW":100,"extentH":100,"spaceX":0,"spaceY":0,"fixedTileCount":true,"content":0})).unwrap(),
    );
    let boundary = rect(&mut s, 0.0, 0.0, 200.0, 200.0);
    let outer = id_of(&s.execute("object.repeater.make", &json!({"ids":[inner.0,boundary.0],"boundary":boundary.0})).unwrap());
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &json!({"ids":[outer.0,inner.0],"clipped":false})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    s.execute("object.repeater.options", &json!({"ids":[outer.0,inner.0],"content":50})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn footer_targets_one_repeat() {
    for command in ["object.repeat.expand", "object.repeat.release"] {
        let mut s = session();
        shapes(&mut s);
        let a = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
        shapes(&mut s);
        let b = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
        select(&mut s, &[a, b]);
        let steps = undo_steps(&s);
        assert!(s.execute(command, &json!({"ids":[]})).is_err());
        assert_eq!(undo_steps(&s), steps);
        assert!(s.execute(command, &json!({"ids":"invalid"})).is_err());
        let before_b = s.doc().unwrap().doc.node(b).unwrap().clone();
        let before = s.doc().unwrap().doc.clone();
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(a).unwrap().kind else { panic!() };
        let child = spec.source[0].id;
        assert!(s.execute(command, &json!({"ids":[child.0]})).is_err());
        assert!(s.execute(command, &json!({"ids":[u64::MAX]})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        s.execute(command, &json!({"ids":[a.0, a.0]})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(b), Some(&before_b));
        assert!(!s.doc().unwrap().doc.node(a).is_some_and(|n| matches!(n.kind, NodeKind::Repeat(_))));
        s.execute("edit.undo", &json!({})).unwrap();
        select(&mut s, &[a, b]);
        s.execute(command, &json!({})).unwrap();
        for id in [a, b] {
            assert!(!s.doc().unwrap().doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Repeat(_))));
        }
    }
    let mut s = session();
    shapes(&mut s);
    let inner = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let boundary = rect(&mut s, 0.0, 0.0, 200.0, 200.0);
    let outer = id_of(&s.execute("object.repeater.make", &json!({"ids":[inner.0,boundary.0],"boundary":boundary.0})).unwrap());
    let before = s.doc().unwrap().doc.clone();
    for command in ["object.repeat.expand", "object.repeat.release"] {
        assert!(s.execute(command, &json!({"ids":[outer.0,inner.0]})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn tool_returns_to_lender() {
    let mut s = session();
    let view = ViewInfo::default();
    s.select_tool("pen", view).unwrap();
    let cmd = vectorcraft_tools::Mods { cmd: true, ..Default::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(cmd), view).unwrap();
    assert_ne!(s.tool_id(), "pen", "the press lends a selection mode");
    s.execute("object.repeater.tool", &json!({})).unwrap();
    let back = s.tool_key(vectorcraft_tools::ToolKey::Escape, vectorcraft_tools::Mods::default(), view).unwrap();
    assert_eq!(back, [UiRequest::SwitchTool("pen".into())]);
    // Choosing Repeater while it lends selection must retain its earlier return destination.
    s.execute("object.repeater.tool", &json!({})).unwrap();
    s.drop_tool_press(view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(cmd), view).unwrap();
    assert_ne!(s.tool_id(), vectorcraft_tools::repeater::ID);
    s.execute("object.repeater.tool", &json!({})).unwrap();
    let back = s.tool_key(vectorcraft_tools::ToolKey::Escape, vectorcraft_tools::Mods::default(), view).unwrap();
    assert_eq!(back, [UiRequest::SwitchTool("pen".into())]);
}

#[test]
fn backdrop_covers_fractional_last_row() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 10.35);
    s.execute("paint.setFill", &json!({"ids":[boundary.0],"color":"#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[boundary.0],"none":true})).unwrap();
    let source = rect(&mut s, 200.0, 0.0, 1.0, 1.0);
    let id = id_of(&s.execute("object.repeater.make", &json!({"ids":[source.0,boundary.0],"boundary":boundary.0,"extentW":100,"extentH":0.345,"spaceX":0,"spaceY":0,"fixedTileCount":true,"clipped":false,"colorizer":"backdropContent"})).unwrap());
    let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!() };
    let copies = spec.expand(Some(&s.doc().unwrap().doc));
    assert!(copies.len() > 2);
    let fill = copies.last().unwrap().children().unwrap()[0].appearance.fill_paint();
    let vectorcraft_doc::color::Paint::Solid { color, .. } = fill else { panic!() };
    assert!(color.to_rgba8(1.0)[0] < 10, "last row must not read outside as white");
}

#[test]
fn definition_refreshes_wrap_after_backdrop() {
    let mut s = session();
    let text =
        id_of(&s.execute("text.create", &json!({"x":0,"y":0,"text":"word ".repeat(200),"size":12,"area":{"width":100,"height":100}})).unwrap());
    let tile = rect(&mut s, 200.0, 200.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids":[tile.0],"color":"#ffffff"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[tile.0],"none":true})).unwrap();
    s.execute("object.pattern.make", &json!({"ids":[tile.0],"name":"WrapTone","edit":false})).unwrap();
    let (boundary, source) = shapes(&mut s);
    s.execute("paint.setFill", &json!({"ids":[boundary.0],"swatch":"WrapTone"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[boundary.0],"none":true})).unwrap();
    select(&mut s, &[boundary, source]);
    let r = id_of(&s.execute("object.repeater.make", &json!({"extentW":100,"extentH":100,"spaceX":0,"spaceY":0,"fixedTileCount":true,"clipped":false,"scaling":"backdropContent","scaleMin":20,"scaleMax":100})).unwrap());
    select(&mut s, &[r]);
    s.execute("object.textWrap.make", &json!({"offset":0})).unwrap();
    let wrap = |s: &Session| {
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(text).unwrap().kind else { panic!() };
        t.wrap.clone()
    };
    let before = wrap(&s);
    assert!(!before.is_empty());
    s.execute("paint.setFill", &json!({"ids":[tile.0],"color":"#000000"})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"ids":[tile.0],"name":"WrapTone"})).unwrap();
    assert_ne!(wrap(&s), before);
}

#[test]
fn symbol_color_bypasses_reuse_and_survives_export() {
    use vectorcraft_doc::color::{Color, Paint};
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.edit("Gradient symbol", |d, _| {
        let mut art = d.node(id).unwrap().clone();
        art.id = d.alloc_id();
        art.appearance.set_fill(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default()))));
        art.appearance.set_stroke(Paint::None);
        let art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Sampled".into(), art: Arc::new(art), dynamic: false });
        *d.node_mut(id).unwrap() = Node::new(id, NodeKind::SymbolInstance { symbol: "Sampled".into(), xf: Affine::IDENTITY });
        Ok(())
    })
    .unwrap();
    let mut renderer = vectorcraft_render::Renderer::new();
    let ordinary = renderer.render(&s.doc().unwrap().doc, 100, 100, Affine::IDENTITY, &Default::default());
    s.edit("Generated color", |d, _| {
        d.node_mut(id).unwrap().extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
        Ok(())
    })
    .unwrap();
    let colored = renderer.render(&s.doc().unwrap().doc, 100, 100, Affine::IDENTITY, &Default::default());
    let red = |pixel: [u8; 4]| pixel[0] > 220 && pixel[1] < 40 && pixel[2] < 40 && pixel[3] > 235;
    assert!(!red(ordinary.pixel(50, 50)));
    assert!(red(colored.pixel(50, 50)), "a generated color must not reuse ordinary gradient art");
    for format in ["svg", "pdf"] {
        let data = s.execute("document.export", &json!({"format":format,"preserveEditing":false})).unwrap()["dataBase64"].clone();
        let mut reopened = Session::new();
        reopened.execute("document.open", &json!({"name":format!("sample.{format}"),"dataBase64":data})).unwrap();
        assert!(red(render(&reopened).pixel(50, 50)), "{format} must retain the generated paint");
    }
    s.edit("Clear generated color", |d, _| {
        d.node_mut(id).unwrap().extras_mut().repeater_color = None;
        Ok(())
    })
    .unwrap();
    let restored = renderer.render(&s.doc().unwrap().doc, 100, 100, Affine::IDENTITY, &Default::default());
    assert_eq!(restored.pixels, ordinary.pixels, "generated colors must not change the symbol definition or ordinary cache");
}

#[test]
fn repeat_makers_reject_compound_destinations_atomically() {
    for command in ["object.repeat.radial", "object.repeat.grid", "object.repeat.mirror"] {
        let mut s = session();
        let (boundary, source) = shapes(&mut s);
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        let compound = s.doc().unwrap().selection.objects[0];
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        assert!(s.execute(command, &json!({"ids":[u64::MAX]})).is_err());
        assert!(s.execute(command, &json!({"ids":[source.0,boundary.0]})).is_err(), "{command}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_steps(&s), steps);
        let id = id_of(&s.execute(command, &json!({"ids":[compound.0]})).unwrap());
        let doc = &s.doc().unwrap().doc;
        assert!(matches!(doc.node(id).unwrap().kind, NodeKind::Repeat(_)));
        assert!(doc.node(id).unwrap().geometric_bounds().is_some());
    }
}

#[test]
fn generated_symbol_color_survives_materialization() {
    use vectorcraft_doc::color::{Color, Paint};
    for command in ["symbol.breakLink", "object.expand", "symbol.delete", "effect.expandAppearance"] {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        let color = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        s.edit("Generated symbol copy", |d, _| {
            let mut art = d.node(id).unwrap().clone();
            art.id = d.alloc_id();
            art.appearance.set_fill(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default()))));
            art.appearance.set_stroke(Paint::None);
            let art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
            d.symbols.push(vectorcraft_doc::Symbol { name: "Sampled".into(), art: Arc::new(art), dynamic: false });
            let inst = d.node_mut(id).unwrap();
            *inst = Node::new(id, NodeKind::SymbolInstance { symbol: "Sampled".into(), xf: Affine::IDENTITY });
            inst.extras_mut().repeater_color = Some(Box::new(color.clone()));
            Ok(())
        })
        .unwrap();
        select(&mut s, &[id]);
        if command == "effect.expandAppearance" {
            s.execute("effect.apply", &json!({"ids":[id.0],"item":null,"effect":"path.offsetPath","params":{"offset":1}})).unwrap();
        }
        let params = if command == "symbol.delete" { json!({"name":"Sampled"}) } else { json!({}) };
        s.execute(command, &params).unwrap();
        let mut fills = vec![];
        for layer in &s.doc().unwrap().doc.layers {
            layer.walk(&mut |n| {
                assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }), "{command} must materialize the instance");
                if matches!(n.kind, NodeKind::Path { .. }) {
                    fills.push(n.appearance.fill_paint());
                }
            });
        }
        assert!(!fills.is_empty(), "{command}");
        assert!(fills.iter().all(|p| p == &color), "{command}: {fills:?}");
    }
}

#[test]
fn expanded_colored_symbols_have_editable_paints() {
    use vectorcraft_doc::color::{Color, Paint};
    for dynamic in [false, true] {
        for command in ["object.repeat.expand", "object.expand"] {
            let mut s = session();
            let (boundary, source) = shapes(&mut s);
            s.execute("paint.setFill", &json!({"ids":[boundary.0],"color":"#ff0000"})).unwrap();
            s.edit("Symbol source", |d, _| {
                let mut art = d.node(source).unwrap().clone();
                art.id = d.alloc_id();
                art.appearance.set_fill(Paint::solid(Color::BLACK));
                art.appearance.set_stroke(Paint::None);
                if dynamic {
                    art.appearance.set_fill(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default()))));
                    d.symbols.push(vectorcraft_doc::Symbol { name: "Inner".into(), art: Arc::new(art), dynamic });
                    art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::IDENTITY });
                    art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                }
                d.symbols.push(vectorcraft_doc::Symbol { name: "Editable".into(), art: Arc::new(art), dynamic });
                *d.node_mut(source).unwrap() = Node::new(source, NodeKind::SymbolInstance { symbol: "Editable".into(), xf: Affine::IDENTITY });
                Ok(())
            })
            .unwrap();
            let id = id_of(&s.execute("object.repeater.make", &json!({"ids":[source.0,boundary.0],"boundary":boundary.0,"extentW":100,"extentH":100,"spaceX":0,"spaceY":0,"fixedTileCount":true,"clipped":false,"colorizer":"backdropContent"})).unwrap());
            select(&mut s, &[id]);
            let before = s.doc().unwrap().doc.clone();
            let before_pixels = render(&s).pixels;
            s.execute(command, &json!({})).unwrap();
            let mut paths = vec![];
            s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| {
                assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }), "{command}: sampled symbols must become editable art");
                if matches!(n.kind, NodeKind::Path { .. }) {
                    paths.push(n.id);
                    let color = n.appearance.fill_paint().color().unwrap().to_rgba8(1.0);
                    assert!(color[0] > 220 && color[1] < 40 && color[2] < 40);
                }
            });
            assert!(!paths.is_empty());
            assert_eq!(render(&s).pixels, before_pixels, "expansion must preserve the sampled appearance");
            let expanded = s.doc().unwrap().doc.clone();
            let ids: Vec<_> = paths.iter().map(|id| id.0).collect();
            s.execute("paint.setFill", &json!({"ids":ids,"color":"#00ff00"})).unwrap();
            assert_ne!(render(&s).pixels, before_pixels, "explicit fill edits must change the artwork");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, expanded);
            s.execute("paint.setStroke", &json!({"ids":ids,"color":"#0000ff"})).unwrap();
            assert_ne!(render(&s).pixels, before_pixels, "explicit stroke edits must change the artwork");
            assert_eq!(s.doc().unwrap().doc.symbols, before.symbols, "copy edits leave the definitions alone");
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before, "undo restores the live Repeater and its symbol link");
        }
    }
}

#[test]
fn uncolored_repeat_expansion_keeps_symbol_links() {
    let mut s = session();
    let (boundary, source) = shapes(&mut s);
    s.edit("Uncolored symbol source", |d, _| {
        let mut art = d.node(source).unwrap().clone();
        art.id = d.alloc_id();
        d.symbols.push(vectorcraft_doc::Symbol { name: "Linked".into(), art: Arc::new(art), dynamic: true });
        *d.node_mut(source).unwrap() = Node::new(source, NodeKind::SymbolInstance { symbol: "Linked".into(), xf: Affine::IDENTITY });
        Ok(())
    })
    .unwrap();
    let id = id_of(&s.execute("object.repeater.make", &json!({"ids":[source.0,boundary.0],"boundary":boundary.0,"extentW":100,"extentH":100,"spaceX":0,"spaceY":0,"fixedTileCount":true,"clipped":false})).unwrap());
    select(&mut s, &[id]);
    s.execute("object.repeat.expand", &json!({})).unwrap();
    let mut linked = false;
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| linked |= matches!(n.kind, NodeKind::SymbolInstance { .. }));
    assert!(linked, "copies without sampled colors stay linked symbols");
}
