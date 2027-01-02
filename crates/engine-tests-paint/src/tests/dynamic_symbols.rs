//! Dynamic symbols (#4938): an instance changes the appearance of objects in its symbol's art and
//! stays linked; editing the symbol keeps those changes, Reset and Break Link handle them. Direct
//! Selection picks one path, compound path or type object of an instance's art, and Fill, Stroke,
//! opacity and blend change it for that instance. Replace Symbol replaces a symbol nested in the art
//! for one instance.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Node, NodeKind, SYMBOL_VARIANTS};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::tooling::{UiRequest, ViewInfo};
use crate::*;

include!("../../../engine/src/tests/support/dynamic_symbols.rs");

fn overrides(s: &Session, id: NodeId) -> usize {
    node(s, id).extras().symbol_overrides.len()
}

const BLUE: [u8; 4] = [0, 0, 255, 255];

#[test]
fn a_dynamic_instance_paints_one_object_its_own_way_and_stays_linked() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    assert_eq!(s.execute("symbol.list", &json!({})).unwrap()["symbols"][0]["type"], "dynamic");
    let other = id(&s.execute("symbol.place", &json!({"name": "Pair", "x": 55, "y": 80})).unwrap());
    let r = s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
    assert_eq!(r["overrides"], 1);
    assert!(matches!(node(&s, inst).kind, NodeKind::SymbolInstance { .. }), "still an instance");
    assert_eq!(pixel(&s, 80, 30), RED, "the changed object");
    assert_eq!(pixel(&s, 30, 30), BLUE, "its sibling keeps the symbol's look");
    assert_eq!(overrides(&s, other), 0, "other instances keep the symbol's look");
    // The same value again records nothing.
    let undo = undo_steps(&s);
    assert_eq!(s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap()["overrides"], 1);
    assert_eq!(undo_steps(&s), undo, "no undo step");
    // A later change to the same object merges with the first; null takes one back.
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "opacity": 50})).unwrap();
    assert_eq!(node(&s, inst).extras().symbol_overrides[0].opacity, Some(0.5));
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "opacity": null})).unwrap();
    let o = node(&s, inst).extras().symbol_overrides[0].clone();
    assert!(o.opacity.is_none() && o.fill.is_some());
    // SVG export draws it too.
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(svg["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(svg.to_ascii_lowercase().contains("#ff0000") || svg.contains("rgb(255,0,0)"), "{svg}");
}

/// Instances show the first of two symbols of one name, as a file can have. When it becomes static, they drop their
/// own changes, although the second is still dynamic.
#[test]
fn changes_go_when_the_first_symbol_of_a_repeated_name_becomes_static() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
    s.edit("Repeat Symbol", |d, _| {
        let again = d.symbol("Pair").unwrap().clone();
        d.symbols.push(again);
        Ok(())
    })
    .unwrap();
    assert_eq!(overrides(&s, inst), 1);
    s.execute("symbol.options", &json!({"name": "Pair", "type": "static"})).unwrap();
    let types: Vec<bool> = s.doc().unwrap().doc.symbols.iter().filter(|symbol| symbol.name == "Pair").map(|symbol| symbol.dynamic).collect();
    assert_eq!(types, [false, true]);
    assert_eq!(overrides(&s, inst), 0);
}

/// A radial gradient given without a vector to an object selected in an instance fits that object with
/// its aspect ratio and focal point.
#[test]
fn a_gradient_without_a_vector_keeps_its_aspect_and_focal_point_on_a_selected_object() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    let gradient = json!({"kind": "radial", "aspect": 50, "focalOffset": [0.4, -0.2]});
    s.execute("paint.setFill", &json!({ "gradient": gradient })).unwrap();
    let fill = node(&s, inst).extras().symbol_overrides[0].fill.clone();
    let Some(Paint::Gradient(g)) = fill else { panic!("a gradient fill: {fill:?}") };
    let drawn = g.resolve(Rect::new(60.0, 10.0, 100.0, 50.0));
    assert_eq!(drawn.aspect, 0.5);
    assert!(drawn.focal.is_some_and(|f| f.distance(craft_geom::Point::new(88.0, 28.0)) < 1e-9), "{drawn:?}");
}

#[test]
fn static_symbols_and_bad_targets_are_refused() {
    let mut s = session();
    let inst = pair(&mut s, "static");
    let set = |s: &mut Session, p: Value| s.execute("symbol.instance.setAppearance", &p);
    assert!(set(&mut s, json!({"id": inst.0, "path": [0], "fill": "#ff0000"})).is_err(), "a static symbol");
    s.execute("symbol.options", &json!({"name": "Pair", "type": "dynamic"})).unwrap();
    for bad in [
        json!({"id": inst.0, "path": [2], "fill": "#ff0000"}),
        json!({"id": inst.0, "path": [0, 0], "fill": "#ff0000"}),
        json!({"id": inst.0, "path": [-1], "fill": "#ff0000"}),
        json!({"id": inst.0, "path": "0", "fill": "#ff0000"}),
        json!({"id": inst.0, "fill": "#ff0000"}),
        json!({"id": inst.0, "path": [0]}),
        json!({"id": inst.0, "path": [0], "blend": "sparkle"}),
        json!({"id": inst.0, "path": [0], "opacity": "half"}),
        json!({"id": inst.0, "path": [0], "fill": {}}),
    ] {
        assert!(set(&mut s, bad.clone()).is_err(), "{bad}");
    }
    let plain = square(&mut s, 120.0);
    assert!(set(&mut s, json!({"id": plain.0, "path": [], "fill": "#ff0000"})).is_err(), "not an instance");
    assert!(s.execute("symbol.options", &json!({"name": "Pair", "type": "sometimes"})).is_err());
    assert_eq!(overrides(&s, inst), 0);
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// The frontmost object of the active layer.
fn top(s: &Session) -> NodeId {
    let d = &s.doc().unwrap().doc;
    d.node(d.default_layer().unwrap()).unwrap().children().unwrap().last().unwrap().id
}

/// Every pixel of the page.
fn page(s: &Session) -> Vec<[u8; 4]> {
    let r = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0, true);
    (0..r.height).flat_map(|y| (0..r.width).map(move |x| (x, y))).map(|(x, y)| r.pixel(x, y)).collect()
}

/// A dynamic symbol "Art" of the frontmost object, made in place: its instance.
fn art_of_top(s: &mut Session) -> NodeId {
    let t = top(s);
    id(&s.execute("symbol.new", &json!({"name": "Art", "ids": [t.0], "type": "dynamic"})).unwrap())
}

/// Put a red fill and stroke on the root of instance `inst`'s art directly, past the command.
fn paint_root_red(s: &mut Session, inst: NodeId) {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    s.edit("paint", |d, _| {
        let o = vectorcraft_doc::symbol_overrides::SymbolOverride { path: vec![], fill: Some(red.clone()), stroke: Some(red), ..Default::default() };
        d.node_mut(inst).ok_or(EngineError::NoNode(inst))?.extras_mut().symbol_overrides.push(o);
        Ok(())
    })
    .unwrap();
}

/// A 30×30 red image placed with its frame from (50, 20) to (80, 50).
fn place_image(s: &mut Session) {
    let png = crate::tests_links::png(30, 30, [255, 0, 0]);
    let data = vectorcraft_format::base64_encode(&png);
    s.execute("file.place", &json!({"name": "red.png", "dataBase64": data, "at": [65, 35], "link": false})).unwrap();
}

fn select_top(s: &mut Session, n: usize) {
    let d = &s.doc().unwrap().doc;
    let kids = d.node(d.default_layer().unwrap()).unwrap().children().unwrap();
    let ids: Vec<u64> = kids[kids.len() - n..].iter().map(|c| c.id.0).collect();
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
}

#[test]
fn objects_that_draw_no_fill_or_stroke_of_their_own_refuse_one() {
    let folder = crate::tests_links::Folder::new("dynamic-symbol-kinds");
    let source = folder.file("placed.vectorcraft");
    let mut doc = vectorcraft_doc::Document::new(40.0, 40.0);
    let layer = doc.layers[0].id;
    let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    let rect = vectorcraft_doc::Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
    doc.insert(Some(layer), 0, rect).unwrap();
    crate::tests_links::write(&source, &vectorcraft_format::save_file(&doc));
    type Make = Box<dyn Fn(&mut Session)>;
    let cases: Vec<(&str, &str, Make)> = vec![
        (
            "guide",
            "a guide",
            Box::new(|s| {
                square(s, 10.0);
                select_top(s, 1);
                s.execute("view.guides.make", &json!({})).unwrap();
            }),
        ),
        (
            "blend",
            "a blend",
            Box::new(|s| {
                let (a, b) = (square(s, 10.0), square(s, 60.0));
                s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "steps": 1})).unwrap();
            }),
        ),
        (
            "envelope",
            "an envelope",
            Box::new(|s| {
                square(s, 10.0);
                select_top(s, 1);
                s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 50})).unwrap();
            }),
        ),
        ("radial Repeat", "a Repeat", Box::new(|s| repeat(s, "object.repeat.radial"))),
        ("grid Repeat", "a Repeat", Box::new(|s| repeat(s, "object.repeat.grid"))),
        ("mirror Repeat", "a Repeat", Box::new(|s| repeat(s, "object.repeat.mirror"))),
        (
            "Intertwine",
            "an Intertwine group",
            Box::new(|s| {
                square(s, 10.0);
                square(s, 30.0);
                select_top(s, 2);
                s.execute("object.intertwine.make", &json!({})).unwrap();
            }),
        ),
        (
            "gradient mesh",
            "a gradient mesh",
            Box::new(|s| {
                let r = square(s, 10.0);
                s.execute("object.mesh.create", &json!({"ids": [r.0], "rows": 1, "cols": 1})).unwrap();
            }),
        ),
        ("image", "an image", Box::new(place_image)),
        (
            "placed document",
            "a placed document",
            Box::new(move |s| {
                let r = s.execute("file.place", &json!({"path": source, "at": [40, 40]})).unwrap();
                assert_eq!(r["linked"], true, "{r}");
            }),
        ),
    ];
    // Every case runs, and the failure lists each object that fails.
    let mut failures = Vec::new();
    for (label, kind, make) in cases {
        let mut s = session();
        make(&mut s);
        let inst = art_of_top(&mut s);
        if let Err(why) = refuses_own_paint(&mut s, inst, kind) {
            failures.push(format!("{label}: {why}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Check that the root of instance `inst`'s art, an object of `kind` that draws no fill or stroke
/// of its own, refuses both, takes null, opacity and blend, and draws no stored fill or stroke.
fn refuses_own_paint(s: &mut Session, inst: NodeId, kind: &str) -> std::result::Result<(), String> {
    let set = |s: &mut Session, p: &Value| s.execute("symbol.instance.setAppearance", p);
    let undo = undo_len(s);
    for key in ["fill", "stroke"] {
        for paint in [json!("#ff0000"), json!({"none": true})] {
            // With a valid opacity too: nothing of the call is applied.
            let p = json!({"id": inst.0, "path": [], key: paint, "opacity": 50});
            match set(s, &p) {
                Ok(_) => return Err(format!("{p} was taken")),
                Err(e) if !e.to_string().contains(&format!("{key} cannot be set on {kind}")) => return Err(format!("{p}: {e}")),
                Err(_) => {}
            }
        }
    }
    if (overrides(s, inst), undo_len(s)) != (0, undo) {
        return Err("a refused call changed the instance or added an undo step".into());
    }
    // Null (taking a change back), opacity and blend are taken.
    let clear = json!({"id": inst.0, "path": [], "fill": null, "stroke": null});
    for p in [clear, json!({"id": inst.0, "path": [], "opacity": 50, "blend": "multiply"})] {
        set(s, &p).map_err(|e| format!("{p}: {e}"))?;
    }
    if overrides(s, inst) != 1 {
        return Err("opacity and blend were not stored".into());
    }
    // The renderer draws no fill or stroke of the object's own: a stored one changes nothing.
    let before = page(s);
    paint_root_red(s, inst);
    if page(s) != before {
        return Err("a stored fill and stroke changed the canvas".into());
    }
    Ok(())
}

fn repeat(s: &mut Session, cmd: &str) {
    square(s, 10.0);
    select_top(s, 1);
    s.execute(cmd, &json!({})).unwrap();
}

#[test]
fn a_symbol_instance_in_the_art_takes_a_fill_that_stains_it_and_no_stroke() {
    let mut s = session();
    pair(&mut s, "static");
    let inst = art_of_top(&mut s);
    let undo = undo_len(&s);
    let e = s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [], "stroke": "#ff0000"})).unwrap_err().to_string();
    assert!(e.contains("stroke cannot be set on a symbol instance"), "{e}");
    assert_eq!((overrides(&s, inst), undo_len(&s)), (0, undo));
    // A stroke stored past the command draws nothing.
    let before = page(&s);
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    s.edit("paint", |d, _| {
        let o = vectorcraft_doc::symbol_overrides::SymbolOverride { path: vec![], stroke: Some(red), ..Default::default() };
        d.node_mut(inst).ok_or(EngineError::NoNode(inst))?.extras_mut().symbol_overrides.push(o);
        Ok(())
    })
    .unwrap();
    assert!(page(&s) == before, "a stroke on a symbol instance draws nothing");
    // The fill stains the nested instance's art.
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [], "fill": "#ff0000"})).unwrap();
    assert_eq!(pixel(&s, 30, 30), RED, "the fill stains the art");
}

#[test]
fn a_symbol_instance_in_the_art_refuses_a_gradient_fill() {
    let mut s = session();
    pair(&mut s, "static");
    let inst = art_of_top(&mut s);
    let undo = undo_len(&s);
    let gradient = json!({"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#00ff00"}]});
    let p = json!({"id": inst.0, "path": [], "fill": {"gradient": gradient}, "opacity": 50});
    let e = s.execute("symbol.instance.setAppearance", &p).unwrap_err().to_string();
    assert!(e.contains("fill on a symbol instance must be a solid color or none"), "{e}");
    assert_eq!((overrides(&s, inst), undo_len(&s)), (0, undo), "nothing changes and no undo step");
    // A gradient fill stored past the command draws nothing.
    let before = page(&s);
    let paint = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    s.edit("paint", |d, _| {
        let o = vectorcraft_doc::symbol_overrides::SymbolOverride { path: vec![], fill: Some(paint), ..Default::default() };
        d.node_mut(inst).ok_or(EngineError::NoNode(inst))?.extras_mut().symbol_overrides.push(o);
        Ok(())
    })
    .unwrap();
    assert!(page(&s) == before, "a gradient fill on a symbol instance draws nothing");
    // A solid fill and none are taken.
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [], "fill": {"none": true}})).unwrap();
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [], "fill": "#ff0000"})).unwrap();
    assert_eq!(pixel(&s, 30, 30), RED);
}

#[test]
fn a_symbol_instance_in_the_art_refuses_a_pattern_fill() {
    let mut s = session();
    let tile = id(&s.execute("shape.rectangle", &json!({"x": 150, "y": 60, "width": 10, "height": 10})).unwrap());
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Dots", "edit": false})).unwrap();
    pair(&mut s, "static");
    let inst = art_of_top(&mut s);
    let undo = undo_len(&s);
    let p = json!({"id": inst.0, "path": [], "fill": {"swatch": "Dots"}, "opacity": 50});
    let e = s.execute("symbol.instance.setAppearance", &p).unwrap_err().to_string();
    assert!(e.contains("fill on a symbol instance must be a solid color or none"), "{e}");
    assert_eq!((overrides(&s, inst), undo_len(&s)), (0, undo), "nothing changes and no undo step");
    // The pattern draws on a path.
    let probe = square(&mut s, 110.0);
    let before = page(&s);
    s.execute("paint.setFill", &json!({"ids": [probe.0], "swatch": "Dots"})).unwrap();
    assert!(page(&s) != before, "the pattern draws on a path");
    // A pattern fill stored on the nested instance past the command draws nothing.
    let before = page(&s);
    let paint = s.doc().unwrap().doc.swatch("Dots").unwrap().paint.clone();
    assert!(matches!(paint, Paint::Pattern { .. }), "{paint:?}");
    s.edit("paint", |d, _| {
        let o = vectorcraft_doc::symbol_overrides::SymbolOverride { path: vec![], fill: Some(paint), ..Default::default() };
        d.node_mut(inst).ok_or(EngineError::NoNode(inst))?.extras_mut().symbol_overrides.push(o);
        Ok(())
    })
    .unwrap();
    assert!(page(&s) == before, "a pattern fill on a symbol instance draws nothing");
}

#[test]
fn null_takes_back_an_old_change_an_object_does_not_draw() {
    let mut s = session();
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 60.0));
    s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "steps": 1})).unwrap();
    let inst = art_of_top(&mut s);
    // A change stored before the command refused one, as an older document may hold.
    paint_root_red(&mut s, inst);
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [], "fill": null})).unwrap();
    assert!(node(&s, inst).extras().symbol_overrides[0].fill.is_none());
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [], "stroke": null})).unwrap();
    assert_eq!(overrides(&s, inst), 0);
}

#[test]
fn paths_type_groups_and_shaped_image_paint_take_a_fill_and_stroke() {
    let set = |s: &mut Session, inst: NodeId, path: Value| {
        s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": path, "fill": "#ff0000", "stroke": "#ff0000"})).unwrap()
    };
    // A group's own fill paints over its members.
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    assert_eq!(set(&mut s, inst, json!([]))["overrides"], 1);
    assert_eq!(pixel(&s, 30, 30), RED, "the group's own fill");
    // A compound path, type and a clipping path.
    let mut s = session();
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 60.0));
    s.execute("object.compoundPath.make", &json!({"ids": [a.0, b.0]})).unwrap();
    let inst = art_of_top(&mut s);
    set(&mut s, inst, json!([]));
    assert_eq!(pixel(&s, 30, 30), RED, "the compound path");
    let mut s = session();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi"})).unwrap();
    let inst = art_of_top(&mut s);
    set(&mut s, inst, json!([]));
    let mut s = session();
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 20.0));
    s.execute("object.clippingMask.make", &json!({"ids": [a.0, b.0]})).unwrap();
    let inst = art_of_top(&mut s);
    assert!(matches!(&node(&s, inst).kind, NodeKind::SymbolInstance { .. }));
    set(&mut s, inst, json!([0]));
    set(&mut s, inst, json!([]));
    // An image whose fill has Convert to Shape: the fill paints 9 pt past its frame.
    let mut s = session();
    place_image(&mut s);
    s.execute("appearance.addFill", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00", "item": 0})).unwrap();
    s.execute("effect.apply", &json!({"effect": "convertToShape.rectangle", "item": 0})).unwrap();
    assert_eq!(pixel(&s, 44, 35), [0, 255, 0, 255]);
    let inst = art_of_top(&mut s);
    let e = s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [], "stroke": "#ff0000"})).unwrap_err().to_string();
    assert!(e.contains("stroke cannot be set on an image without a Convert to Shape or Outline Object effect on it"), "{e}");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [], "fill": "#ff0000"})).unwrap();
    assert_eq!(pixel(&s, 44, 35), RED, "the shaped fill takes the instance's color");
}

#[test]
fn redefining_the_symbol_keeps_the_changes_whose_objects_remain() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
    // New geometry with the same structure: two squares, now 10..40 and 50..80 tall.
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 120.0));
    s.execute("symbol.update", &json!({"name": "Pair", "ids": [a.0, b.0]})).unwrap();
    assert_eq!(overrides(&s, inst), 1, "the change follows the edited symbol");
    // Art of one object (no children) leaves path [1] behind.
    let c = square(&mut s, 10.0);
    s.execute("symbol.update", &json!({"name": "Pair", "ids": [c.0]})).unwrap();
    assert_eq!(overrides(&s, inst), 0);
}

#[test]
fn redefining_the_symbol_drops_paints_its_new_objects_do_not_draw() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let p = json!({"id": inst.0, "path": [1], "fill": "#ff0000", "stroke": "#ff0000", "opacity": 50});
    s.execute("symbol.instance.setAppearance", &p).unwrap();
    // The second object is now an image, which draws no fill or stroke of its own.
    let a = square(&mut s, 10.0);
    place_image(&mut s);
    let image = top(&s);
    s.execute("symbol.update", &json!({"name": "Pair", "ids": [a.0, image.0]})).unwrap();
    let o = node(&s, inst).extras().symbol_overrides.clone();
    assert_eq!(o.len(), 1, "the opacity change stays: {o:?}");
    assert_eq!((&o[0].fill, &o[0].stroke, o[0].opacity), (&None, &None, Some(0.5)));
    // A change of paint alone goes with its paint: the first object is now a blend.
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0], "stroke": "#ff0000"})).unwrap();
    let (b, c) = (square(&mut s, 10.0), square(&mut s, 60.0));
    let blend = id(&s.execute("object.blend.make", &json!({"ids": [b.0, c.0], "steps": 1})).unwrap());
    let d = square(&mut s, 120.0);
    s.execute("symbol.update", &json!({"name": "Pair", "ids": [blend.0, d.0]})).unwrap();
    let o = node(&s, inst).extras().symbol_overrides.clone();
    assert_eq!(o.iter().map(|o| o.path.clone()).collect::<Vec<_>>(), [vec![1]], "{o:?}");
}

#[test]
fn replace_symbol_drops_the_changes_made_for_the_old_symbol() {
    let mut s = session();
    // "Other": two blue squares in the same places, the instance taken off the canvas.
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 60.0));
    let first = id(&s.execute("symbol.new", &json!({"name": "Other", "ids": [a.0, b.0], "type": "dynamic"})).unwrap());
    s.execute("edit.clear", &json!({"ids": [first.0]})).unwrap();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
    // The same symbol: nothing changes.
    s.execute("symbol.replace", &json!({"name": "Pair", "ids": [inst.0]})).unwrap();
    assert_eq!(overrides(&s, inst), 1);
    assert_eq!(pixel(&s, 80, 30), RED);
    s.execute("symbol.replace", &json!({"name": "Other", "ids": [inst.0]})).unwrap();
    assert_eq!(overrides(&s, inst), 0, "the change named an object of Pair's art");
    assert_eq!(pixel(&s, 80, 30), BLUE, "Other's art draws as the symbol has it");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(&node(&s, inst).kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Pair"));
    assert_eq!(overrides(&s, inst), 1);
    assert_eq!(pixel(&s, 80, 30), RED);
}

#[test]
fn reset_and_static_drop_the_changes_and_undo_brings_them_back() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0], "fill": "#ff0000", "blend": "multiply"})).unwrap();
    let r = s.execute("symbol.instance.reset", &json!({"ids": [inst.0]})).unwrap();
    assert_eq!(r["ids"], json!([inst.0]));
    assert_eq!(overrides(&s, inst), 0);
    assert_eq!(pixel(&s, 30, 30), BLUE);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(overrides(&s, inst), 1);
    // Nothing to reset: no undo step.
    let other = id(&s.execute("symbol.place", &json!({"name": "Pair"})).unwrap());
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(s.execute("symbol.instance.reset", &json!({"ids": [other.0]})).unwrap()["ids"], json!([]));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // Static again: the instances show the symbol's appearance.
    s.execute("symbol.options", &json!({"name": "Pair", "type": "static"})).unwrap();
    assert_eq!(overrides(&s, inst), 0);
}

#[test]
fn break_link_bakes_the_changes_and_edit_symbol_shows_the_symbols_own_art() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
    let other = id(&s.execute("symbol.place", &json!({"name": "Pair", "x": 55, "y": 80})).unwrap());
    s.execute("symbol.instance.setAppearance", &json!({"id": other.0, "path": [1], "fill": "#ff0000"})).unwrap();
    let fills = |s: &Session, art: NodeId| -> Vec<String> {
        node(s, art).children().unwrap().iter().map(|c| c.appearance.fill_paint().color().unwrap().to_hex()).collect()
    };
    let art = NodeId(s.execute("symbol.breakLink", &json!({"ids": [inst.0]})).unwrap()["ids"][0].as_u64().unwrap());
    assert_eq!(fills(&s, art), ["#0000ff", "#ff0000"]);
    // Symbol editing mode shows the symbol's art, without this instance's changes.
    s.execute("symbol.edit", &json!({"ids": [other.0]})).unwrap();
    let st = s.doc().unwrap();
    let layer = st.doc.symbol_edit.as_ref().unwrap().layer;
    let parts: Vec<String> =
        st.doc.node(layer).unwrap().children().unwrap().iter().map(|c| c.appearance.fill_paint().color().unwrap().to_hex()).collect();
    assert_eq!(parts, ["#0000ff", "#0000ff"], "the symbol's art, without this instance's changes");
    assert_eq!(overrides(&s, other), 1, "the instance keeps its changes");
}

/// Press the Direct Selection tool at (`x`, `y`), drag to `to` and release, with `m` held: what the
/// drag asked of the UI.
fn direct(s: &mut Session, (x, y): (f64, f64), to: (f64, f64), m: Mods) -> Vec<UiRequest> {
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("directSelection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, x, y).with_mods(m), v).unwrap();
    let mut out = vec![];
    if to != (x, y) {
        out = s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1).with_mods(m), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1).with_mods(m), v).unwrap();
    out
}

/// The fills of the symbol's own art.
fn symbol_fills(s: &Session) -> Vec<String> {
    let art = s.doc().unwrap().doc.symbols[0].art.clone();
    art.children().unwrap().iter().map(|c| c.appearance.fill_paint().color().unwrap().to_hex()).collect()
}

#[test]
fn direct_selection_paints_one_object_of_one_dynamic_instance() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let other = id(&s.execute("symbol.place", &json!({"name": "Pair", "x": 55, "y": 80})).unwrap());
    direct(&mut s, (80.0, 30.0), (80.0, 30.0), Mods::default());
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!(sel.objects, [inst]);
    assert_eq!(sel.symbol_part, Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![1] }));
    let undo = undo_steps(&s);
    // The Swatches panel, the Color panel and the Control bar set the fill with paint.setFill.
    assert_eq!(s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap()["objects"], 1);
    assert_eq!(undo_steps(&s), undo + 1, "one undo step");
    assert_eq!(pixel(&s, 80, 30), RED, "the picked object");
    assert_eq!(pixel(&s, 30, 30), BLUE, "its sibling keeps the symbol's look");
    assert_eq!(overrides(&s, other), 0, "the other instance keeps the symbol's look");
    assert_eq!(symbol_fills(&s), ["#0000ff", "#0000ff"], "the symbol's art is unchanged");
    assert_eq!(s.paint.fill.color().map(|c| c.to_hex()), Some("#ff0000".into()), "new art takes the fill");
    // The same paint again records nothing.
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(undo_steps(&s), undo + 1);
    // Stroke goes to the same object.
    s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    assert_eq!(s.paint.stroke.color().map(|c| c.to_hex()), Some("#00ff00".into()), "new art takes the stroke");
    assert!(s.paint.stroke_width > 0.0, "a painted stroke has a weight");
    let o = node(&s, inst).extras().symbol_overrides[0].clone();
    assert_eq!(o.path, vec![1]);
    assert!(o.fill.is_some() && o.stroke.is_some());
    // The Eyedropper's click on another object gives the selected object its paint.
    let green = square(&mut s, 150.0);
    s.execute("paint.setFill", &json!({"ids": [green.0], "color": "#00ff00"})).unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    assert_eq!(s.execute("appearance.copyFrom", &json!({"source": green.0})).unwrap()["ids"], json!([inst.0]));
    assert_eq!(pixel(&s, 80, 30), [0, 255, 0, 255], "the eyedropper's paint");
    assert_eq!(symbol_fills(&s), ["#0000ff", "#0000ff"]);
    for _ in 0..7 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(overrides(&s, inst), 0, "undo takes each change back");
    assert_eq!(pixel(&s, 80, 30), BLUE);
}

/// Instance `inst` with a new fill (`fill`) or stroke row without paint whose effect is `effect`
/// with `params`.
fn row_effect(s: &mut Session, inst: NodeId, fill: bool, effect: &str, params: Value) {
    s.execute(if fill { "appearance.addFill" } else { "appearance.addStroke" }, &json!({"ids": [inst.0]})).unwrap();
    let row = node(s, inst).appearance.items.len() - 1;
    s.execute("appearance.setItem", &json!({"ids": [inst.0], "index": row, "none": true})).unwrap();
    s.execute("effect.apply", &json!({"ids": [inst.0], "item": row, "effect": effect, "params": params})).unwrap();
}

/// The object of `inst`'s art that Direct Selection picks at (`x`, `y`) with `opt`.
fn part_at(s: &Session, inst: NodeId, (x, y): (f64, f64), opt: vectorcraft_doc::hit::HitOptions) -> Option<Vec<u32>> {
    let doc = &s.doc().unwrap().doc;
    vectorcraft_doc::hit::symbol_part_at(doc, doc.node(inst).unwrap(), craft_geom::Point::new(x, y), opt)
}

/// The box of the outline of the object at `path` in `inst`'s art, as Direct Selection draws it.
fn part_outline_box(s: &Session, inst: NodeId, path: &[u32]) -> Rect {
    use craft_geom::kurbo::Shape;
    let doc = &s.doc().unwrap().doc;
    let outline = vectorcraft_doc::hit::symbol_part_outline_in_view(doc, doc.node(inst).unwrap(), path, Default::default()).unwrap();
    outline.bounding_box()
}

/// A geometry effect on a dynamic instance's fill or stroke moves where the objects of its art
/// are drawn: Direct Selection picks an object where it is drawn, not where its own shape no longer
/// paints, and outlines it there; Outline view still takes the plain shapes.
#[test]
fn direct_selection_picks_a_part_where_the_instance_fill_and_stroke_effects_draw_it() {
    use vectorcraft_doc::hit::HitOptions;
    let opt = HitOptions { tol: 1.0, ..Default::default() };
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    row_effect(&mut s, inst, true, "distort.transform", json!({"moveH": 100}));
    // The squares are drawn at x 110..150 and 160..200.
    assert_eq!(part_at(&s, inst, (130.0, 30.0), opt), Some(vec![0]), "the first square where it is drawn");
    assert_eq!(part_at(&s, inst, (180.0, 30.0), opt), Some(vec![1]), "the second square where it is drawn");
    assert_eq!(part_at(&s, inst, (80.0, 30.0), opt), None, "where the second square's own shape no longer paints");
    assert_eq!(part_at(&s, inst, (60.5, 30.0), opt), None, "the plain edge of the second square");
    assert_eq!(part_at(&s, inst, (60.5, 30.0), HitOptions { outline: true, ..opt }), Some(vec![1]), "Outline view draws the plain shapes");
    let b = part_outline_box(&s, inst, &[0]);
    assert!((b.x0 - 110.0).abs() < 0.5 && (b.x1 - 150.0).abs() < 0.5, "the outline follows the moved square: {b:?}");
    direct(&mut s, (130.0, 30.0), (130.0, 30.0), Mods::default());
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!(sel.objects, [inst]);
    assert_eq!(sel.symbol_part, Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![0] }), "a press on the drawn square picks it");

    // A stroke effect: Offset Path moves the first square's stroke out to x = 0.
    let mut s = session();
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 60.0));
    s.execute("paint.setStroke", &json!({"ids": [a.0, b.0], "color": "#00ff00"})).unwrap();
    let inst = id(&s.execute("symbol.new", &json!({"name": "Pair", "ids": [a.0, b.0], "type": "dynamic"})).unwrap());
    row_effect(&mut s, inst, false, "path.offsetPath", json!({"offset": 10}));
    assert_eq!(part_at(&s, inst, (0.5, 30.0), opt), Some(vec![0]), "the moved stroke");
    assert_eq!(part_at(&s, inst, (30.0, 30.0), opt), Some(vec![0]), "the fill keeps its shape");
    let b = part_outline_box(&s, inst, &[0]);
    assert!(b.x0 < 1.0 && b.x1 > 59.0, "the outline takes in the moved stroke: {b:?}");

    // A symbol instance in the art takes the effect too: it is picked and outlined where its art is
    // drawn, not in its box. The fill effect moves its square; its image has no fill and stays.
    let mut s = session();
    let a = square(&mut s, 10.0);
    place_image(&mut s);
    let img = top(&s);
    let inner = id(&s.execute("symbol.new", &json!({"name": "Inner", "ids": [a.0, img.0]})).unwrap());
    let b = square(&mut s, 60.0);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Outer", "ids": [inner.0, b.0], "type": "dynamic"})).unwrap());
    row_effect(&mut s, inst, true, "distort.transform", json!({"moveH": 100}));
    assert_eq!(part_at(&s, inst, (130.0, 30.0), opt), Some(vec![0]), "the nested instance's square where it is drawn");
    assert_eq!(part_at(&s, inst, (65.0, 35.0), opt), Some(vec![0]), "the nested instance's image");
    assert_eq!(part_at(&s, inst, (30.0, 30.0), opt), None, "the nested instance's own box");
    let b = part_outline_box(&s, inst, &[0]);
    assert!((b.x0 - 50.0).abs() < 0.5 && (b.x1 - 150.0).abs() < 0.5, "the outline takes in the moved square and the image: {b:?}");

    // A nested instance with a geometry effect of its own is picked where both effects draw it.
    let mut s = session();
    let a = square(&mut s, 10.0);
    let inner = id(&s.execute("symbol.new", &json!({"name": "Inner", "ids": [a.0]})).unwrap());
    s.execute("effect.apply", &json!({"ids": [inner.0], "effect": "distort.transform", "params": {"moveV": 30}})).unwrap();
    let b = square(&mut s, 60.0);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Outer", "ids": [inner.0, b.0], "type": "dynamic"})).unwrap());
    row_effect(&mut s, inst, true, "distort.transform", json!({"moveH": 100}));
    assert_eq!(part_at(&s, inst, (130.0, 60.0), opt), Some(vec![0]), "the nested square moved by both effects");
    assert_eq!(part_at(&s, inst, (30.0, 30.0), opt), None, "the nested instance's own box");
    let b = part_outline_box(&s, inst, &[0]);
    assert!((b.x0 - 110.0).abs() < 0.5 && (b.y0 - 40.0).abs() < 0.5 && (b.y1 - 80.0).abs() < 0.5, "the outline follows both effects: {b:?}");

    // Type with a fill of its own in the art is picked and outlined where the fill effect draws its
    // glyphs, not in its own bounds.
    let mut s = session();
    let t = id(&s.execute("text.create", &json!({"x": 10, "y": 45, "size": 40, "text": "I"})).unwrap());
    s.execute("appearance.addFill", &json!({"ids": [t.0]})).unwrap();
    let plain = {
        let doc = &s.doc().unwrap().doc;
        doc.node(t).unwrap().geometric_bounds().unwrap()
    };
    let b = square(&mut s, 60.0);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Outer", "ids": [t.0, b.0], "type": "dynamic"})).unwrap());
    row_effect(&mut s, inst, true, "distort.transform", json!({"moveH": 100}));
    // The type's own color still paints the glyph in place; the new fill paints it 100 pt right.
    let drawn = part_outline_box(&s, inst, &[0]);
    assert!(drawn.x1 > plain.x1 + 90.0 && drawn.x1 < plain.x1 + 101.0, "the outline takes in the moved glyph: {drawn:?}, plain {plain:?}");
    let glyph = drawn.x1 - 100.0 - drawn.x0;
    let (x, y) = (drawn.x1 - glyph / 2.0, (drawn.y0 + drawn.y1) / 2.0);
    assert_eq!(part_at(&s, inst, (x, y), opt), Some(vec![0]), "the type where the fill effect draws its glyph");
    assert_eq!(part_at(&s, inst, (plain.x0 + 1.0, plain.y0 + 1.0), opt), None, "the type's own bounds, off its glyph");
    let by_path = HitOptions { type_path_only: true, ..opt };
    assert_eq!(part_at(&s, inst, (plain.x1 - 1.5, 45.0), by_path), Some(vec![0]), "Type Object Selection by Path Only takes the baseline");

    // A nested instance whose own effect adds only pixels (a drop shadow) is still picked where the
    // outer fill effect draws its art.
    let mut s = session();
    let a = square(&mut s, 10.0);
    let inner = id(&s.execute("symbol.new", &json!({"name": "Inner", "ids": [a.0]})).unwrap());
    s.execute("effect.apply", &json!({"ids": [inner.0], "effect": "stylize.dropShadow"})).unwrap();
    let b = square(&mut s, 60.0);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Outer", "ids": [inner.0, b.0], "type": "dynamic"})).unwrap());
    row_effect(&mut s, inst, true, "distort.transform", json!({"moveH": 100}));
    assert_eq!(part_at(&s, inst, (130.0, 30.0), opt), Some(vec![0]), "the shadowed nested square where it is drawn");
    assert_eq!(part_at(&s, inst, (30.0, 30.0), opt), None, "the shadowed nested instance's own box");

    // An image whose fill has Convert to Shape is picked and outlined where the instance's fill
    // effect moves that shape.
    let mut s = session();
    place_image(&mut s);
    let img = top(&s);
    let frame = node(&s, img).geometric_bounds().unwrap();
    s.execute("appearance.addFill", &json!({"ids": [img.0]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [img.0], "color": "#00ff00", "item": 0})).unwrap();
    s.execute("effect.apply", &json!({"ids": [img.0], "effect": "convertToShape.rectangle", "item": 0})).unwrap();
    let b = square(&mut s, 200.0);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Outer", "ids": [img.0, b.0], "type": "dynamic"})).unwrap());
    row_effect(&mut s, inst, true, "distort.transform", json!({"moveH": 100}));
    let c = frame.center();
    assert_eq!(part_at(&s, inst, (c.x + 100.0, c.y), opt), Some(vec![0]), "the image where its fill is drawn");
    let o = part_outline_box(&s, inst, &[0]);
    assert!(o.x1 > frame.x1 + 99.0, "the outline takes in the moved fill: {o:?}, frame {frame:?}");
}

/// A clipping path in a dynamic symbol's art with a geometry effect of its own is picked by its
/// own geometry, and Direct Selection outlines that geometry, not the shape the effect draws.
#[test]
fn a_picked_clipping_path_is_outlined_by_its_own_geometry() {
    let mut s = session();
    let content = square(&mut s, 20.0);
    let clip = square(&mut s, 10.0);
    s.execute("object.clippingMask.make", &json!({"ids": [content.0, clip.0]})).unwrap();
    s.execute("effect.apply", &json!({"ids": [clip.0], "effect": "path.offsetPath", "params": {"offset": 10}})).unwrap();
    let group = top(&s);
    assert!(node(&s, group).clips());
    let at = node(&s, group).clipping_path_index().unwrap();
    assert_eq!(node(&s, group).children().unwrap()[at].id, clip);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Clip", "ids": [group.0], "type": "dynamic"})).unwrap());
    let b = part_outline_box(&s, inst, &[u32::try_from(at).unwrap()]);
    assert!((b.x0 - 10.0).abs() < 0.5 && (b.x1 - 50.0).abs() < 0.5, "the clipping path's own edge: {b:?}");
}

/// A symbol instance in a dynamic symbol's art whose own art is a clip group takes the instance's
/// fill effect on the clip group's members, which the canvas draws moved: Direct Selection picks it
/// where its member is drawn, not where the member's own shape is, and outlines it there.
#[test]
fn a_nested_instance_of_a_clip_group_is_picked_where_the_fill_effect_draws_its_art() {
    use vectorcraft_doc::hit::HitOptions;
    let opt = HitOptions { tol: 1.0, ..Default::default() };
    let mut s = session();
    let content = square(&mut s, 10.0);
    let clip = id(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 60})).unwrap());
    s.execute("object.clippingMask.make", &json!({"ids": [content.0, clip.0]})).unwrap();
    let group = top(&s);
    assert!(node(&s, group).clips());
    let inner = id(&s.execute("symbol.new", &json!({"name": "Inner", "ids": [group.0]})).unwrap());
    let b = square(&mut s, 160.0);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Outer", "ids": [inner.0, b.0], "type": "dynamic"})).unwrap());
    row_effect(&mut s, inst, true, "distort.transform", json!({"moveH": 100}));
    // The member is drawn at x 110..150, inside the clipping path.
    assert_eq!(pixel(&s, 130, 30), BLUE, "the canvas draws the member moved");
    assert_ne!(pixel(&s, 30, 30), BLUE, "and not in its own place");
    assert_eq!(part_at(&s, inst, (130.0, 30.0), opt), Some(vec![0]), "the nested instance where its member is drawn");
    assert_eq!(part_at(&s, inst, (30.0, 30.0), opt), None, "the member's own place");
    let o = part_outline_box(&s, inst, &[0]);
    assert!((o.x0 - 110.0).abs() < 0.5 && (o.x1 - 150.0).abs() < 0.5, "the outline follows the moved member: {o:?}");
}

#[test]
fn a_drag_of_a_picked_object_moves_nothing_and_says_why() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    direct(&mut s, (80.0, 30.0), (80.0, 30.0), Mods::default());
    let (before, undo) = (node(&s, inst).kind.clone(), undo_steps(&s));
    let ui = direct(&mut s, (80.0, 30.0), (120.0, 60.0), Mods::default());
    assert!(ui.iter().any(|r| matches!(r, UiRequest::Status(m) if m.contains("symbol instance"))), "{ui:?}");
    assert_eq!(node(&s, inst).kind, before, "the instance stays put");
    assert_eq!(undo_steps(&s), undo, "no undo step");
    assert!(s.execute("object.nudge", &json!({"dx": 1})).is_err(), "the arrow keys too");
    assert!(s.execute("object.rotate", &json!({"angle": 10})).is_err());
    // The Selection tool picks the instance whole again, and it moves.
    s.select_tool("selection", ViewInfo::default()).unwrap();
    assert!(s.doc().unwrap().selection.symbol_part.is_none());
    s.execute("object.nudge", &json!({"dx": 1})).unwrap();
    assert_ne!(node(&s, inst).kind, before);
}

/// The Stroke panel and the Control bar show the stroke of the object picked in a dynamic instance.
#[test]
fn the_stroke_panel_shows_a_picked_objects_stroke() {
    let mut s = session();
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 60.0));
    s.execute("paint.setStroke", &json!({"ids": [a.0, b.0], "color": "#00ff00"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [a.0], "weight": 2})).unwrap();
    s.execute("stroke.set", &json!({"ids": [b.0], "weight": 7})).unwrap();
    let inst = id(&s.execute("symbol.new", &json!({"name": "Pair", "ids": [a.0, b.0], "type": "dynamic"})).unwrap());
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    assert_eq!(s.shown_stroke().map(|st| st.width), Some(7.0), "the picked object's weight");
    assert!(!s.doc().unwrap().stroke_mixed().weight, "the instance's art has two weights, the object one");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [0]})).unwrap();
    assert_eq!(s.shown_stroke().map(|st| st.width), Some(2.0));
}

#[test]
fn delete_and_cut_of_a_picked_object_remove_nothing() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    let undo = undo_steps(&s);
    for cmd in ["edit.cut", "edit.clear"] {
        let e = s.execute(cmd, &json!({})).unwrap_err().to_string();
        assert!(e.contains("symbol instance"), "{cmd}: {e}");
        assert!(s.doc().unwrap().doc.node(inst).is_some(), "{cmd} keeps the instance");
    }
    assert_eq!(undo_steps(&s), undo, "no undo step");
    // Named by id, the instance is removed.
    s.execute("edit.clear", &json!({"ids": [inst.0]})).unwrap();
    assert!(s.doc().unwrap().doc.node(inst).is_none());
}

#[test]
fn commands_on_the_selection_leave_a_picked_objects_instance_alone() {
    // A dynamic instance with an opacity mask, a plain square and the Desaturate plug-in, with an
    // object of the instance picked.
    let setup = || {
        let mut s = session();
        let inst = pair(&mut s, "dynamic");
        let other = square(&mut s, 150.0);
        let desaturate = include_bytes!("../../../plugins/tests/fixtures/desaturate.wasm");
        let plugin = s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(desaturate)})).unwrap();
        let mask = square(&mut s, 20.0);
        s.execute("transparency.makeOpacityMask", &json!({"ids": [inst.0, mask.0]})).unwrap();
        assert!(node(&s, inst).extras().mask.is_some());
        s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
        (s, inst, other, plugin["id"].clone())
    };
    let (mut s, inst, other, plugin) = setup();
    let not_offered = |id: &str| find_command(id).unwrap().offered(&s).unwrap_err();
    assert_eq!(not_offered("object.clippingMask.release"), not_offered("object.ungroup"), "one reason for a picked object");
    let doc = s.doc().unwrap().doc.clone();
    // Each command runs on its own copy of the setup, compared with that copy as it was, so every
    // command that fails is reported.
    let mut failures = Vec::new();
    for (cmd, p) in [
        ("object.puppetWarp", json!({"pins": [[80, 30]], "moved": [[90, 40]], "rest": true})),
        ("recolor.apply", json!({"map": {"#0000ff": "#00ff00"}})),
        ("plugin.run", json!({"id": plugin, "params": {"amount": 100}})),
        ("object.group", json!({})),
        ("object.ungroup", json!({})),
        ("object.hide", json!({})),
        ("object.lock", json!({})),
        ("object.arrange.bringToFront", json!({})),
        ("object.expand", json!({})),
        ("object.rotate", json!({"angle": 45})),
        ("symbol.instance.reset", json!({})),
        ("symbol.instance.setAppearance", json!({"path": [1], "opacity": 50})),
        ("symbol.adjust", json!({"tool": "shift", "points": [[80, 30], [95, 30]], "radius": 200})),
        ("symbol.edit", json!({})),
        ("select.globalEdit", json!({})),
        ("object.blend.release", json!({})),
        ("object.repeat.release", json!({})),
        ("object.intertwine.release", json!({})),
        ("object.objectsOnPath.expand", json!({})),
        ("transparency.set", json!({"opacity": 50, "isolate": true})),
        ("transparency.releaseOpacityMask", json!({})),
        ("transparency.setOpacityMask", json!({"invert": true, "clip": false})),
        ("transparency.disableOpacityMask", json!({})),
        ("transparency.unlinkOpacityMask", json!({})),
        ("transparency.editOpacityMask", json!({})),
        ("transparency.viewOpacityMask", json!({"on": true})),
        ("paint.editGradient", json!({"angle": 30})),
        ("paint.setGradientGeom", json!({"start": [62, 30], "end": [98, 30]})),
        ("paint.swap", json!({})),
        ("stroke.set", json!({"weight": 3})),
        ("path.moveAnchors", json!({"dx": 5, "dy": 5})),
        (
            "file.place",
            json!({"name": "a.svg", "dataBase64": vectorcraft_format::base64_encode(b"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect width='9' height='9'/></svg>"), "replace": true}),
        ),
        ("object.intertwine.arrange", json!({"at": [80, 30]})),
    ] {
        let (mut t, ..) = setup();
        let (doc, undo) = (t.doc().unwrap().doc.clone(), undo_steps(&t));
        match t.execute(cmd, &p) {
            Ok(r) => failures.push(format!("{cmd}: ran ({r})")),
            Err(e) if !e.to_string().contains("symbol instance") => failures.push(format!("{cmd}: {e}")),
            Err(_) => {}
        }
        if t.doc().unwrap().selection.symbol_part.is_none() {
            failures.push(format!("{cmd}: the object is no longer picked"));
        }
        if t.doc().unwrap().doc != doc {
            failures.push(format!("{cmd}: the document changed"));
        }
        if undo_steps(&t) != undo {
            failures.push(format!("{cmd}: an undo step was added"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Copy copies the instance whole.
    s.execute("edit.copy", &json!({})).unwrap();
    assert!(matches!(&s.clipboard.nodes[..], [n] if matches!(n.kind, NodeKind::SymbolInstance { .. })));
    // The picked object's paint still changes.
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert!(node(&s, inst).extras().symbol_overrides[0].fill.is_some());
    // A command given ids acts on them.
    s.execute("object.rotate", &json!({"ids": [other.0], "angle": 45})).unwrap();
    assert_ne!(node(&s, other).kind, doc.node(other).unwrap().kind, "the named object turns");
    s.execute("transparency.setOpacityMask", &json!({"id": inst.0, "invert": true})).unwrap();
    assert!(node(&s, inst).extras().mask.as_ref().is_some_and(|m| m.invert), "the named instance's mask changes");
}

/// While an opacity mask is edited, `transparency.set` without ids sets the masked object that `transparency.info`
/// answers for, also with an object of a dynamic instance in the mask picked.
#[test]
fn mask_editing_sets_the_masked_object_with_a_part_of_the_masks_art_picked() {
    let mut s = session();
    let masked = square(&mut s, 150.0);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [masked.0]})).unwrap();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 40})).unwrap();
    assert_eq!(s.transparency_info().opacity, Some(40.0));
    assert_eq!(s.transparency_info_of(&[masked]).opacity, Some(40.0));
    assert!(node(&s, inst).extras().symbol_overrides.is_empty(), "the picked part keeps its opacity");
}

#[test]
fn the_commands_without_a_check_for_a_picked_object_use_its_instance() {
    let setup = || {
        let mut s = session();
        let inst = pair(&mut s, "dynamic");
        s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
        s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
        (s, inst)
    };
    // Export Selection: the whole instance, x 10..100, and not the object at 60..100.
    let (mut s, _) = setup();
    let r = s.execute("document.exportSelection", &json!({"format": "svg"})).unwrap();
    assert_eq!(r["bounds"], json!([10.0, 10.0, 90.0, 40.0]));
    // Fit to Selection: the whole instance too.
    let (mut s, _) = setup();
    s.execute("artboard.fitToSelection", &json!({})).unwrap();
    let r = s.doc().unwrap().doc.artboards[0].rect;
    assert_eq!((r.x0, r.x1), (10.0, 100.0));
    // Liquify: the instance is its target, skipped and left as it is.
    let (mut s, inst) = setup();
    let doc = s.doc().unwrap().doc.clone();
    let r = s.execute("object.liquify", &json!({"tool": "pucker", "points": [[80, 30]], "diameter": 150, "intensity": 1})).unwrap();
    assert_eq!((&r["ids"], &r["skipped"]), (&json!([]), &json!([inst.0])));
    assert!(s.doc().unwrap().doc == doc);
    // Isolate: the instance, with the selection cleared.
    let (mut s, inst) = setup();
    s.execute("object.isolate", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().isolation, Some(inst));
    assert!(s.doc().unwrap().selection.is_empty());
    // Add to Library: a copy of the whole instance, 90 pt wide, and not the object's paint.
    let (mut s, _) = setup();
    let lib = s.execute("library.add", &json!({"kind": "graphic"})).unwrap()["library"].clone();
    let got = s.execute("library.get", &json!({"library": lib})).unwrap();
    assert_eq!(got["graphics"][0]["width"], 90.0);
    assert_ne!(s.execute("library.add", &json!({"kind": "fillColor"})).unwrap()["name"], "#ff0000");
    // Save Selection: the instance, which Recall selects whole.
    let (mut s, inst) = setup();
    s.execute("select.save", &json!({"name": "Saved"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.saved_selections[0].objects, vec![inst]);
    s.execute("select.recall", &json!({"name": "Saved"})).unwrap();
    let sel = &s.doc().unwrap().selection;
    assert_eq!((&sel.objects, &sel.symbol_part), (&vec![inst], &None));
}

#[test]
fn a_blend_around_a_picked_objects_instance_is_left_alone() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let other = square(&mut s, 150.0);
    let blend = id(&s.execute("object.blend.make", &json!({"ids": [inst.0, other.0], "steps": 1})).unwrap());
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    let (doc, undo) = (s.doc().unwrap().doc.clone(), undo_steps(&s));
    let e = s.execute("object.blend.release", &json!({})).unwrap_err().to_string();
    assert!(e.contains("symbol instance"), "{e}");
    assert!(s.doc().unwrap().doc == doc, "the blend stays");
    assert_eq!(undo_steps(&s), undo, "no undo step");
    // With the blend selected, it is released.
    s.execute("select.set", &json!({"ids": [blend.0]})).unwrap();
    s.execute("object.blend.release", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(blend).is_none());
}

/// Dynamic symbol "Photo" of a gray 2 × 1 image and a blue square, made in place: its instance and
/// the image's path in the art.
fn image_symbol(s: &mut Session) -> (NodeId, Value) {
    let mut png = Vec::new();
    let pixels = image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap());
    {
        let __dyn: image::DynamicImage = pixels;
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let im = s
        .edit("Place", |d, _| {
            d.images.insert("gray".into(), vectorcraft_doc::ImageBlob::png(png));
            let id = d.alloc_id();
            let im = vectorcraft_doc::ImageObject {
                key: "gray".into(),
                width: 40,
                height: 40,
                xf: craft_geom::Affine::translate((10.0, 10.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
            Ok(id)
        })
        .unwrap();
    let sq = square(s, 60.0);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Photo", "ids": [im.0, sq.0], "type": "dynamic"})).unwrap());
    let art = s.doc().unwrap().doc.symbols[0].art.clone();
    let i = art.children().unwrap().iter().position(|c| matches!(c.kind, NodeKind::Image(_))).unwrap();
    (inst, json!([i]))
}

#[test]
fn only_paths_compound_paths_type_and_nested_instances_of_the_art_are_picked() {
    let mut s = session();
    // A compound path, type, a blend and a static symbol's instance beside a path, in a group.
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 20.0));
    let compound = id(&s.execute("object.compoundPath.make", &json!({"ids": [a.0, b.0]})).unwrap());
    let text = id(&s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap());
    let (c, d) = (square(&mut s, 60.0), square(&mut s, 150.0));
    let blend = id(&s.execute("object.blend.make", &json!({"ids": [c.0, d.0], "steps": 1})).unwrap());
    let inner = pair(&mut s, "static");
    let plain = square(&mut s, 100.0);
    let group = id(&s.execute("object.group", &json!({"ids": [plain.0]})).unwrap());
    let ids = [compound.0, text.0, blend.0, inner.0, group.0];
    let inst = id(&s.execute("symbol.new", &json!({"name": "Mixed", "ids": ids, "type": "dynamic"})).unwrap());
    let art = s.doc().unwrap().doc.symbols.iter().find(|y| y.name == "Mixed").unwrap().art.clone();
    let at = |kind: &dyn Fn(&NodeKind) -> bool| art.children().unwrap().iter().position(|c| kind(&c.kind)).unwrap();
    let compound = at(&|k| matches!(k, NodeKind::Compound { .. }));
    let text = at(&|k| matches!(k, NodeKind::Text(_)));
    let blend = at(&|k| matches!(k, NodeKind::Blend { .. }));
    let inner = at(&|k| matches!(k, NodeKind::SymbolInstance { .. }));
    let group = at(&|k| matches!(k, NodeKind::Group { .. }));
    for path in [json!([compound]), json!([text]), json!([group, 0])] {
        s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": path})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    }
    assert_eq!(overrides(&s, inst), 3);
    let undo = undo_steps(&s);
    s.execute("select.none", &json!({})).unwrap();
    for path in [json!([]), json!([group]), json!([blend])] {
        let e = s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": path})).unwrap_err().to_string();
        assert!(e.contains(REFUSED), "{path}: {e}");
    }
    assert!(s.doc().unwrap().selection.symbol_part.is_none(), "nothing is picked");
    // The nested instance is picked for Replace Symbol, and takes no fill or stroke.
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [inner]})).unwrap();
    for cmd in ["paint.setFill", "paint.setStroke"] {
        let e = s.execute(cmd, &json!({"color": "#ff0000"})).unwrap_err().to_string();
        assert!(e.contains(REFUSED), "{cmd}: {e}");
    }
    assert_eq!((overrides(&s, inst), undo_steps(&s)), (3, undo), "nothing changes");
}

/// A Direct Selection press on an image of the art is refused with the status message, and a drag
/// from it does not move what was selected.
#[test]
fn a_press_on_an_image_of_the_art_is_refused_and_moves_nothing() {
    let mut s = session();
    let (inst, path) = image_symbol(&mut s);
    let other = square(&mut s, 150.0);
    let e = s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": path})).unwrap_err().to_string();
    assert!(e.contains(REFUSED), "{e}");
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    let before = node(&s, other).kind.clone();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("directSelection", v).unwrap();
    let e = s.pointer(&PointerEvent::new(PointerKind::Down, 30.0, 30.0), v).unwrap_err().to_string();
    assert!(e.contains(REFUSED), "{e}");
    s.pointer(&PointerEvent::new(PointerKind::Drag, 60.0, 60.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 60.0, 60.0), v).unwrap();
    assert_eq!(node(&s, other).kind, before, "what was selected stays put");
    assert_eq!(s.doc().unwrap().selection.objects, [other], "and stays selected");
    assert_eq!(overrides(&s, inst), 0);
}

/// A gradient or pattern for a picked object is stored on the instance; Invert, Complement and the
/// gradient annotator stay refused. An object that shows a gradient takes a solid color.
#[test]
fn gradients_and_patterns_on_a_picked_object_are_taken() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let g = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    s.execute("swatch.new", &json!({"name": "Ramp", "gradient": g})).unwrap();
    let tile = square(&mut s, 150.0);
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Dots", "edit": false})).unwrap();
    let far = square(&mut s, 150.0);
    s.execute("paint.setFill", &json!({"ids": [far.0], "gradient": g})).unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("paint.setFill", &json!({"gradient": g})).unwrap();
    assert!(matches!(node(&s, inst).extras().symbol_overrides[0].fill, Some(Paint::Gradient(_))));
    s.execute("paint.setStroke", &json!({"gradient": g})).unwrap();
    assert!(matches!(node(&s, inst).extras().symbol_overrides[0].stroke, Some(Paint::Gradient(_))));
    s.execute("paint.setFill", &json!({"swatch": "Ramp"})).unwrap();
    assert!(matches!(node(&s, inst).extras().symbol_overrides[0].fill, Some(Paint::Gradient(_))));
    s.execute("paint.setFill", &json!({"swatch": "Dots"})).unwrap();
    assert!(matches!(node(&s, inst).extras().symbol_overrides[0].fill, Some(Paint::Pattern { .. })));
    s.execute("appearance.copyFrom", &json!({"source": far.0})).unwrap();
    assert!(matches!(node(&s, inst).extras().symbol_overrides[0].fill, Some(Paint::Gradient(_))));
    // Invert, Complement and selecting a stop are refused on a gradient.
    for cmd in ["paint.invert", "paint.complement"] {
        let e = s.execute(cmd, &json!({"stroke": false})).unwrap_err().to_string();
        assert!(e.contains(REFUSED), "{cmd}: {e}");
    }
    s.fill_active = true;
    for index in [json!(1), Value::Null] {
        let e = s.execute("gradient.selectStop", &json!({"index": index})).unwrap_err().to_string();
        assert!(e.contains(REFUSED), "gradient.selectStop {index}: {e}");
    }
    assert_eq!(s.selected_stop(), None);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(pixel(&s, 80, 30), RED);
    s.execute("appearance.copyFrom", &json!({"source": far.0, "pickUp": {"appearance": {"fill": {"color": false}}}})).unwrap();
    assert_eq!(pixel(&s, 80, 30), RED);
    let (undo, fill) = (undo_steps(&s), s.paint.fill.clone());
    let neither = json!({"source": far.0, "pickUp": {"appearance": {"fill": {"color": false}, "stroke": {"color": false}}}});
    let e = s.execute("appearance.copyFrom", &neither).unwrap_err().to_string();
    assert!(e.contains(REFUSED), "{e}");
    assert_eq!((undo_steps(&s), &s.paint.fill), (undo, &fill), "nothing changes");
}

/// A picked object takes the fill of a compound shape from one of the shape's paths.
#[test]
fn a_picked_object_takes_a_compound_shapes_fill_from_its_member() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let (a, b) = (square(&mut s, 150.0), square(&mut s, 160.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.compoundShape.make", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": a.0})).unwrap();
    assert_eq!(pixel(&s, 80, 30), RED);
}

/// A stop selected on the whole instance's gradient is not selected once a part of its art is
/// picked, so the Gradient tool does not take Delete for it, and is selected again when the whole
/// instance is.
#[test]
fn picking_a_part_leaves_no_gradient_stop_selected() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let g = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    s.execute("select.set", &json!({"ids": [inst.0]})).unwrap();
    s.execute("paint.setFill", &json!({"gradient": g})).unwrap();
    s.fill_active = true;
    let view = ViewInfo::default();
    s.select_tool("gradient", view).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    assert_eq!(s.selected_stop(), Some(1));
    assert!(s.tool_claims_key(vectorcraft_tools::ToolKey::Delete, view));
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    assert_eq!(s.selected_stop(), None);
    assert!(!s.tool_claims_key(vectorcraft_tools::ToolKey::Delete, view));
    s.execute("select.set", &json!({"ids": [inst.0]})).unwrap();
    assert_eq!(s.selected_stop(), Some(1));
}

#[test]
fn opacity_and_blend_on_a_picked_object_go_through_transparency_set() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    assert_eq!(node(&s, inst).extras().symbol_overrides[0].opacity, Some(0.5));
    s.execute("transparency.set", &json!({"blend": "multiply"})).unwrap();
    let o = node(&s, inst).extras().symbol_overrides[0].clone();
    assert_eq!(o.opacity, Some(0.5));
    assert_eq!(o.blend, Some(vectorcraft_color::BlendMode::Multiply));
    // A null opacity takes the override back and keeps the blend mode.
    s.execute("transparency.set", &json!({"opacity": null})).unwrap();
    let o = node(&s, inst).extras().symbol_overrides[0].clone();
    assert_eq!((o.opacity, o.blend), (None, Some(vectorcraft_color::BlendMode::Multiply)));
    // A static symbol's instance refuses selectPart, so transparency.set acts on the instance whole.
    let mut t = session();
    let static_inst = pair(&mut t, "static");
    t.execute("select.set", &json!({"ids": [static_inst.0]})).unwrap();
    t.execute("transparency.set", &json!({"opacity": 40})).unwrap();
    assert!(node(&t, static_inst).extras().symbol_overrides.is_empty());
    assert!((node(&t, static_inst).opacity - 0.4).abs() < 1e-6);
}

#[test]
fn transparency_info_reports_the_picked_object_that_transparency_set_edits() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("transparency.set", &json!({"ids": [inst.0], "opacity": 75, "blend": "screen", "isolate": true, "knockout": "on"})).unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50, "blend": "multiply"})).unwrap();
    let shown = |v: &Value| (v["ids"].clone(), v["opacity"].as_f64(), v["blend"].clone(), v["isolate"].clone(), v["knockout"].clone());
    // Without ids, the picked object's opacity and blend mode, and the instance's isolate and knockout.
    let info = s.execute("transparency.info", &json!({})).unwrap();
    assert_eq!(shown(&info), (json!([inst.0]), Some(50.0), json!("Multiply"), json!(true), json!("on")));
    let panel = s.transparency_info();
    assert_eq!((panel.opacity, panel.blend.map(vectorcraft_color::BlendMode::label)), (Some(50.0), Some("Multiply")));
    // The other object of the art draws as the symbol does.
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [0]})).unwrap();
    let info = s.execute("transparency.info", &json!({})).unwrap();
    assert_eq!(shown(&info), (json!([inst.0]), Some(100.0), json!("Normal"), json!(true), json!("on")));
    // With the instance's id, the instance itself, as transparency.set with that id edits it.
    let info = s.execute("transparency.info", &json!({"id": inst.0})).unwrap();
    assert_eq!(shown(&info), (json!([inst.0]), Some(75.0), json!("Screen"), json!(true), json!("on")));
}

/// With an object of the art picked, the Attributes panel and `attributes.info` show the instance's note, URL and
/// image map, and `attributes.set` without ids changes them on the instance in one undo step. Overprint and Show Center
/// belong to the picked object and are refused; its overprint values show, and Show Center, the fill rule and the path
/// direction show no value.
#[test]
fn attributes_of_a_picked_object_are_the_instances_note_url_and_image_map() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let given = json!({"ids": [inst.0], "note": "instance note", "url": "https://example.com/i", "imageMap": "rectangle", "showCenter": true});
    s.execute("attributes.set", &given).unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    let panel = s.attributes_info();
    assert_eq!(
        (panel.ids.clone(), panel.note.as_deref(), panel.url.as_deref(), panel.image_map, panel.symbol_part),
        (vec![inst], Some("instance note"), Some("https://example.com/i"), Some(vectorcraft_doc::ImageMap::Rectangle), true),
        "the panel reads the instance's note, URL and image map"
    );
    assert_eq!(
        (panel.overprint_fill, panel.overprint_stroke, panel.show_center, panel.fill_rule, panel.reversed),
        (Some(false), Some(false), None, None, None),
        "the picked object's overprint shows, its other attributes show no value"
    );
    let query = s.execute("attributes.info", &json!({})).unwrap();
    let read = |v: &Value| {
        let keys = ["ids", "note", "url", "imageMap", "symbolPart", "overprintFill", "overprintStroke", "showCenter", "fillRule", "reversed"];
        keys.map(|k| v[k].clone())
    };
    let mut expected = vec![json!([inst.0]), json!("instance note"), json!("https://example.com/i"), json!("rectangle"), json!(true)];
    expected.extend([json!(false), json!(false), Value::Null, Value::Null, Value::Null]);
    assert_eq!(read(&query).to_vec(), expected, "attributes.info reads as the panel does");

    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("attributes.set", &json!({"note": "typed", "url": "https://example.com/t", "imageMap": "polygon"})).unwrap();
    assert_eq!(r["changed"], json!(1));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let info = s.attributes_info();
    assert_eq!((info.note.as_deref(), info.url.as_deref()), (Some("typed"), Some("https://example.com/t")));
    assert_eq!(s.recent_urls.first().map(String::as_str), Some("https://example.com/t"), "the URL joins the recent URLs");
    assert!(s.doc().unwrap().selection.symbol_part.is_some(), "the object stays picked");
    let whole = s.execute("attributes.info", &json!({"ids": [inst.0]})).unwrap();
    assert_eq!((&whole["note"], &whole["imageMap"], &whole["symbolPart"]), (&json!("typed"), &json!("polygon"), &json!(false)));
    s.execute("attributes.set", &json!({"note": "typed"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "a note that changes nothing adds no step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.attributes_info().note.as_deref(), Some("instance note"), "one undo brings the note back");

    for refused in [json!({"showCenter": false}), json!({"overprintFill": true}), json!({"note": "x", "overprintStroke": true})] {
        let e = s.execute("attributes.set", &refused).unwrap_err().to_string();
        assert!(e.contains(REFUSED), "{refused}: {e}");
    }
    for bad in [json!({"note": "x", "target": "inside"}), json!({"note": "x", "item": "first"})] {
        assert!(s.execute("attributes.set", &bad).is_err(), "{bad} is refused as with the instance selected whole");
        assert!(s.execute("attributes.info", &bad).is_err(), "{bad} is refused as with the instance selected whole");
    }
    assert_eq!(s.attributes_info().note.as_deref(), Some("instance note"), "a refused set changes no note");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "a refused set adds no step");
    // With the instance's id, the instance itself.
    let named = s.execute("attributes.info", &json!({"id": inst.0})).unwrap();
    assert_eq!((&named["showCenter"], &named["symbolPart"]), (&json!(true), &json!(false)));
}

/// With an object of the art picked, `svgInteractivity.info` without ids shows the instance's events, and the commands
/// that set, remove and clear events change them on the instance in one undo step. The symbol's art and its other
/// instance keep their own events, and given ids still name the objects.
#[test]
fn svg_events_of_a_picked_object_are_the_instances() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let other = id(&s.execute("symbol.place", &json!({"name": "Pair", "x": 55, "y": 80})).unwrap());
    for (event, script) in [("onclick", "one()"), ("onload", "init()")] {
        s.execute("svgInteractivity.setEvent", &json!({"ids": [inst.0], "event": event, "script": script})).unwrap();
    }
    let events = |s: &Session, id: NodeId| node(s, id).extras().attrs.as_deref().map(|a| a.events.clone()).unwrap_or_default();
    let owned = |list: &[(&str, &str)]| list.iter().map(|(e, js)| (e.to_string(), js.to_string())).collect::<Vec<_>>();
    let start = owned(&[("onclick", "one()"), ("onload", "init()")]);
    let pick = json!({"id": inst.0, "path": [1]});

    let rows = [
        (
            "svgInteractivity.setEvent",
            json!({"event": "onmouseover", "script": "two()"}),
            owned(&[("onclick", "one()"), ("onload", "init()"), ("onmouseover", "two()")]),
        ),
        ("svgInteractivity.setEvent", json!({"event": "onclick", "script": "new()"}), owned(&[("onclick", "new()"), ("onload", "init()")])),
        ("svgInteractivity.setEvent", json!({"event": "onclick", "script": ""}), owned(&[("onload", "init()")])),
        ("svgInteractivity.removeEvent", json!({"event": "onload"}), owned(&[("onclick", "one()")])),
        ("svgInteractivity.clearEvents", json!({}), vec![]),
    ];
    for (command, params, expected) in rows {
        s.execute("symbol.instance.selectPart", &pick).unwrap();
        let info = s.execute("svgInteractivity.info", &json!({})).unwrap();
        let shown = json!([{"event": "onclick", "script": "one()"}, {"event": "onload", "script": "init()"}]);
        assert_eq!((&info["ids"], &info["events"]), (&json!([inst.0]), &shown), "the instance's events show");
        let undo = undo_steps(&s);
        assert_eq!(s.execute(command, &params).unwrap(), json!({"changed": 1}), "{command} {params}");
        assert_eq!(events(&s, inst), expected, "{command} {params}");
        assert_eq!(undo_steps(&s), undo + 1, "{command} is one undo step");
        assert!(s.doc().unwrap().selection.symbol_part.is_some(), "the object stays picked");
        assert!(events(&s, other).is_empty(), "the other instance has no events");
        let art = s.doc().unwrap().doc.symbol("Pair").unwrap().art.clone();
        let in_art: Vec<usize> = art.children().unwrap().iter().map(|n| n.extras().attrs.as_deref().map_or(0, |a| a.events.len())).collect();
        assert_eq!(in_art, [0, 0], "the symbol's art has no events");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(events(&s, inst), start, "one undo brings the events back");
    }

    s.execute("symbol.instance.selectPart", &pick).unwrap();
    let undo = undo_steps(&s);
    for (command, params) in
        [("svgInteractivity.setEvent", json!({"event": "onclick", "script": "one()"})), ("svgInteractivity.removeEvent", json!({"event": "onkeyup"}))]
    {
        assert_eq!(s.execute(command, &params).unwrap(), json!({"changed": 0}), "{command} {params}");
    }
    assert_eq!(undo_steps(&s), undo, "events that stay the same add no step");
    for bad in [json!({"event": "onclick", "script": "x()", "ids": null}), json!({"event": "onclick", "script": "x()", "id": "first"})] {
        assert!(s.execute("svgInteractivity.setEvent", &bad).is_err(), "{bad} does not fall back to the instance");
    }
    assert_eq!(events(&s, inst), start, "a refused call changes nothing");
    s.execute("svgInteractivity.setEvent", &json!({"ids": [other.0], "event": "onclick", "script": "other()"})).unwrap();
    assert_eq!((events(&s, other), events(&s, inst)), (owned(&[("onclick", "other()")]), start), "given ids name the objects");
}

/// The overprint values of the picked object are its own, not those of the other objects of the art, and a given `item`
/// reads that fill or stroke of it.
#[test]
fn overprint_of_a_picked_object_is_its_own() {
    let mut s = session();
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 60.0));
    s.execute("object.setOverprint", &json!({"fill": true, "ids": [a.0]})).unwrap();
    let inst = id(&s.execute("symbol.new", &json!({"name": "Pair", "ids": [a.0, b.0], "type": "dynamic"})).unwrap());
    let overprint = |s: &mut Session| {
        let info = s.execute("attributes.info", &json!({})).unwrap();
        (info["overprintFill"].clone(), info["overprintStroke"].clone())
    };
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [0]})).unwrap();
    assert_eq!(overprint(&mut s), (json!(true), json!(false)), "its fill overprints");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    assert_eq!(overprint(&mut s), (json!(false), json!(false)), "the other object does not overprint");

    // Two fills, the lower one overprinting. The art of a symbol of one object is that object, at the empty path.
    let c = square(&mut s, 110.0);
    s.execute("appearance.addFill", &json!({"ids": [c.0]})).unwrap();
    let items = node(&s, c).appearance.items.clone();
    let fills: Vec<usize> = (0..items.len()).filter(|i| items[*i].is_fill()).collect();
    s.execute("object.setOverprint", &json!({"fill": false, "ids": [c.0]})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true, "item": fills[0], "ids": [c.0]})).unwrap();
    let inst = id(&s.execute("symbol.new", &json!({"name": "Fills", "ids": [c.0], "type": "dynamic"})).unwrap());
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": []})).unwrap();
    assert_eq!(overprint(&mut s).0, Value::Null, "its fills differ");
    assert!(s.attributes_info().overprint_fill_differs);
    let mut of = |item: usize| s.execute("attributes.info", &json!({"item": item})).unwrap()["overprintFill"].clone();
    assert_eq!([of(fills[0]), of(fills[1]), of(items.len())], [json!(true), json!(false), Value::Null], "each item's own, none for no item");
}

#[test]
fn select_part_refuses_hidden_and_locked_objects_of_the_art() {
    let mut s = session();
    let (a, b, c) = (square(&mut s, 10.0), square(&mut s, 60.0), square(&mut s, 110.0));
    let group = id(&s.execute("object.group", &json!({"ids": [b.0, c.0]})).unwrap());
    let inst = id(&s.execute("symbol.new", &json!({"name": "Three", "ids": [a.0, group.0], "type": "dynamic"})).unwrap());
    // The art's first square is hidden and its group locked.
    let mut art = (*s.doc().unwrap().doc.symbols[0].art).clone();
    let children = art.children_mut().unwrap();
    std::sync::Arc::make_mut(&mut children[0]).visible = false;
    std::sync::Arc::make_mut(&mut children[1]).locked = true;
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).symbols[0].art = std::sync::Arc::new(art);
    for path in [json!([0]), json!([1]), json!([1, 0])] {
        let e = s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": path})).unwrap_err().to_string();
        assert!(e.contains("hidden or locked"), "{path}: {e}");
    }
    assert!(s.doc().unwrap().selection.symbol_part.is_none(), "nothing is picked");
    // With the art's group unlocked, a locked instance's objects are still not picked.
    let mut art = (*s.doc().unwrap().doc.symbols[0].art).clone();
    std::sync::Arc::make_mut(&mut art.children_mut().unwrap()[1]).locked = false;
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).symbols[0].art = std::sync::Arc::new(art);
    s.execute("object.lock", &json!({"ids": [inst.0]})).unwrap();
    let e = s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1, 1]})).unwrap_err().to_string();
    assert!(e.contains("hidden or locked"), "locked instance: {e}");
    s.execute("object.unlockAll", &json!({})).unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1, 1]})).unwrap();
}

/// An instance draws the root of its art even when that is hidden, so a Direct Selection click picks
/// an object in it, and its fill changes for that instance.
#[test]
fn a_click_picks_an_object_of_art_whose_root_is_hidden() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let mut art = (*s.doc().unwrap().doc.symbols[0].art).clone();
    art.visible = false;
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).symbols[0].art = std::sync::Arc::new(art);
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("directSelection", v).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 80.0, 30.0), v).unwrap();
    }
    let picked = s.doc().unwrap().selection.symbol_part.clone().expect("the click picks the object");
    assert_eq!((picked.instance, picked.path), (inst, vec![1]));
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!([pixel(&s, 30, 30), pixel(&s, 80, 30)], [[0, 0, 255, 255], RED]);
    assert!(s.doc().unwrap().selection.symbol_part.is_some(), "the object stays picked after the edit");
}

#[test]
fn a_cmd_click_with_the_selection_tool_keeps_the_instance_selected_whole() {
    // Cmd lends Direct Selection the Selection tool: the press picks one object of a dynamic
    // instance, and back with the Selection tool after the release, the instance stays selected,
    // whole, as choosing the Selection tool leaves it.
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    let cmd = Mods { cmd: true, ..Mods::default() };
    s.select_tool("selection", v).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 80.0, 30.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    assert!(s.doc().unwrap().selection.symbol_part.is_some(), "the lent tool picks the object");
    s.pointer(&PointerEvent::new(PointerKind::Up, 80.0, 30.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    let sel = &s.doc().unwrap().selection;
    assert_eq!((&sel.objects, &sel.symbol_part), (&vec![inst], &None));
}

#[test]
fn choosing_the_selection_tool_again_picks_the_instance_whole() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    assert!(s.doc().unwrap().selection.symbol_part.is_some());
    let before = node(&s, inst).kind.clone();
    let revision = s.doc().unwrap().revision;
    s.select_tool("selection", ViewInfo::default()).unwrap();
    assert!(s.doc().unwrap().selection.symbol_part.is_none());
    assert_ne!(s.doc().unwrap().revision, revision, "panels cached by revision read the instance");
    s.execute("object.nudge", &json!({"dx": 1})).unwrap();
    assert_ne!(node(&s, inst).kind, before, "the instance moves");
}

#[test]
fn the_eyedropper_sample_taken_for_a_picked_object_is_kept() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let green = square(&mut s, 150.0);
    s.execute("paint.setFill", &json!({"ids": [green.0], "color": "#00ff00"})).unwrap();
    let target = square(&mut s, 150.0);
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": green.0})).unwrap();
    assert_eq!(s.paint.fill.color().map(|c| c.to_hex()), Some("#00ff00".into()), "new art takes the sample's fill");
    // A reverse Eyedropper click with nothing selected applies that sample.
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.execute("appearance.copyFrom", &json!({"source": target.0, "reverse": true})).unwrap()["ids"], json!([target.0]));
    assert_eq!(node(&s, target).appearance.fill_paint().color().unwrap().to_hex(), "#00ff00");
}

#[test]
fn invert_and_complement_recolor_a_picked_object_for_its_instance_only() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let other = id(&s.execute("symbol.place", &json!({"name": "Pair", "x": 55, "y": 80})).unwrap());
    let art = s.doc().unwrap().doc.symbols[0].art.clone();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    let undo = undo_steps(&s);
    let r = s.execute("paint.invert", &json!({"stroke": false})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(undo_steps(&s), undo + 1, "one undo step");
    assert_eq!(symbol_part_fill(&s, inst), "#ffff00", "the picked object's own blue, inverted");
    assert_eq!(overrides(&s, inst), 1, "only the picked object changes");
    assert_eq!(overrides(&s, other), 0, "the other instance keeps the symbol's look");
    assert!(*s.doc().unwrap().doc.symbols[0].art == *art, "the symbol's art stays");
    assert_eq!(pixel(&s, 80, 30), [255, 255, 0, 255], "the changed object");
    assert_eq!(pixel(&s, 30, 30), BLUE, "its sibling keeps the symbol's look");
    s.execute("paint.complement", &json!({"stroke": false})).unwrap();
    assert_eq!(symbol_part_fill(&s, inst), "#0000ff", "the complement of yellow");
    assert_eq!(undo_steps(&s), undo + 2, "one undo step");
}

/// One change holds one paint, so Invert and Complement are refused for type whose characters
/// differ in color, and each character's color stays. A fill gives all of them one color.
#[test]
fn invert_and_complement_are_refused_for_picked_type_whose_characters_differ() {
    let mut s = session();
    let t = id(&s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [t.0], "color": "#ff0000"})).unwrap();
    let inst = id(&s.execute("symbol.new", &json!({"name": "Word", "ids": [t.0], "type": "dynamic"})).unwrap());
    let mut art = (*s.doc().unwrap().doc.symbols[0].art).clone();
    let NodeKind::Text(tx) = &mut art.kind else { panic!("type: {art:?}") };
    let mut second = tx.runs[0].clone();
    second.style.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    tx.runs.push(second);
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).symbols[0].art = std::sync::Arc::new(art);
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": []})).unwrap();
    let undo = undo_steps(&s);
    for cmd in ["paint.invert", "paint.complement"] {
        let e = s.execute(cmd, &json!({"stroke": false})).unwrap_err().to_string();
        assert!(e.contains(REFUSED), "{cmd}: {e}");
    }
    assert_eq!((overrides(&s, inst), undo_steps(&s)), (0, undo), "nothing changes");
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("paint.invert", &json!({"stroke": false})).unwrap();
    assert_eq!(symbol_part_fill(&s, inst), "#ff00ff", "one color inverts");
}

/// The color of the fill instance `inst`'s first change sets.
fn symbol_part_fill(s: &Session, inst: NodeId) -> String {
    let o = node(s, inst).extras().symbol_overrides[0].clone();
    o.fill.as_ref().and_then(|p| p.color()).map(|c| c.to_hex()).unwrap_or_else(|| panic!("a solid fill: {o:?}"))
}

/// The colors the Fill and Stroke proxies show, as `paint.proxies` replies them.
fn proxy_colors(s: &mut Session) -> (Option<String>, Option<String>) {
    let r = s.execute("paint.proxies", &json!({})).unwrap();
    assert_eq!((r["fillMixed"].clone(), r["strokeMixed"].clone()), (json!(false), json!(false)), "{r}");
    let (fill, stroke) = s.proxy_paints();
    assert_eq!((r["fill"].clone(), r["stroke"].clone()), (json!(fill), json!(stroke)));
    (fill.color().map(|c| c.to_hex()), stroke.color().map(|c| c.to_hex()))
}

#[test]
fn the_fill_and_stroke_proxies_show_the_picked_object() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    assert_eq!(proxy_colors(&mut s), (Some("#0000ff".into()), None), "the symbol's own paint");
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    assert_eq!(proxy_colors(&mut s), (Some("#ff0000".into()), Some("#00ff00".into())), "the object's own paint");
    // The other object of the same instance shows the symbol's paint.
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [0]})).unwrap();
    assert_eq!(proxy_colors(&mut s), (Some("#0000ff".into()), None));
}

#[test]
fn a_fitted_gradient_uses_the_picked_symbol_parts_bounds() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let d = &s.doc().unwrap().doc;
    let instance = d.node(inst).unwrap();
    let vectorcraft_doc::NodeKind::SymbolInstance { symbol, .. } = &instance.kind else { panic!("expected a symbol instance") };
    let art = &d.symbol(symbol).unwrap().art;
    let center = vectorcraft_doc::symbol_overrides::part(art, &[1]).unwrap().geometric_bounds().unwrap().center();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("paint.setFill", &json!({"fitGradient": true, "gradient": {"kind": "radial", "start": [400, 500], "end": [400, 510], "aspect": 65}}))
        .unwrap();
    let picked = node(&s, inst);
    let Some(Paint::Gradient(g)) = &picked.extras().symbol_overrides[0].fill else { panic!("expected a gradient fill override") };
    let geom = g.geom.unwrap();
    assert!(geom.start.distance(center) < 1e-9, "{geom:?}");
    assert!((geom.aspect - 0.65).abs() < 1e-9 && (geom.angle_deg() + 90.0).abs() < 1e-9, "{geom:?}");
}

/// With an object of a dynamic symbol instance picked and the Live Paint Bucket active, the stroke
/// weight commands step the weight the bucket paints with and leave the instance as it is.
#[test]
fn live_paint_bucket_weight_steps_with_a_picked_symbol_object() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
    s.paint.stroke_width = 2.0;
    for (cmd, weight) in [("stroke.weightUp", 3.0), ("stroke.weightDown", 2.0)] {
        assert_eq!(s.execute(cmd, &json!({})).unwrap()["objects"], 0, "{cmd}");
        assert_eq!(s.paint.stroke_width, weight, "{cmd}");
    }
    assert_eq!(overrides(&s, inst), 0);
}

/// With an object of a dynamic symbol instance picked and the Live Paint Bucket active, a gradient
/// stop of the bucket's fill can be selected and cleared, and the instance keeps its art.
#[test]
fn live_paint_bucket_selects_its_gradient_stop_with_a_picked_symbol_object() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
    s.fill_active = true;
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    assert_eq!(s.selected_stop(), Some(1));
    s.execute("gradient.selectStop", &json!({"index": null})).unwrap();
    assert_eq!(s.selected_stop(), None);
    assert_eq!(overrides(&s, inst), 0);
}

#[test]
fn selecting_a_guide_too_lets_go_of_the_picked_object() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let g = s.execute("guide.add", &json!({"vertical": true, "pos": 150})).unwrap()["index"].as_u64().unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("guide.select", &json!({"indexes": [g], "toggle": true})).unwrap();
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.guides.len(), sel.symbol_part), (vec![inst], 1, None));
    // Paint now goes to the instance, not to the object.
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(overrides(&s, inst), 0);
    // Pruning a selection with a guide in it lets go of the object as well.
    let mut sel = s.doc().unwrap().selection.clone();
    sel.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![1] });
    sel.prune(&s.doc().unwrap().doc);
    assert_eq!(sel.symbol_part, None);
}

/// A dynamic symbol with 9-slice guides at 25%: a 100 × 100 frame at (50, 50), a 10 × 10 square
/// in its top-left corner and one in its center; its instance resized to 300 × 100.
fn sliced_panel() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let rect =
        |s: &mut Session, x: f64, y: f64, w: f64| id(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": w})).unwrap()).0;
    let ids = [rect(&mut s, 50.0, 50.0, 100.0), rect(&mut s, 50.0, 50.0, 10.0), rect(&mut s, 95.0, 95.0, 10.0)];
    let inst = id(&s.execute("symbol.new", &json!({"name": "Panel", "ids": ids, "type": "dynamic", "nineSlice": true})).unwrap());
    s.execute("object.setBounds", &json!({"x": 50, "y": 50, "width": 300, "height": 100, "reference": 0})).unwrap();
    (s, inst)
}

#[test]
fn direct_selection_picks_and_outlines_the_object_where_a_9_slice_instance_draws_it() {
    let (mut s, inst) = sliced_panel();
    let part_box = |s: &Session, path: &[u32]| {
        let d = &s.doc().unwrap().doc;
        let o = vectorcraft_doc::hit::symbol_part_outline(d, d.node(inst).unwrap(), path).unwrap();
        craft_geom::kurbo::Shape::bounding_box(&o)
    };
    let close = |a: Rect, b: Rect| [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() < 1e-6);
    // The center cell (75..125 of the art) is drawn at 75..325, so the center square at 175..225;
    // placed by the instance's transform alone it would be at 185..215.
    assert!(close(part_box(&s, &[2]), Rect::new(175.0, 95.0, 225.0, 105.0)), "{:?}", part_box(&s, &[2]));
    assert!(close(part_box(&s, &[1]), Rect::new(50.0, 50.0, 60.0, 60.0)), "the corner keeps its size: {:?}", part_box(&s, &[1]));
    direct(&mut s, (177.0, 100.0), (177.0, 100.0), Mods::default());
    assert_eq!(s.doc().unwrap().selection.symbol_part, Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![2] }));
    direct(&mut s, (165.0, 100.0), (165.0, 100.0), Mods::default());
    let picked = s.doc().unwrap().selection.symbol_part.clone().map(|p| p.path);
    assert_ne!(picked, Some(vec![2]), "where the square is not drawn");
}

/// An object that is drawn once in each 9-slice cell it reaches, rather than cut at the guides
/// (here area type), is outlined where its copies are drawn.
#[test]
fn the_outline_of_an_object_drawn_in_each_9_slice_cell_matches_what_is_drawn() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let frame = id(&s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()).0;
    let area = json!({"width": 80, "height": 10});
    let text = id(&s.execute("text.create", &json!({"x": 60, "y": 95, "area": area, "size": 6, "text": "Hi"})).unwrap()).0;
    let ids = [frame, text];
    let inst = id(&s.execute("symbol.new", &json!({"name": "Bar", "ids": ids, "type": "dynamic", "nineSlice": true})).unwrap());
    s.execute("object.setBounds", &json!({"x": 50, "y": 50, "width": 300, "height": 100, "reference": 0})).unwrap();
    let d = &s.doc().unwrap().doc;
    let o = vectorcraft_doc::hit::symbol_part_outline(d, d.node(inst).unwrap(), &[1]).unwrap();
    let b = craft_geom::kurbo::Shape::bounding_box(&o);
    // The left copy is drawn at 60..75, the center one (placed whole it reaches 0..400) at 75..325
    // and the right one at 325..340.
    let want = Rect::new(60.0, 95.0, 340.0, 105.0);
    assert!([(b.x0, want.x0), (b.y0, want.y0), (b.x1, want.x1), (b.y1, want.y1)].iter().all(|(x, y)| (x - y).abs() < 1e-6), "{b:?}");
}

#[test]
fn direct_selection_picks_a_static_instance_whole_as_before() {
    let mut s = session();
    let inst = pair(&mut s, "static");
    direct(&mut s, (80.0, 30.0), (80.0, 30.0), Mods::default());
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.symbol_part), (vec![inst], None));
    assert!(s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).is_err(), "a static symbol");
    // A dynamic one: Alt picks the instance whole, and a path naming no object is refused.
    s.execute("symbol.options", &json!({"name": "Pair", "type": "dynamic"})).unwrap();
    direct(&mut s, (80.0, 30.0), (80.0, 30.0), Mods { alt: true, ..Mods::default() });
    assert!(s.doc().unwrap().selection.symbol_part.is_none());
    assert!(s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [2]})).is_err());
    assert!(s.execute("symbol.instance.selectPart", &json!({"path": [1]})).is_err(), "no id");
    // Making the symbol static again lets go of the picked object.
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("symbol.options", &json!({"name": "Pair", "type": "static"})).unwrap();
    assert!(s.doc().unwrap().selection.symbol_part.is_none());
}

#[test]
fn dynamic_symbols_and_their_changes_round_trip_and_old_documents_save_as_before() {
    let mut s = session();
    pair(&mut s, "static");
    let json = serde_json::to_string(&s.doc().unwrap().doc).unwrap();
    assert!(!json.contains("\"dynamic\"") && !json.contains("symbol_overrides"), "nothing new is written for static symbols");
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000", "opacity": 25})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert!(back.symbols[0].dynamic);
    assert_eq!(back.node(inst).unwrap().extras().symbol_overrides, doc.node(inst).unwrap().extras().symbol_overrides);
    assert_eq!(back.symbols, doc.symbols);
}

#[test]
fn a_swatch_or_color_only_a_picked_objects_paint_uses_counts_as_used() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let inst = pair(&mut s, "dynamic");
    let unused = |s: &mut Session| s.execute("swatch.unused", &json!({})).unwrap()["names"].clone();
    assert!(unused(&mut s).as_array().unwrap().contains(&json!("Brand")));
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Brand"})).unwrap();
    assert!(!unused(&mut s).as_array().unwrap().contains(&json!("Brand")), "only the object's own paint uses it");
    let colors = s.execute("recolor.colors", &json!({"ids": [inst.0]})).unwrap();
    assert!(colors["colors"].as_array().unwrap().iter().any(|c| c["hex"] == "#ff0000" && c["swatch"] == "Brand"), "{colors}");
    // A swatch edit maps the same paint once.
    s.execute("swatch.edit", &json!({"name": "Brand", "color": "#00ff00"})).unwrap();
    assert_eq!(symbol_part_fill(&s, inst), "#00ff00");
}

/// A path of a compound path gives the paint of the compound path, which holds it.
#[test]
fn the_eyedropper_samples_a_compound_path_through_its_member() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let (a, b) = (square(&mut s, 120.0), square(&mut s, 170.0));
    let compound = id(&s.execute("object.compoundPath.make", &json!({"ids": [a.0, b.0]})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [compound.0], "color": "#00ff00"})).unwrap();
    let member = node(&s, compound).children().unwrap()[0].id;
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": member.0})).unwrap();
    assert_eq!(symbol_part_fill(&s, inst), "#00ff00");
    assert_eq!(pixel(&s, 80, 30), [0, 255, 0, 255]);
}

/// A Cmd-drag lends the Selection tool, or with Alt Group Selection, which act on the whole instance.
#[test]
fn a_lent_selection_tool_moves_the_instance_of_a_picked_object() {
    let cmd = Mods { cmd: true, ..Mods::default() };
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    direct(&mut s, (80.0, 30.0), (80.0, 30.0), Mods::default());
    assert!(s.doc().unwrap().selection.symbol_part.is_some());
    let before = node(&s, inst).kind.clone();
    direct(&mut s, (80.0, 30.0), (100.0, 40.0), cmd);
    assert!(s.doc().unwrap().selection.symbol_part.is_none());
    assert_ne!(node(&s, inst).kind, before, "the instance moves");

    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    direct(&mut s, (80.0, 30.0), (80.0, 30.0), Mods::default());
    direct(&mut s, (80.0, 30.0), (80.0, 30.0), Mods { alt: true, ..cmd });
    assert!(s.doc().unwrap().selection.symbol_part.is_none(), "Group Selection selects the instance whole");
    assert_eq!(s.doc().unwrap().selection.objects, [inst]);
    // A plain Direct Selection click picks the object again once the tool is back.
    direct(&mut s, (80.0, 30.0), (80.0, 30.0), Mods::default());
    assert!(s.doc().unwrap().selection.symbol_part.is_some());
}

/// The commands that change nothing in the document read the instance of a picked object, so the
/// Attributes and CSS Properties panels and the others keep showing it.
#[test]
fn read_only_commands_read_the_instance_of_a_picked_object() {
    let mut failures = Vec::new();
    for spec in crate::cmd::command_specs().iter().filter(|c| !c.journal && crate::runs_with_empty_params(c.id)) {
        let mut s = session();
        let inst = pair(&mut s, "dynamic");
        s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        if let Err(e) = s.execute(spec.id, &json!({}))
            && e.to_string().contains("symbol instance")
        {
            failures.push(format!("{}: {e}", spec.id));
        }
        if s.doc().is_ok_and(|st| st.doc != doc) {
            failures.push(format!("{}: the document changed", spec.id));
        }
        // A command run after one of these is refused as before.
        if s.doc().is_ok_and(|st| st.selection.symbol_part.is_some()) && s.execute("object.hide", &json!({})).is_ok() {
            failures.push(format!("{}: the refusal stays off afterward", spec.id));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("css.selection", &json!({})).unwrap();
    s.execute("attributes.info", &json!({})).unwrap();
}

/// Export CSS writes a file and changes nothing in the document, so it reads the instance of a
/// picked object as it reads an instance selected whole, and the next edit is refused as before.
#[test]
fn css_export_reads_the_instance_of_a_picked_object() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("select.set", &json!({"ids": [inst.0]})).unwrap();
    let whole = s.execute("css.export", &json!({})).unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let picked = s.execute("css.export", &json!({})).unwrap();
    assert_eq!(picked["rules"], 1);
    assert_eq!(picked["data"], whole["data"]);
    assert!(s.doc().unwrap().doc == doc, "the document changed");
    assert!(s.doc().unwrap().selection.symbol_part.is_some());
    assert!(s.execute("object.hide", &json!({})).is_err());
}

/// A drag that moved nothing leaves Transform Again repeating the last real transformation.
#[test]
fn a_refused_drag_of_a_picked_object_is_not_kept_for_transform_again() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    direct(&mut s, (80.0, 30.0), (80.0, 30.0), Mods::default());
    assert!(s.doc().unwrap().selection.symbol_part.is_some());
    direct(&mut s, (80.0, 30.0), (120.0, 60.0), Mods::default());
    assert!(s.doc().unwrap().last_transform.is_none(), "{:?}", s.doc().unwrap().last_transform);
    assert_eq!(s.doc().unwrap().selection.objects, [inst]);
}

/// A bad `target` or `aligned` on a paint command is refused with an object picked too.
#[test]
fn bad_paint_parameters_leave_a_picked_object_alone() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    let undo = undo_steps(&s);
    for (cmd, p) in [
        ("paint.setFill", json!({"color": "#ff0000", "target": "bogus"})),
        ("paint.setStroke", json!({"color": "#ff0000", "target": "bogus"})),
        ("paint.invert", json!({"target": "bogus"})),
        ("paint.complement", json!({"target": "bogus"})),
        ("paint.setFill", json!({"color": "#ff0000", "aligned": "yes"})),
    ] {
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains("`target` must") || e.contains("aligned"), "{cmd} {p}: {e}");
        assert_eq!(overrides(&s, inst), 0, "{cmd} {p}");
    }
    assert_eq!(undo_steps(&s), undo, "no undo step");
}

/// An object picked while Replace read its file: the instance selected when Place started is
/// selected again first, so a replay of the journal replaces it.
#[test]
fn a_replace_that_finishes_after_an_object_was_picked_selects_the_instance_again() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("select.set", &json!({"ids": [inst.0]})).unwrap();
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect width='9' height='9'/></svg>";
    let p = json!({"name": "a.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes()), "replace": true});
    let read = s.prepare_place(&p).unwrap().read().unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.place_read(read).unwrap();
    assert!(s.doc().unwrap().doc.node(inst).is_none());
    let last: Vec<_> = s.journal.iter().rev().take(2).rev().map(|(id, _)| id.clone()).collect();
    assert_eq!(last, ["select.set", "file.place"]);
}

/// The names `symbol.list` lists, and how many instances it counts for Card.
fn listed(s: &mut Session) -> (Vec<String>, Value) {
    let list = s.execute("symbol.list", &json!({})).unwrap()["symbols"].as_array().unwrap().clone();
    let card = list.iter().find(|y| y["type"] == "dynamic").map_or(Value::Null, |y| y["instances"].clone());
    (list.iter().map(|y| y["name"].as_str().unwrap().to_string()).collect(), card)
}

/// The names of the document's symbols, the variants that the Symbols panel leaves out included.
fn symbols(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.symbols.iter().map(|y| y.name.clone()).collect()
}

/// Replace Symbol with a path replaces the symbol nested in one instance's art, at the new symbol's
/// own size in the same place: the other instance, the symbol and the Symbols panel's list stay as
/// they are, the SVG export and the bounds follow, and Reset and Undo bring the nested symbol back.
#[test]
fn a_nested_symbol_is_replaced_for_one_instance_alone_and_reset_brings_it_back() {
    let mut s = session();
    let (inst, other) = card(&mut s);
    let before = page(&s);
    let bounds = |s: &Session| s.doc().unwrap().doc.bounds_of(&[inst], true).unwrap();
    assert_eq!((pixel(&s, 30, 30), pixel(&s, 30, 80)), (BLUE, BLUE));
    assert!((bounds(&s).x0 - 10.0).abs() < 1e-6);
    let undo = undo_steps(&s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    assert_eq!(undo_steps(&s), undo + 1, "one undo step");
    assert!(matches!(node(&s, inst).kind, NodeKind::SymbolInstance { .. }), "still an instance");
    assert_eq!(pixel(&s, 30, 30), RED, "Star in Dot's place");
    assert_ne!(pixel(&s, 13, 30), BLUE, "at Star's own size");
    assert_eq!(pixel(&s, 80, 30), BLUE, "the rest of the art stays");
    assert_eq!(pixel(&s, 30, 80), BLUE, "the other instance keeps Dot");
    assert!((bounds(&s).x0 - 20.0).abs() < 1e-6, "the bounds are the replacement's: {:?}", bounds(&s));
    assert_eq!(listed(&mut s), (["Star", "Dot", "Card"].map(String::from).to_vec(), json!(2)));
    assert_eq!(s.execute("symbol.unused", &json!({})).unwrap()["names"], json!([]), "Star is used now");
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(svg["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(svg.to_ascii_lowercase().contains("#ff0000") || svg.contains("rgb(255,0,0)"), "{svg}");
    // The same replacement again records nothing, for this instance or a second one with it.
    let undo = undo_steps(&s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    assert_eq!(undo_steps(&s), undo, "no undo step");
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [other.0], "path": [0]})).unwrap();
    assert_eq!(pixel(&s, 30, 80), RED);
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 4, "both instances share one variant of Card");
    // A saved document keeps the replacement and the list.
    let doc = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(back.symbol_variants(), doc.symbol_variants());
    assert_eq!(back.listed_symbols().count(), 3);
    let r = s.execute("symbol.instance.reset", &json!({"ids": [inst.0, other.0]})).unwrap();
    assert_eq!(r["ids"], json!([inst.0, other.0]));
    assert_eq!(page(&s), before);
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 3, "the variant goes with its last instance");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((pixel(&s, 30, 30), pixel(&s, 30, 80)), (RED, RED));
}

/// A Direct Selection click selects the nested instance, and Replace Symbol without `ids`, `id` or
/// `path` then replaces it alone; the nested instance's own symbol takes the replacement back. An
/// appearance change of another object of the art stays through both.
#[test]
fn replace_symbol_replaces_the_nested_instance_selected_with_direct_selection() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
    direct(&mut s, (30.0, 30.0), (30.0, 30.0), Mods::default());
    let picked = |s: &Session| {
        let st = s.doc().unwrap();
        crate::cmd::picked_nested_symbol(&st.doc, &st.selection)
    };
    assert_eq!(picked(&s).as_deref(), Some("Dot"));
    s.execute("symbol.replace", &json!({"name": "Star"})).unwrap();
    assert_eq!(picked(&s).as_deref(), Some("Star"), "the replacement stays selected");
    assert_eq!((pixel(&s, 30, 30), pixel(&s, 80, 30), pixel(&s, 30, 80)), (RED, RED, BLUE));
    s.execute("symbol.replace", &json!({"name": "Dot"})).unwrap();
    assert_eq!(picked(&s).as_deref(), Some("Dot"));
    assert_eq!((pixel(&s, 30, 30), pixel(&s, 80, 30)), (BLUE, RED), "Dot again, and the change of the square stays");
    let name = |s: &Session| match node(s, inst).kind {
        NodeKind::SymbolInstance { symbol, .. } => symbol,
        _ => panic!("an instance"),
    };
    assert_eq!(name(&s), "Card");
    // With `ids`, the instance itself is replaced.
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0]})).unwrap();
    assert_eq!(name(&s), "Star");
}

#[test]
fn replacing_a_nested_symbol_refuses_a_static_symbol_a_bad_path_and_a_cycle() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    let undo = undo_steps(&s);
    for (p, why) in [
        (json!({"name": "Star", "ids": [inst.0], "path": [1]}), "not a symbol instance"),
        (json!({"name": "Star", "ids": [inst.0], "path": []}), "not a symbol instance"),
        (json!({"name": "Star", "ids": [inst.0], "path": [2]}), "no object at path"),
        (json!({"name": "Star", "ids": [inst.0], "path": [-1]}), "path"),
        (json!({"name": "Star", "ids": [inst.0], "path": "0"}), "path"),
        (json!({"name": "Moon", "ids": [inst.0], "path": [0]}), "Moon"),
        (json!({"name": "Card", "ids": [inst.0], "path": [0]}), "itself"),
    ] {
        let e = s.execute("symbol.replace", &p).unwrap_err().to_string();
        assert!(e.contains(why), "{p}: {e}");
        assert_eq!((undo_steps(&s), s.doc().unwrap().doc.symbols.len()), (undo, 3), "{p}");
    }
    s.execute("symbol.options", &json!({"name": "Card", "type": "static"})).unwrap();
    let e = s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap_err().to_string();
    assert!(e.contains("static"), "{e}");
}

/// An instance with a replaced nested symbol stays linked: an edit of the dynamic symbol's art, of
/// the replacement's art and a rename reach it. Making the symbol static and deleting the
/// replacement show the symbol's own nested symbol again.
#[test]
fn an_instance_with_a_replaced_nested_symbol_follows_its_symbols() {
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    let mut s = session();
    let (inst, _) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    let paint = |s: &mut Session, name: &str, to: Color| {
        s.edit("paint", |d, _| {
            let sym = d.symbols.iter_mut().find(|y| y.name == name).ok_or(EngineError::Other("no symbol".into()))?;
            let n = vectorcraft_doc::swatches::map_shared_solid_paints(&mut sym.art, &mut |c, _, _| {
                *c = to;
                true
            });
            assert!(n > 0);
            Ok(())
        })
        .unwrap();
    };
    paint(&mut s, "Card", Color::rgb(0.0, 1.0, 0.0));
    assert_eq!((pixel(&s, 30, 30), pixel(&s, 80, 30)), (RED, GREEN), "the symbol's edit, with the replacement");
    s.execute("symbol.options", &json!({"name": "Star", "newName": "Sun"})).unwrap();
    s.execute("symbol.options", &json!({"name": "Card", "newName": "Badge"})).unwrap();
    assert_eq!(pixel(&s, 30, 30), RED);
    assert_eq!(listed(&mut s), (["Sun", "Dot", "Badge"].map(String::from).to_vec(), json!(2)));
    assert_eq!(symbols(&s), ["Sun", "Dot", "Badge", "Badge [0: Sun]"], "the variant is named after both");
    paint(&mut s, "Sun", Color::rgb(0.0, 1.0, 0.0));
    assert_eq!(pixel(&s, 30, 30), GREEN, "the replacement's own edit");
    s.execute("symbol.options", &json!({"name": "Badge", "type": "static"})).unwrap();
    assert_eq!(pixel(&s, 30, 30), BLUE, "a static symbol's instances show its own art");
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 3);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pixel(&s, 30, 30), GREEN);
    s.execute("symbol.delete", &json!({"name": "Sun"})).unwrap();
    assert_eq!(pixel(&s, 30, 30), BLUE, "without the replacement's symbol");
    assert_eq!(listed(&mut s), (["Dot", "Badge"].map(String::from).to_vec(), json!(2)));
}

/// Select › Same › Symbol Instance takes an instance with a replaced nested symbol as one of its
/// dynamic symbol's, and Align to Pixel Grid moves it as it moves the others.
#[test]
fn an_instance_with_a_replaced_nested_symbol_counts_as_one_of_its_symbol() {
    let mut s = session();
    let (inst, other) = card(&mut s);
    let near = id(&s.execute("symbol.place", &json!({"name": "Card", "x": 55.3, "y": 30})).unwrap());
    let own = id(&s.execute("symbol.place", &json!({"name": "Card", "x": 55.3, "y": 80})).unwrap());
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [own.0], "path": [0]})).unwrap();
    for picked in [inst, own] {
        s.execute("select.set", &json!({"ids": [picked.0]})).unwrap();
        let mut ids = [inst.0, other.0, near.0, own.0];
        ids.sort_unstable();
        assert_eq!(s.execute("select.same.symbolInstance", &json!({})).unwrap()["count"], 4);
        let mut got: Vec<u64> = s.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
        got.sort_unstable();
        assert_eq!(got, ids);
    }
    let x = |s: &Session, id: NodeId| match node(s, id).kind {
        NodeKind::SymbolInstance { xf, .. } => xf.as_coeffs()[4],
        _ => panic!("an instance"),
    };
    let was = x(&s, near);
    s.execute("symbol.options", &json!({"name": "Card", "alignToPixelGrid": true})).unwrap();
    assert!((x(&s, near) - was).abs() > 0.1, "the plain instance goes on the grid");
    assert!((x(&s, near) - x(&s, own)).abs() < 1e-9, "and so does the changed one: {} vs {}", x(&s, near), x(&s, own));
}

/// Cut drops the variant with its last instance, and Paste in the same document links the instance
/// again: it follows its symbol's name, and Reset brings the nested symbol back.
#[test]
fn a_cut_instance_with_a_replaced_nested_symbol_is_pasted_linked() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    s.execute("select.set", &json!({"ids": [inst.0]})).unwrap();
    s.execute("edit.cut", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 3, "the variant goes with its instance");
    s.execute("edit.pasteInPlace", &json!({})).unwrap();
    assert_eq!(pixel(&s, 30, 30), RED);
    assert_eq!(listed(&mut s), (["Star", "Dot", "Card"].map(String::from).to_vec(), json!(2)));
    s.execute("symbol.instance.reset", &json!({})).unwrap();
    assert_eq!(pixel(&s, 30, 30), BLUE);
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 3);
}

/// A cut instance pasted after its replacement symbol was renamed to a numbered copy of its name, which
/// the paste uses, stays linked with the renamed symbol as its replacement.
#[test]
fn a_cut_instance_is_pasted_linked_after_its_replacement_symbol_was_numbered() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    s.execute("select.set", &json!({"ids": [inst.0]})).unwrap();
    s.execute("edit.cut", &json!({})).unwrap();
    s.execute("symbol.options", &json!({"name": "Star", "newName": "Star 2"})).unwrap();
    s.execute("edit.pasteInPlace", &json!({})).unwrap();
    assert_eq!((pixel(&s, 30, 30), pixel(&s, 80, 30)), (RED, BLUE));
    assert_eq!(listed(&mut s), (["Star 2", "Dot", "Card"].map(String::from).to_vec(), json!(2)));
    let variants = s.doc().unwrap().doc.symbol_variants();
    assert_eq!(variants.iter().map(|(_, v)| v.swaps[0].symbol.as_str()).collect::<Vec<_>>(), ["Star 2"]);
}

/// A pasted instance with a replaced nested symbol draws the art that its symbol has now, with the replacement in it.
/// Paste centers it by that art, in one undo step.
#[test]
fn a_cut_instance_is_centered_by_the_art_its_symbol_has_at_the_paste() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    let was = s.doc().unwrap().doc.bounds_of(&[inst], true).unwrap();
    s.execute("select.set", &json!({"ids": [inst.0]})).unwrap();
    s.execute("edit.cut", &json!({})).unwrap();
    s.edit("Move", |d, _| {
        // The square moves 40 pt as the instances draw it. The art has units of its own.
        let by = d.symbol_natural_xf("Card").inverse() * craft_geom::Point::new(40.0, 0.0);
        let sym = d.symbols.iter_mut().find(|y| y.name == "Card").ok_or(EngineError::Other("no symbol".into()))?;
        let square = &mut std::sync::Arc::make_mut(&mut sym.art).children_mut().unwrap()[1];
        std::sync::Arc::make_mut(square).transform(craft_geom::Affine::translate(by.to_vec2()), false);
        Ok(())
    })
    .unwrap();
    let undo = undo_steps(&s);
    let pasted = s.execute("edit.paste", &json!({"center": [100, 50]})).unwrap()["ids"][0].as_u64().unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[NodeId(pasted)], true).unwrap();
    assert!((b.width() - was.width() - 40.0).abs() < 1e-6, "CONTROL: it draws the wider art: {b:?} from {was:?}");
    assert!((b.center() - craft_geom::Point::new(100.0, 50.0)).hypot() < 1e-6, "{b:?}");
    assert_eq!(undo_steps(&s), undo + 1);
}

/// Pasting a cut instance after its symbol's art was put in another order keeps what the instance
/// showed, as an instance of an ordinary symbol.
#[test]
fn a_cut_instance_keeps_its_look_when_its_symbols_objects_moved() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    s.execute("select.set", &json!({"ids": [inst.0]})).unwrap();
    s.execute("edit.cut", &json!({})).unwrap();
    s.edit("Reorder", |d, _| {
        let sym = d.symbols.iter_mut().find(|y| y.name == "Card").ok_or(EngineError::Other("no symbol".into()))?;
        std::sync::Arc::make_mut(&mut sym.art).children_mut().unwrap().reverse();
        Ok(())
    })
    .unwrap();
    s.execute("edit.pasteInPlace", &json!({})).unwrap();
    assert_eq!((pixel(&s, 30, 30), pixel(&s, 80, 30)), (RED, BLUE));
    let d = &s.doc().unwrap().doc;
    assert!(d.symbol_variants().is_empty());
    assert_eq!(d.listed_symbols().count(), 4);
}

/// Pasting a cut instance after its symbol was made static, or after the replacement symbol was
/// redefined to hold it, keeps what the instance showed, as an instance of an ordinary symbol.
#[test]
fn a_cut_instance_keeps_its_look_when_its_symbol_cannot_have_the_replacement_any_more() {
    for held in [false, true] {
        let mut s = session();
        let (inst, other) = card(&mut s);
        s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
        s.execute("select.set", &json!({"ids": [inst.0]})).unwrap();
        s.execute("edit.cut", &json!({})).unwrap();
        if held {
            s.execute("symbol.update", &json!({"name": "Star", "ids": [other.0]})).unwrap();
        } else {
            s.execute("symbol.options", &json!({"name": "Card", "type": "static"})).unwrap();
        }
        s.execute("edit.pasteInPlace", &json!({})).unwrap();
        let pasted = s.doc().unwrap().selection.objects[0];
        let NodeKind::SymbolInstance { symbol, .. } = node(&s, pasted).kind else { panic!("an instance") };
        let d = &s.doc().unwrap().doc;
        assert!(d.symbol_variants().is_empty(), "held: {held}");
        let art = d.listed_symbols().find(|y| y.name == symbol).unwrap().art.clone();
        assert!(matches!(&art.children().unwrap()[0].kind, NodeKind::SymbolInstance { symbol, .. } if symbol.starts_with("Star")), "held: {held}");
    }
}

/// A changed instance's symbol that only a graphic on a type path's 3D effect or an inline graphic of
/// type still draws stays in the document, and so do the symbols it is made of.
#[test]
fn a_variant_that_only_type_draws_stays() {
    for on_path in [true, false] {
        let mut s = session();
        let (inst, _) = card(&mut s);
        s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
        let area = json!({"x": 100, "y": 50, "area": {"width": 60, "height": 40}, "text": "Ink"});
        let text = id(&s.execute("text.create", &area).unwrap());
        s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": "Dot"})).unwrap();
        let solid = square(&mut s, 150.0);
        s.execute("select.set", &json!({"ids": [solid.0]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null})).unwrap();
        s.execute("threeD.mapGraphic", &json!({"symbol": "Card [0: Star]", "ids": [solid.0]})).unwrap();
        let extruded = (*node(&s, solid).appearance).clone();
        let NodeKind::Text(t) = &mut std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(text).unwrap().kind else { panic!("type") };
        if on_path {
            t.type_path_paint = Some(Box::new(extruded));
        } else {
            t.runs.iter_mut().find_map(|r| r.inline.as_mut()).unwrap().symbol = "Card [0: Star]".into();
        }
        s.execute("edit.clear", &json!({"ids": [solid.0]})).unwrap();
        s.execute("edit.clear", &json!({"ids": [inst.0]})).unwrap();
        assert_eq!(symbols(&s), ["Star", "Dot", "Card", "Card [0: Star]"], "on a type path: {on_path}");
        assert!(!s.execute("symbol.unused", &json!({})).unwrap()["names"].as_array().unwrap().contains(&json!("Star")));
        s.execute("edit.clear", &json!({"ids": [text.0]})).unwrap();
        assert_eq!(symbols(&s), ["Star", "Dot", "Card"], "on a type path: {on_path}");
    }
}

/// An unnamed instance of a symbol's variant has the symbol's name, so the group of that name around
/// it is needless: the Template Repeater places the instance in its stead.
#[test]
fn a_needless_group_around_a_variants_instance_leaves_the_template_its_source() {
    let mut s = session();
    let (inst, other) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [other.0]})).unwrap();
    let source = id(&s.execute("object.group", &json!({"ids": [inst.0]})).unwrap());
    let (area, boundary) = (square(&mut s, 110.0), square(&mut s, 150.0));
    let template = id(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
    s.edit("Name", |d, _| {
        for n in [area, source] {
            d.node_mut(n).ok_or(EngineError::NoNode(n))?.name = Some("Card".into());
        }
        d.node_mut(inst).ok_or(EngineError::NoNode(inst))?.name = None;
        Ok(())
    })
    .unwrap();
    let make = json!({"ids": [boundary.0, source.0, template.0], "boundary": boundary.0, "geometry": "template", "templateId": template.0});
    let repeater = id(&s.execute("object.repeater.make", &make).unwrap());
    let NodeKind::SymbolInstance { symbol, .. } = node(&s, inst).kind else { panic!("an instance") };
    assert_ne!(symbol, "Card", "the instance draws a variant");
    s.execute("select.set", &json!({"ids": [source.0]})).unwrap();
    let fixed = s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessGroups"], "scope": "selection"})).unwrap();
    assert_eq!(fixed["total"], 1);
    assert_eq!(s.doc().unwrap().doc.parent_of(inst), Some(repeater));
    let (copies, left) = copies_and_source(&s, repeater);
    assert_eq!(left.id, inst);
    assert_ne!(copies, 0);
}

/// A Template Repeater pasted into its own document keeps the name its source has, so an unnamed
/// source with a replaced nested symbol follows its dynamic symbol's name like the copied one.
#[test]
fn a_pasted_template_repeaters_source_keeps_its_own_name() {
    for own in [None, Some("Card")] {
        for (take, through_the_system) in [("edit.copy", false), ("edit.cut", false), ("edit.copy", true)] {
            let mut s = session();
            let repeater = template_of_a_changed_instance(&mut s);
            s.edit("Name", |d, _| {
                let n = d.node_mut(repeater).ok_or(EngineError::NoNode(repeater))?;
                let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a Repeater") };
                for source in spec.source.iter_mut().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })) {
                    std::sync::Arc::make_mut(source).name = own.map(str::to_string);
                }
                Ok(())
            })
            .unwrap();
            let (copies, _) = copies_and_source(&s, repeater);
            assert_ne!(copies, 0);
            s.execute("select.set", &json!({"ids": [repeater.0]})).unwrap();
            s.execute(take, &json!({})).unwrap();
            if through_the_system {
                s.clipboard = Clipboard::from_private(&s.clipboard.to_private()).unwrap();
            }
            s.execute("edit.pasteInPlace", &json!({})).unwrap();
            let pasted = s.doc().unwrap().selection.objects[0];
            assert_ne!(pasted, repeater);
            let what = format!("{own:?} {take} {through_the_system}");
            let (count, source) = copies_and_source(&s, pasted);
            assert_eq!((count, source.name.as_deref()), (copies, own), "{what}");
            s.execute("symbol.options", &json!({"name": "Card", "newName": "Badge"})).unwrap();
            let NodeKind::Repeat(spec) = node(&s, pasted).kind else { panic!("a Repeater") };
            let doc = &s.doc().unwrap().doc;
            let name = |n: &std::sync::Arc<Node>| vectorcraft_doc::repeater_template::template_name_in(n, Some(doc)) == Some(own.unwrap_or("Badge"));
            assert!(spec.source.iter().any(name), "{what}");
            // The area takes the new name with the source that fills it by its symbol's.
            assert_eq!(spec.transforms(Some(doc)).len(), copies, "{what}");
        }
    }
}

/// Copied type is measured again after the fonts change. The unnamed source of a Template Repeater
/// copied with it stays unnamed and linked, and the clipboard holds no other symbols than before.
#[test]
fn a_copied_template_source_stays_unnamed_when_copied_type_is_measured_again() {
    let mut s = session();
    let repeater = template_of_a_changed_instance(&mut s);
    let (copies, _) = copies_and_source(&s, repeater);
    let text = id(&s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Ink"})).unwrap());
    s.execute("select.set", &json!({"ids": [repeater.0, text.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let names = |s: &Session| s.clipboard.symbols.iter().map(|y| y.name.clone()).collect::<Vec<_>>();
    let held = names(&s);
    let copied = |s: &mut Session| match s.clipboard.nodes.iter_mut().find_map(|n| if let NodeKind::Text(t) = &mut n.kind { Some(t) } else { None }) {
        Some(t) => t.cached_bounds.replace(Rect::new(0.0, 0.0, 1.0, 1.0)),
        None => panic!("type was copied"),
    };
    let bounds = copied(&mut s);
    s.clipboard.type_measured.set(u64::MAX);
    assert!(!s.poll_fonts(), "nothing waits");
    let widths = [bounds, copied(&mut s)].map(|b| b.expect("measured").width());
    assert!((widths[0] - widths[1]).abs() < 1e-6, "the copied type was measured: {widths:?}");
    assert_eq!(names(&s), held);
    s.execute("edit.pasteInPlace", &json!({})).unwrap();
    let repeats = |id: &NodeId| matches!(node(&s, *id).kind, NodeKind::Repeat(_));
    let pasted = s.doc().unwrap().selection.objects.iter().copied().find(repeats).unwrap();
    let (count, source) = copies_and_source(&s, pasted);
    assert_eq!((count, source.name), (copies, None));
}

/// Pasted after its symbol's objects moved, the source draws an ordinary symbol and takes the dynamic
/// symbol's name, which keeps its copies.
#[test]
fn a_template_source_pasted_without_its_link_is_named_after_its_symbol() {
    let mut s = session();
    let repeater = template_of_a_changed_instance(&mut s);
    let (copies, _) = copies_and_source(&s, repeater);
    s.execute("select.set", &json!({"ids": [repeater.0]})).unwrap();
    s.execute("edit.cut", &json!({})).unwrap();
    s.edit("Reorder", |d, _| {
        let sym = d.symbols.iter_mut().find(|y| y.name == "Card").ok_or(EngineError::Other("no symbol".into()))?;
        std::sync::Arc::make_mut(&mut sym.art).children_mut().unwrap().reverse();
        Ok(())
    })
    .unwrap();
    s.execute("edit.pasteInPlace", &json!({})).unwrap();
    let pasted = s.doc().unwrap().selection.objects[0];
    let (count, source) = copies_and_source(&s, pasted);
    assert_eq!((count, source.name.as_deref()), (copies, Some("Card")));
    assert!(s.doc().unwrap().doc.symbol_variants().is_empty());
}

/// Placed as editable art, a file's Template Repeater keeps the copies of an unnamed changed instance,
/// on the layer, in a symbol and in a pattern: the source takes the name of its dynamic symbol.
#[test]
fn a_placed_template_repeater_keeps_the_copies_of_a_changed_instance() {
    let mut s = session();
    let repeater = template_of_a_changed_instance(&mut s);
    let (copies, _) = copies_and_source(&s, repeater);
    assert_ne!(copies, 0);
    let mut d = (*s.doc().unwrap().doc).clone();
    let art = d.node(repeater).unwrap().clone();
    let held = std::sync::Arc::new(d.reid(&art));
    d.symbols.push(vectorcraft_doc::Symbol { name: "Holder".into(), art: held, dynamic: false });
    let tile = std::sync::Arc::new(d.reid(&art));
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tiles", vec![tile]));
    let fill = Paint::Pattern { pattern: "Tiles".into(), xf: Default::default() };
    let path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0));
    let filled = Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::basic(fill, Paint::None, 0.0));
    let holder = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Holder".into(), xf: Default::default() });
    let layer = d.layers[0].id;
    for n in [filled, holder] {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&d));
    let place = json!({"name": "changed.vectorcraft", "dataBase64": data, "at": [100, 50], "link": false});
    // Placed into the document the file was saved from, the art shares its symbols and pattern.
    s.edit("Hold", |doc, _| {
        *doc = d.clone();
        Ok(())
    })
    .unwrap();
    let held = |s: &Session| (symbols(s), s.doc().unwrap().doc.patterns.iter().map(|p| p.name.clone()).collect::<Vec<_>>());
    let own = held(&s);
    s.execute("file.place", &place).unwrap();
    assert_eq!(held(&s), own);
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("file.place", &place).unwrap();
    let d = &s.doc().unwrap().doc;
    let variants: Vec<(String, String)> = d.symbol_variants().into_iter().map(|(name, variant)| (name, variant.of)).collect();
    assert_eq!(variants, [("Card [0: Star]".to_string(), "Card".to_string())], "the placed instance keeps its link to the dynamic symbol");
    let mut counts = vec![];
    let mut count = |n: &Node| {
        if let NodeKind::Repeat(spec) = &n.kind {
            counts.push(spec.transforms(Some(d)).len());
        }
    };
    d.layers[0].walk(&mut count);
    d.symbols.iter().find(|y| y.name == "Holder").unwrap().art.walk(&mut count);
    d.pattern("Tiles").unwrap().art.iter().for_each(|n| n.walk(&mut count));
    assert_eq!(counts, [copies; 3]);
}

/// A graphic on a 3D object that draws a variant follows the variant's name when a symbol of it is
/// renamed.
#[test]
fn a_mapped_graphic_follows_a_renamed_variant() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    let solid = square(&mut s, 150.0);
    s.execute("select.set", &json!({"ids": [solid.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null})).unwrap();
    s.execute("threeD.mapGraphic", &json!({"symbol": "Card [0: Star]", "ids": [solid.0]})).unwrap();
    s.edit("Variant record", |d, _| {
        d.unknown.get_mut(SYMBOL_VARIANTS).unwrap()["Card [0: Star]"]["later"] = json!(true);
        Ok(())
    })
    .unwrap();
    s.execute("symbol.options", &json!({"name": "Star", "newName": "Sun"})).unwrap();
    assert_eq!(symbols(&s), ["Sun", "Dot", "Card", "Card [0: Sun]"]);
    assert_eq!(node(&s, solid).appearance.effects[0].params["graphics"][0]["symbol"], "Card [0: Sun]");
    assert_eq!(s.doc().unwrap().doc.unknown[SYMBOL_VARIANTS]["Card [0: Sun]"]["later"], json!(true));
}

/// The variant goes with its last instance, whichever command removes that, and Undo brings both back.
#[test]
fn a_variant_nothing_draws_is_deleted() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    let layer = id(&s.execute("layer.new", &json!({})).unwrap());
    let own = id(&s.execute("symbol.place", &json!({"name": "Card", "x": 145, "y": 30})).unwrap());
    for (instance, command, target) in [(inst, "object.expand", inst), (own, "layer.delete", layer)] {
        s.execute("symbol.replace", &json!({"name": "Star", "ids": [instance.0], "path": [0]})).unwrap();
        assert_eq!(symbols(&s), ["Star", "Dot", "Card", "Card [0: Star]"], "{command}");
        // Expand takes the selection.
        s.execute("select.set", &json!({"ids": [instance.0]})).unwrap();
        s.execute(command, &json!({"ids": [target.0]})).unwrap();
        assert_eq!(symbols(&s), ["Star", "Dot", "Card"], "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(symbols(&s).len(), 4, "{command}: undone");
        s.execute("edit.redo", &json!({})).unwrap();
    }
}

/// The image linked in a dynamic symbol's art is one row of the Links panel, the symbol's, when an
/// instance has a replaced nested symbol: Relink, Preflight and Embed act on that image, and the
/// instance draws it as they leave it.
#[test]
fn a_linked_image_in_a_changed_instances_symbol_is_one_link() {
    use crate::tests_links::{Folder, png, write};
    use vectorcraft_doc::StoredRoot;

    let dir = Folder::new("symbol-variant");
    let (photo, other) = (dir.file("photo.png"), dir.file("other.png"));
    write(&photo, &png(40, 40, [230, 20, 20]));
    write(&other, &png(40, 40, [20, 230, 20]));
    let mut s = session();
    let star = square(&mut s, 10.0);
    s.execute("symbol.new", &json!({"name": "Star", "ids": [star.0]})).unwrap();
    let dot = square(&mut s, 60.0);
    let dot = id(&s.execute("symbol.new", &json!({"name": "Dot", "ids": [dot.0]})).unwrap());
    let image = s.execute("file.place", &json!({"path": photo, "at": [130, 30]})).unwrap()["ids"][0].clone();
    let inst = id(&s.execute("symbol.new", &json!({"name": "Card", "ids": [dot.0, image], "type": "dynamic"})).unwrap());
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    // The images the document stores: where, and the file each links to.
    let images = |s: &Session| {
        let mut found = vec![];
        s.doc().unwrap().doc.visit_stored(|n, place| {
            if let NodeKind::Image(im) = &n.kind {
                found.push((place.root, im.link.as_ref().map(|l| l.path.clone())));
            }
        });
        found
    };
    let both = |link: Option<&str>| [2, 3].map(|i| (StoredRoot::Symbol(i), link.map(String::from)));
    assert_eq!(images(&s), both(Some(&photo)), "the symbol's image and the variant's");

    let list = s.execute("links.list", &json!({})).unwrap();
    assert_eq!(list["links"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["links"][0]["owner"], json!({"kind": "symbol", "name": "Card"}));
    let row = list["links"][0]["id"].clone();
    let check = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(check["links"][0]["ids"], json!([row]), "{check}");

    let r = s.execute("links.relink", &json!({"ids": [row], "path": other, "scope": "all"})).unwrap();
    assert_eq!(r["relinked"], json!([row]), "{r}");
    assert_eq!(images(&s), both(Some(&other)));

    std::fs::remove_file(&other).unwrap();
    let report = s.execute("document.preflight", &json!({})).unwrap();
    let found: Vec<&Value> = report["findings"].as_array().unwrap().iter().filter(|f| f["kind"] == "links").collect();
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!((&found[0]["code"], &found[0]["ids"], &found[0]["sourceId"]), (&json!("missingLink"), &json!([inst.0]), &row));

    let r = s.execute("links.embed", &json!({"ids": [row]})).unwrap();
    assert_eq!(r["embedded"], json!([row]), "{r}");
    assert_eq!(images(&s), both(None));
    let list = s.execute("links.list", &json!({"show": "embedded"})).unwrap();
    assert_eq!(list["links"].as_array().unwrap().len(), 1, "{list}");
}

/// Redefining the replaced nested symbol at another size leaves the replacement as it is, and so does
/// replacing with the same symbol again. Redefining the replacement gives it the size of its new art.
#[test]
fn a_replacement_has_the_size_of_its_own_symbol_when_either_symbol_is_redefined() {
    let gap = |a: [f64; 6], b: [f64; 6]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
    let mut s = session();
    let (inst, other) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    let variant = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let NodeKind::SymbolInstance { symbol, .. } = &d.node(inst).unwrap().kind else { panic!("an instance") };
        let art = &d.symbols.iter().find(|y| y.name == *symbol).unwrap().art;
        let NodeKind::SymbolInstance { symbol: nested, xf } = &art.children().unwrap()[0].kind else { panic!("a nested instance") };
        (symbol.clone(), nested.clone(), xf.as_coeffs())
    };
    let was = variant(&s);
    assert_eq!(was.1, "Star");
    let big = id(&s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 90, "height": 60})).unwrap());
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    let now = variant(&s);
    assert_eq!((&now.0, &now.1), (&was.0, &was.1));
    assert!(gap(now.2, was.2) < 1e-9, "{now:?} for {was:?}");
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    let again = variant(&s);
    assert_eq!((&again.0, &again.1), (&was.0, &was.1));
    assert!(gap(again.2, was.2) < 1e-9, "{again:?} for {was:?}");
    // Redefined again, at a size whose ratios are rounded: the same replacement on the other instance finds
    // the variant there is.
    let small = id(&s.execute("shape.rectangle", &json!({"x": 200, "y": 300, "width": 34, "height": 34})).unwrap());
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [small.0], "keepArt": true})).unwrap();
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [other.0], "path": [0]})).unwrap();
    assert!(matches!(node(&s, other).kind, NodeKind::SymbolInstance { symbol, .. } if symbol == was.0));
    // Star was 20 × 20, and its new art is 90 × 60.
    s.execute("symbol.update", &json!({"name": "Star", "ids": [big.0]})).unwrap();
    let [a, b, c, d, e, f] = was.2;
    let larger = variant(&s);
    assert!(gap(larger.2, [a * 4.5, b * 4.5, c * 3.0, d * 3.0, e, f]) < 1e-9, "{larger:?} for {was:?}");
}

/// Redefining a dynamic symbol keeps the changes of an instance in another symbol's art to the objects
/// that the new art still has, and drops the others.
#[test]
fn redefining_the_symbol_fits_the_changes_of_an_instance_in_another_symbols_art() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
    s.execute("symbol.new", &json!({"name": "Badge", "ids": [inst.0]})).unwrap();
    let nested = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        d.symbols.iter().find(|y| y.name == "Badge").unwrap().art.extras().symbol_overrides.len()
    };
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 120.0));
    s.execute("symbol.update", &json!({"name": "Pair", "ids": [a.0, b.0]})).unwrap();
    assert_eq!(nested(&s), 1);
    // Art of one object has nothing at path [1].
    let c = square(&mut s, 10.0);
    s.execute("symbol.update", &json!({"name": "Pair", "ids": [c.0]})).unwrap();
    assert_eq!(nested(&s), 0);
}

/// Making a dynamic symbol static drops the changes of its instances in the art of another symbol and in
/// an opacity mask, as it does on the layers. Undo brings them back.
#[test]
fn a_static_symbol_drops_the_changes_of_its_instances_in_stored_art() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
    let masked = square(&mut s, 10.0);
    s.edit("Mask", |d, _| {
        let mut art = d.node(inst).unwrap().clone();
        art.id = d.alloc_id();
        d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        Ok(())
    })
    .unwrap();
    s.execute("symbol.new", &json!({"name": "Badge", "ids": [inst.0], "keepArt": true})).unwrap();
    // How many changes the instance on the layer, the one in the mask and the one in Badge have.
    let changes = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mask = &d.node(masked).unwrap().extras().mask.as_ref().unwrap().art;
        let badge = &d.symbols.iter().find(|y| y.name == "Badge").unwrap().art;
        [d.node(inst).unwrap(), &**mask, &**badge].map(|n| n.extras().symbol_overrides.len())
    };
    assert_eq!(changes(&s), [1, 1, 1]);
    s.execute("symbol.options", &json!({"name": "Pair", "type": "static"})).unwrap();
    assert_eq!(changes(&s), [0, 0, 0]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(changes(&s), [1, 1, 1]);
}

/// A connector to an instance with a replaced nested symbol follows it in the same edit of its
/// symbol's art in symbol editing mode.
#[test]
fn a_connector_follows_an_instance_with_a_replaced_nested_symbol_while_its_symbol_is_edited() {
    use vectorcraft_doc::connector::{Binding, Port};
    let mut s = session();
    let (inst, other) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    let binding = Binding { object: inst, port: Port::Right };
    let line = s.execute("connector.create", &json!({"start": [180, 30], "end": binding})).unwrap()["id"].clone();
    let end = |s: &mut Session| s.execute("connector.get", &json!({"id": line})).unwrap()["points"][1].clone();
    let before = end(&mut s);
    s.execute("symbol.edit", &json!({"id": other.0})).unwrap();
    let d = &s.doc().unwrap().doc;
    let square = d.node(d.symbol_edit.as_ref().unwrap().layer).unwrap().children().unwrap()[1].id;
    s.execute("object.scale", &json!({"ids": [square.0], "sx": 200, "sy": 100})).unwrap();
    let d = &s.doc().unwrap().doc;
    let (port, _) = binding.resolve(d, &d.symbol_boxes()).unwrap();
    let port = json!([port.x, port.y]);
    assert_ne!(port, before, "the wider art moves the port");
    assert_eq!(end(&mut s), port);
}

/// A connector in a dynamic symbol goes to the port of the nested symbol that replaces its own in one instance,
/// and follows when that symbol is redefined. The connector in the symbol itself stays.
#[test]
fn a_connector_in_a_dynamic_symbol_goes_to_the_port_of_a_replacement() {
    use vectorcraft_doc::connector::{Binding, Port};
    let mut s = session();
    let star = square(&mut s, 150.0);
    s.execute("object.scale", &json!({"ids": [star.0], "sx": 50, "sy": 50})).unwrap();
    let star = id(&s.execute("symbol.new", &json!({"name": "Star", "ids": [star.0]})).unwrap());
    s.execute("edit.clear", &json!({"ids": [star.0]})).unwrap();
    let dot = square(&mut s, 10.0);
    let dot = id(&s.execute("symbol.new", &json!({"name": "Dot", "ids": [dot.0]})).unwrap());
    let start = Binding { object: dot, port: Port::Right };
    let wire = id(&s.execute("connector.create", &json!({"start": start, "end": [140, 30], "route": "straight"})).unwrap());
    let inst = id(&s.execute("symbol.new", &json!({"name": "Wired", "ids": [dot.0, wire.0], "type": "dynamic"})).unwrap());
    // Where the connector in the art of symbol `name` starts, and where the port is that it is attached to.
    let start_and_port = |s: &Session, name: &str| {
        let d = &s.doc().unwrap().doc;
        let art = d.symbols.iter().find(|symbol| symbol.name == name).unwrap().art.clone();
        let [nested, wire] = art.children().unwrap().as_slice() else { panic!("{name} has two objects") };
        let bound = wire.extras().connector.unwrap().start.unwrap();
        assert_eq!(bound.object, nested.id, "{name}");
        (wire.path_data().unwrap().subpaths[0].anchors[0].p, bound.resolve_on(nested, &d.symbol_boxes()).unwrap().0)
    };
    let assert_attached = |s: &Session, name: &str| {
        let (start, port) = start_and_port(s, name);
        assert!(start.distance(port) < 1e-6, "{name}: {start:?} is off the port at {port:?}");
        start
    };
    let own = assert_attached(&s, "Wired");

    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    let NodeKind::SymbolInstance { symbol: variant, .. } = node(&s, inst).kind else { panic!("an instance") };
    assert_ne!(variant, "Wired");
    let small = assert_attached(&s, &variant);
    assert!(small.x < own.x - 1.0, "the smaller replacement has its port further left: {small:?}, {own:?}");
    assert_eq!(assert_attached(&s, "Wired"), own);

    let large = square(&mut s, 150.0);
    s.execute("symbol.update", &json!({"name": "Star", "ids": [large.0]})).unwrap();
    let grown = assert_attached(&s, &variant);
    assert!(grown.x > small.x + 1.0, "the port moves with the larger art: {grown:?}, {small:?}");
    assert_eq!(assert_attached(&s, "Wired"), own);

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(assert_attached(&s, &variant), small);

    // Wider art in symbol editing mode moves the port too.
    s.execute("symbol.edit", &json!({"name": "Star"})).unwrap();
    let d = &s.doc().unwrap().doc;
    let art = d.node(d.symbol_edit.as_ref().unwrap().layer).unwrap().children().unwrap()[0].id;
    s.execute("object.scale", &json!({"ids": [art.0], "sx": 200, "sy": 100})).unwrap();
    let edited = assert_attached(&s, &variant);
    assert!(edited.x > small.x + 1.0, "the port moves with the wider art: {edited:?}, {small:?}");
    assert_eq!(assert_attached(&s, "Wired"), own);
}

/// An instance in another symbol's art keeps its replacement there, and shows its symbol's own
/// nested symbol when the replacement's symbol is deleted.
#[test]
fn a_replacement_in_another_symbols_art_ends_with_its_symbol() {
    let mut s = session();
    let (inst, other) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Badge", "ids": [inst.0]})).unwrap();
    s.execute("symbol.instance.reset", &json!({"ids": [other.0]})).unwrap();
    assert_eq!(pixel(&s, 30, 30), RED, "Badge draws the replacement");
    s.execute("symbol.delete", &json!({"name": "Star"})).unwrap();
    assert_eq!(pixel(&s, 30, 30), BLUE);
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.symbols.iter().map(|y| y.name.as_str()).collect::<Vec<_>>(), ["Dot", "Card", "Badge"]);
    let mut nested = vec![];
    d.symbols[2].art.walk(&mut |n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            nested.push(symbol.clone());
        }
    });
    assert_eq!(nested, ["Card"]);
}

/// The symbols that the art of symbol `base` and of its variants shows, with the number of objects in that art.
fn shown_in_family(s: &Session, base: &str) -> Vec<(Vec<String>, usize)> {
    let d = &s.doc().unwrap().doc;
    let family = d.symbol_family(base);
    let art = d.symbols.iter().filter(|sym| family.contains(&sym.name)).map(|sym| &sym.art);
    art.map(|art| {
        let mut shown = vec![];
        art.walk(&mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                shown.push(symbol.clone());
            }
        });
        (shown, art.children().unwrap().len())
    })
    .collect()
}

/// A symbol that only an instance of Card shows, in place of Card's nested symbol, is in use, also while Card
/// is edited. Deleting it then leaves the instance with Card's own nested symbol.
#[test]
fn a_symbol_shown_only_as_a_replacement_is_in_use_while_the_symbol_is_edited() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    let used = |s: &Session| ["Star", "Dot"].map(|name| crate::cmd::symbol_in_use(&s.doc().unwrap().doc, name));
    assert_eq!(used(&s), [Some(false), Some(true)]);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    assert_eq!(used(&s), [Some(true), Some(true)]);
    s.execute("symbol.edit", &json!({"name": "Card"})).unwrap();
    assert_eq!(used(&s), [Some(true), Some(true)]);
    s.execute("symbol.delete", &json!({"name": "Star"})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "Card is still edited");
    assert_eq!(used(&s), [None, Some(true)]);
    assert_eq!(shown_in_family(&s, "Card"), [(vec!["Dot".to_string()], 2)]);
}

/// Delete Symbol of a symbol nested in the one being edited takes it out of that symbol and of its variants,
/// and the variants keep their replacements.
#[test]
fn deleting_a_nested_symbol_while_its_symbol_is_edited_keeps_the_replacements() {
    for (expand, objects) in [(true, 2), (false, 1)] {
        let mut s = session();
        card(&mut s);
        let dot = id(&s.execute("symbol.place", &json!({"name": "Dot", "x": 30, "y": 30})).unwrap());
        let ring = square(&mut s, 60.0);
        let ring = id(&s.execute("symbol.new", &json!({"name": "Ring", "ids": [ring.0]})).unwrap());
        let board = id(&s.execute("symbol.new", &json!({"name": "Board", "ids": [dot.0, ring.0], "type": "dynamic"})).unwrap());
        s.execute("symbol.replace", &json!({"name": "Star", "ids": [board.0], "path": [0]})).unwrap();
        let shown = |names: [&str; 2]| names.map(String::from).to_vec();
        assert_eq!(shown_in_family(&s, "Board"), [(shown(["Dot", "Ring"]), 2), (shown(["Star", "Ring"]), 2)]);
        s.execute("symbol.edit", &json!({"name": "Board"})).unwrap();
        s.execute("symbol.delete", &json!({"name": "Ring", "expandInstances": expand})).unwrap();
        assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "Board is still edited");
        let left = |name: &str| (vec![name.to_string()], objects);
        assert_eq!(shown_in_family(&s, "Board"), [left("Dot"), left("Star")], "expand {expand}");
    }
}

/// Break Link leaves the replacement in the plain art, and the page draws as before.
#[test]
fn break_link_keeps_a_replaced_nested_symbol() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    let before = page(&s);
    s.execute("symbol.breakLink", &json!({"ids": [inst.0]})).unwrap();
    assert!(s.doc().unwrap().doc.node(inst).is_none_or(|n| !matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!(pixel(&s, 30, 30), RED);
    assert_eq!(page(&s), before);
}

/// Delete Symbol of the symbol nested in a dynamic symbol's art keeps each instance's appearance
/// change on the object it was made to when the nested instance goes or expands: on the layers and
/// in the art of another symbol.
#[test]
fn deleting_a_nested_symbol_keeps_appearance_changes_on_their_objects() {
    for expand in [false, true] {
        let mut s = session();
        let (inst, other) = card(&mut s);
        for id in [inst, other] {
            s.execute("symbol.instance.setAppearance", &json!({"id": id.0, "path": [1], "fill": "#ff0000"})).unwrap();
        }
        let art = |s: &Session, name: &str| s.doc().unwrap().doc.symbol(name).unwrap().art.clone();
        let square = vectorcraft_doc::symbol_overrides::part(&art(&s, "Card"), &[1]).unwrap().id;
        s.execute("symbol.new", &json!({"name": "Big", "ids": [other.0]})).unwrap();
        s.execute("symbol.delete", &json!({"name": "Dot", "expandInstances": expand})).unwrap();
        assert_eq!(pixel(&s, 80, 30), RED, "the changed square keeps its fill (expand {expand})");
        assert_ne!(pixel(&s, 30, 30), RED, "no other object takes the change (expand {expand})");
        let mut paths: Vec<Vec<u32>> = node(&s, inst).extras().symbol_overrides.iter().map(|o| o.path.clone()).collect();
        art(&s, "Big").walk(&mut |m| {
            if matches!(&m.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Card") {
                paths.extend(m.extras().symbol_overrides.iter().map(|o| o.path.clone()));
            }
        });
        assert_eq!(paths.len(), 2, "both changes stay (expand {expand})");
        let card = art(&s, "Card");
        for path in paths {
            let named = vectorcraft_doc::symbol_overrides::part(&card, &path).map(|n| n.id);
            assert_eq!(named, Some(square), "a change at {path:?} names the changed square (expand {expand})");
        }
    }
}

/// Delete Symbol of the symbol nested in a dynamic symbol's art leaves an instance that shows
/// another symbol in its place showing that symbol, whether the nested instances expand or go.
#[test]
fn deleting_a_nested_symbol_keeps_a_replacement_of_it() {
    for expand in [false, true] {
        let mut s = session();
        let (inst, _) = card(&mut s);
        s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
        s.execute("symbol.delete", &json!({"name": "Dot", "expandInstances": expand})).unwrap();
        assert_eq!(pixel(&s, 30, 30), RED, "Star stays in Dot's place (expand {expand})");
        assert_eq!(pixel(&s, 30, 80) == BLUE, expand, "the other instance shows Dot's art only when it expands");
    }
}

/// An instance that changes the nested symbol itself draws the same once Delete Symbol expands that
/// symbol: the change goes to the expanded art, on top of the opacity that art has of its own.
#[test]
fn deleting_a_nested_symbol_keeps_the_changes_made_to_its_instance() {
    for own in [100, 40] {
        let mut s = session();
        let (inst, _) = card(&mut s);
        let art = s.doc().unwrap().doc.symbol("Dot").unwrap().art.id;
        s.edit("Opacity", |d, _| {
            if let Some(sym) = d.symbols.iter_mut().find(|sym| sym.name == "Dot") {
                assert_eq!(sym.art.id, art);
                std::sync::Arc::make_mut(&mut sym.art).opacity = own as f32 / 100.0;
            }
            Ok(())
        })
        .unwrap();
        s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0], "opacity": 50})).unwrap();
        let before = page(&s);
        s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap();
        assert_eq!(overrides(&s, inst), 1, "the change stays (own opacity {own}%)");
        assert_eq!(page(&s), before, "the page looks the same (own opacity {own}%)");
    }
}

/// The same when the nested instance is the whole art of the symbol that holds it.
#[test]
fn deleting_a_nested_symbol_keeps_the_changes_to_an_instance_that_is_the_whole_art() {
    for own in [100, 40] {
        let mut s = session();
        let a = square(&mut s, 10.0);
        let dot = id(&s.execute("symbol.new", &json!({"name": "Dot", "ids": [a.0]})).unwrap());
        let inst = id(&s.execute("symbol.new", &json!({"name": "Outer", "ids": [dot.0], "type": "dynamic"})).unwrap());
        assert!(matches!(s.doc().unwrap().doc.symbol("Outer").unwrap().art.kind, NodeKind::SymbolInstance { .. }));
        s.edit("Opacity", |d, _| {
            if let Some(sym) = d.symbols.iter_mut().find(|sym| sym.name == "Dot") {
                std::sync::Arc::make_mut(&mut sym.art).opacity = own as f32 / 100.0;
            }
            Ok(())
        })
        .unwrap();
        s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [], "opacity": 50})).unwrap();
        let before = page(&s);
        s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap();
        assert_eq!(overrides(&s, inst), 1, "the change stays (own opacity {own}%)");
        assert_eq!(page(&s), before, "the page looks the same (own opacity {own}%)");
    }
}

/// Delete Symbol of a nested symbol while the symbol that holds it is edited keeps an instance's
/// appearance change on its object.
#[test]
fn deleting_a_nested_symbol_while_its_holder_is_edited_keeps_appearance_changes() {
    for expand in [false, true] {
        let mut s = session();
        let (inst, _) = card(&mut s);
        s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [1], "fill": "#ff0000"})).unwrap();
        s.execute("symbol.edit", &json!({"name": "Card"})).unwrap();
        s.execute("symbol.delete", &json!({"name": "Dot", "expandInstances": expand})).unwrap();
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        assert_eq!(overrides(&s, inst), 1, "the change stays (expand {expand})");
        assert_eq!(pixel(&s, 80, 30), RED, "the changed square keeps its fill (expand {expand})");
        assert_ne!(pixel(&s, 30, 30), RED, "no other object takes the change (expand {expand})");
    }
}

/// Give square `id` an 8 pt green stroke.
fn green_stroke(s: &mut Session, id: NodeId) {
    s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#00ff00"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [id.0], "weight": 8})).unwrap();
}

/// Dynamic symbol "Card" in place: a group, at path `[0]`, that holds an instance of "Dot" at `[0, 0]`,
/// and a square. Dot's art is a stroked square and an instance of "Core", a stroked square too. The
/// instance of Card tints the nested Dot red.
fn tinted_two_levels_deep(s: &mut Session) -> NodeId {
    let core = square(s, 20.0);
    green_stroke(s, core);
    let core = id(&s.execute("symbol.new", &json!({"name": "Core", "ids": [core.0]})).unwrap());
    let beside = square(s, 80.0);
    green_stroke(s, beside);
    let dot = id(&s.execute("symbol.new", &json!({"name": "Dot", "ids": [core.0, beside.0]})).unwrap());
    let (b, c) = (square(s, 120.0), square(s, 155.0));
    let group = id(&s.execute("object.group", &json!({"ids": [dot.0, b.0]})).unwrap());
    let card = id(&s.execute("symbol.new", &json!({"name": "Card", "ids": [group.0, c.0], "type": "dynamic"})).unwrap());
    s.execute("symbol.instance.setAppearance", &json!({"id": card.0, "path": [0, 0], "fill": "#ff0000"})).unwrap();
    card
}

/// A fill that an instance gives a nested symbol instance tints every solid fill and stroke of its art.
/// Delete Symbol expands the nested instance with the tint on all of them, in one undo step.
#[test]
fn deleting_a_nested_symbol_keeps_its_tint_on_strokes_and_lower_fills() {
    let mut s = session();
    let (inst, _) = card(&mut s);
    s.edit("Paints", |d, _| {
        let dot = d.symbols.iter_mut().find(|sym| sym.name == "Dot").expect("Dot");
        let mut ap = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::solid(Color::rgb(0.0, 1.0, 0.0)), 8.0);
        let mut top = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 1.0, 0.0)));
        top.opacity = 0.5;
        ap.items.insert(1, vectorcraft_doc::AppearanceItem::Fill(top));
        std::sync::Arc::make_mut(&mut dot.art).appearance = ap.into();
        Ok(())
    })
    .unwrap();
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0], "fill": "#ff0000"})).unwrap();
    let (before, undo) = (page(&s), undo_steps(&s));
    assert_eq!((pixel(&s, 10, 30), pixel(&s, 30, 30)), (RED, RED), "the nested instance is tinted");
    s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap();
    assert_eq!(pixel(&s, 10, 30), RED, "the stroke keeps the tint");
    assert_eq!(pixel(&s, 30, 30), RED, "the fill under the translucent one keeps the tint");
    assert!(page(&s) == before, "the page looks the same");
    assert_eq!(undo_steps(&s), undo + 1);
    // A fill of its own goes over the tint, which null takes back with it.
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0], "fill": "#0000ff"})).unwrap();
    assert_eq!(pixel(&s, 10, 30), RED, "the stroke keeps the tint under a new fill");
    assert_ne!(pixel(&s, 30, 30), RED);
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0], "fill": null})).unwrap();
    assert_eq!((overrides(&s, inst), pixel(&s, 10, 30)), (0, [0, 255, 0, 255]));
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert!(page(&s) == before, "Undo brings the symbol back");
}

/// The same for an instance in a group of the art, whose own art holds an instance. The tint does not
/// reach the art of that inner instance, and still does not when that symbol goes too, at once or later.
#[test]
fn deleting_a_symbol_nested_two_levels_deep_keeps_its_tint() {
    for deletes in [vec![json!(["Dot"]), json!(["Core"])], vec![json!(["Dot", "Core"])], vec![json!(["Core"]), json!(["Dot"])]] {
        let mut s = session();
        tinted_two_levels_deep(&mut s);
        let before = page(&s);
        assert_eq!(pixel(&s, 80, 30), RED, "the nested instance is tinted");
        for names in &deletes {
            s.execute("symbol.delete", &json!({"names": names})).unwrap();
            if deletes[0] != json!(["Core"]) {
                assert_eq!(pixel(&s, 80, 30), RED, "the stroke keeps the tint ({names} of {deletes:?})");
                assert!(page(&s) == before, "the page looks the same ({names} of {deletes:?})");
            }
        }
        assert_eq!(pixel(&s, 80, 30), RED, "the stroke keeps the tint ({deletes:?})");
    }
}

/// Dynamic symbol "Card" in place: an instance of "Dot", at path `[0]`, and a square. Dot's art is only an
/// instance of "Core", a square with a green stroke, which has a yellow fill of its own when `stained` is
/// true. The instance of Card tints the nested Dot red, which reaches the art of a stained Core alone.
fn tinted_holder_of_an_instance(s: &mut Session, stained: bool) -> NodeId {
    let core = square(s, 10.0);
    green_stroke(s, core);
    let core = id(&s.execute("symbol.new", &json!({"name": "Core", "ids": [core.0]})).unwrap());
    if stained {
        s.execute("paint.setFill", &json!({"ids": [core.0], "color": "#ffff00"})).unwrap();
    }
    let dot = id(&s.execute("symbol.new", &json!({"name": "Dot", "ids": [core.0]})).unwrap());
    let b = square(s, 60.0);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Card", "ids": [dot.0, b.0], "type": "dynamic"})).unwrap());
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0], "fill": "#ff0000"})).unwrap();
    inst
}

/// A null fill for an object inside a tinted one takes back only what the object got itself: art the
/// outer tint did not reach stays out of it, whether or not the object had a fill of its own when it was
/// expanded, and art it reached shows it again.
#[test]
fn clearing_an_inner_fill_keeps_the_outer_tint_off_art_it_did_not_reach() {
    for stained in [false, true] {
        for own in [None, Some(json!("#0000ff")), Some(json!({"none": true}))] {
            let mut s = session();
            let inst = tinted_holder_of_an_instance(&mut s, stained);
            let before = page(&s);
            s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap();
            if let Some(fill) = &own {
                s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0, 0], "fill": fill})).unwrap();
            }
            s.execute("symbol.delete", &json!({"name": "Core"})).unwrap();
            let undo = undo_steps(&s);
            s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0, 0], "fill": null})).unwrap();
            let stroke = if stained { RED } else { [0, 255, 0, 255] };
            assert_eq!(pixel(&s, 10, 30), stroke, "stained {stained}, own fill {own:?}");
            assert!(page(&s) == before, "the page looks as it did without the inner fill (stained {stained}, own fill {own:?})");
            let changes = stained || own == Some(json!("#0000ff"));
            assert_eq!(undo_steps(&s), undo + usize::from(changes), "stained {stained}, own fill {own:?}");
        }
    }
}

/// Ungrouping the tinted group while its symbol is edited takes the tint off the instances, and with it
/// what kept the object inside out of it.
#[test]
fn ungrouping_a_tinted_group_leaves_no_change_on_the_object_it_did_not_reach() {
    let mut s = session();
    let inst = tinted_holder_of_an_instance(&mut s, false);
    let before = page(&s);
    s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap();
    s.execute("symbol.delete", &json!({"name": "Core"})).unwrap();
    assert_eq!(overrides(&s, inst), 2, "the group's tint, and what keeps the square out of it");
    s.execute("symbol.edit", &json!({"name": "Card"})).unwrap();
    let mut tinted = None;
    s.doc().unwrap().doc.walk(|n| {
        if matches!(&n.kind, NodeKind::Group { children, .. } if children.len() == 1) {
            tinted = Some(n.id.0);
        }
    });
    let tinted = tinted.expect("the group on the editing layer");
    s.execute("select.set", &json!({"ids": [tinted]})).unwrap();
    s.execute("object.ungroup", &json!({})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert_eq!(overrides(&s, inst), 0);
    assert!(page(&s) == before, "the page looks the same");
}

/// A nested instance whose symbol's art is only an instance of another symbol: the tint did not reach
/// that symbol's art, and does not once the outer of the two is expanded. One further in that has a
/// fill of its own took the tint, keeps it when it is expanded too, and a null fill takes both back.
#[test]
fn deleting_a_symbol_that_only_holds_an_instance_keeps_the_tint_off_its_art() {
    for stained in [false, true] {
        let mut s = session();
        let inst = tinted_holder_of_an_instance(&mut s, stained);
        let before = page(&s);
        assert_eq!(pixel(&s, 10, 30) == RED, stained, "stained {stained}");
        for name in ["Dot", "Core"] {
            s.execute("symbol.delete", &json!({"name": name})).unwrap();
            assert!(page(&s) == before, "the page looks the same without {name} (stained {stained})");
        }
        let set = json!({"id": inst.0, "path": [0], "opacity": 100});
        let count = s.execute("symbol.instance.setAppearance", &set).unwrap()["overrides"].clone();
        assert_eq!(count, 2, "the group and the object in it, each counted once (stained {stained})");
        s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0], "fill": null, "opacity": null})).unwrap();
        assert_ne!(pixel(&s, 10, 30), RED, "null takes the tint back (stained {stained})");
        assert_eq!(overrides(&s, inst), 0, "nothing is left that kept the object out of the tint (stained {stained})");
    }
}

/// A nested instance with a fill of its own keeps it as its tint when the tint around it, of the same
/// color, is taken back.
#[test]
fn taking_a_tint_back_keeps_an_inner_tint_of_the_same_color() {
    let mut s = session();
    let inst = tinted_two_levels_deep(&mut s);
    s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap();
    assert_ne!(pixel(&s, 20, 30), RED, "the tint does not reach the art of Core");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0, 0, 0], "fill": "#ff0000"})).unwrap();
    s.execute("symbol.delete", &json!({"name": "Core"})).unwrap();
    assert_eq!((pixel(&s, 20, 30), pixel(&s, 80, 30)), (RED, RED), "both strokes are tinted");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0, 0], "fill": null})).unwrap();
    assert_ne!(pixel(&s, 80, 30), RED, "null takes the outer tint back");
    assert_eq!(pixel(&s, 20, 30), RED, "the inner object keeps its own tint");
}

/// A nested instance that subtracts from a compound shape still does when its symbol, whose art is only
/// an instance, is deleted.
#[test]
fn deleting_a_nested_symbol_keeps_its_mode_in_a_compound_shape() {
    let mut s = session();
    let (back, front) = (square(&mut s, 10.0), square(&mut s, 30.0));
    let core = id(&s.execute("symbol.new", &json!({"name": "Core", "ids": [front.0]})).unwrap());
    let dot = id(&s.execute("symbol.new", &json!({"name": "Dot", "ids": [core.0]})).unwrap());
    let shape = id(&s.execute("object.group", &json!({"ids": [back.0, dot.0]})).unwrap());
    s.edit("Compound", |d, _| {
        d.node_mut(dot).ok_or(EngineError::NoNode(dot))?.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
        let n = d.node_mut(shape).ok_or(EngineError::NoNode(shape))?;
        n.extras_mut().compound_shape = true;
        n.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        Ok(())
    })
    .unwrap();
    s.execute("symbol.new", &json!({"name": "Card", "ids": [shape.0], "type": "dynamic"})).unwrap();
    let before = page(&s);
    assert_eq!(pixel(&s, 20, 30), RED, "the back square");
    assert_ne!(pixel(&s, 40, 30), RED, "the front square is cut out");
    s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap();
    assert_ne!(pixel(&s, 40, 30), RED, "the front square is still cut out");
    assert!(page(&s) == before, "the page looks the same");
}

/// A tint leaves gradients and patterns alone, and so does the expanded art. A fill of none or a
/// gradient on a nested instance draws nothing, and takes nothing off the expanded art.
#[test]
fn deleting_a_nested_symbol_keeps_the_gradients_and_patterns_a_tint_leaves_alone() {
    let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 1, "color": "#0000ff"}]});
    let ramp = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    for fill in [Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, ramp] {
        let mut s = session();
        let tile = square(&mut s, 150.0);
        s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Dots", "edit": false})).unwrap();
        s.execute("edit.clear", &json!({"ids": [tile.0]})).unwrap();
        let (a, b) = (square(&mut s, 10.0), square(&mut s, 60.0));
        s.execute("paint.setFill", &json!({"ids": [a.0], "gradient": gradient})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [b.0], "swatch": "Dots"})).unwrap();
        green_stroke(&mut s, a);
        green_stroke(&mut s, b);
        let dot = id(&s.execute("symbol.new", &json!({"name": "Dot", "ids": [a.0, b.0]})).unwrap());
        let c = square(&mut s, 110.0);
        let inst = id(&s.execute("symbol.new", &json!({"name": "Card", "ids": [dot.0, c.0], "type": "dynamic"})).unwrap());
        s.edit("Fill", |d, _| {
            let change = vectorcraft_doc::symbol_overrides::SymbolOverride { path: vec![0], fill: Some(fill.clone()), ..Default::default() };
            d.node_mut(inst).ok_or(EngineError::NoNode(inst))?.extras_mut().symbol_overrides.push(change);
            Ok(())
        })
        .unwrap();
        let before = page(&s);
        let tinted = matches!(fill, Paint::Solid { .. });
        assert_eq!(pixel(&s, 10, 30) == RED, tinted, "{fill:?}");
        s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap();
        assert_eq!(pixel(&s, 10, 30) == RED, tinted, "the stroke looks the same ({fill:?})");
        assert!(page(&s) == before, "the page looks the same ({fill:?})");
        assert_eq!(overrides(&s, inst), usize::from(tinted), "{fill:?}");
    }
}

/// Expanding the nested instance while the symbol that holds it is edited keeps the tint of the
/// other symbol's instances: with Delete Symbol, Break Link to Symbol and Expand.
#[test]
fn expanding_a_nested_symbol_while_its_holder_is_edited_keeps_its_tint() {
    for command in ["symbol.delete", "symbol.breakLink", "object.expand"] {
        let mut s = session();
        let (inst, _) = card(&mut s);
        s.edit("Stroke", |d, _| {
            let dot = d.symbols.iter_mut().find(|sym| sym.name == "Dot").expect("Dot");
            let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
            std::sync::Arc::make_mut(&mut dot.art)
                .appearance
                .items
                .push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(green, 8.0)));
            Ok(())
        })
        .unwrap();
        s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [0], "fill": "#ff0000"})).unwrap();
        let before = page(&s);
        assert_eq!(pixel(&s, 10, 30), RED, "the nested instance is tinted");
        s.execute("symbol.edit", &json!({"name": "Card"})).unwrap();
        let mut nested = None;
        s.doc().unwrap().doc.walk(|n| {
            if matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Dot") {
                nested = Some(n.id.0);
            }
        });
        // Expand with its Stroke option would replace the object with outlines that no change names.
        let nested = nested.expect("Dot on the editing layer");
        let params = match command {
            "symbol.delete" => json!({"name": "Dot"}),
            "symbol.breakLink" => json!({"ids": [nested]}),
            _ => json!({"ids": [nested], "stroke": false}),
        };
        s.execute(command, &params).unwrap();
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        assert_eq!(pixel(&s, 10, 30), RED, "the stroke keeps the tint ({command})");
        assert!(page(&s) == before, "the page looks the same ({command})");
    }
}
