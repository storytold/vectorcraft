//! Flattener Preview (M3.94): `flattener.preview` reports what flattening the document would touch,
//! without changing it.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::cmd::flatten::Highlight;
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

/// An unstroked rectangle filled with `color`.
fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64, color: &str) -> u64 {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"color": color, "ids": [id]}));
    run(s, "paint.setStroke", json!({"none": true, "ids": [id]}));
    id
}

fn preview(s: &mut Session, p: Value) -> Value {
    run(s, "flattener.preview", p)
}

fn ids(v: &Value) -> Vec<u64> {
    v["regions"].as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect()
}

#[test]
fn type_under_a_transparent_rectangle_counts_as_affected() {
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 20, "y": 80, "text": "Under", "size": 48}))["id"].as_u64().unwrap();
    let top = rect(&mut s, 10.0, 30.0, 200.0, 80.0, "#3366cc");
    run(&mut s, "transparency.set", json!({"ids": [top], "opacity": 50}));
    // Apart from them: an opaque stroked square nothing overlaps.
    let alone = rect(&mut s, 220.0, 220.0, 40.0, 40.0, "#20a040");
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [alone]}));
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let v = preview(&mut s, json!({"highlight": "allAffected"}));
    assert_eq!(ids(&v), [text, top], "the type and the rectangle over it");
    assert_eq!(v["counts"]["transparentObjects"], 1);
    assert_eq!(ids(&preview(&mut s, json!({"highlight": "transparentObjects"}))), [top]);
    assert_eq!(ids(&preview(&mut s, json!({"highlight": "outlinedText"}))), [text]);
    assert!(v["counts"]["vectorRegions"].as_u64().unwrap() > 1);
    assert_eq!(v["counts"]["allRasterized"], 0, "flat colours only");
    // The options decide what else changes: outlining every stroke takes in the lone square.
    let v = preview(&mut s, json!({"highlight": "outlinedStrokes", "strokesToOutlines": true}));
    assert_eq!(ids(&v), [alone]);
    assert_eq!(v["counts"]["allAffected"], 3);
    assert_eq!(v["options"]["strokesToOutlines"], true);
    // Nothing changed.
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// A gradient in Overlay shows through black that overprints it, so an export draws them as an image, and
/// the report on the document counts that area. Flatten Transparency of the objects makes the black a
/// vector shape, and so does an export where the black knocks out.
#[test]
fn an_overprint_over_a_blended_gradient_counts_as_rasterized_in_a_document_report() {
    for overprint in [true, false] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 300, "height": 300, "colorMode": "cmyk"}));
        let below = rect(&mut s, 20.0, 20.0, 100.0, 100.0, "#ffffff");
        let stops = json!([{"offset": 0, "color": {"c": 100, "m": 0, "y": 0, "k": 0}}, {"offset": 1, "color": {"c": 0, "m": 0, "y": 100, "k": 0}}]);
        run(&mut s, "paint.setFill", json!({"ids": [below], "gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "transparency.set", json!({"ids": [below], "blend": "Overlay"}));
        let black = rect(&mut s, 20.0, 20.0, 100.0, 100.0, "#000000");
        run(&mut s, "paint.setFill", json!({"ids": [black], "color": {"c": 0, "m": 0, "y": 0, "k": 100}}));
        run(&mut s, "object.setOverprint", json!({"ids": [black], "fill": overprint}));
        let eps = run(&mut s, "document.exportEps", json!({"previewFormat": "none", "thumbnails": false}));
        let eps = vectorcraft_format::base64_decode(eps["dataBase64"].as_str().unwrap()).unwrap();
        assert_eq!(eps.windows(10).any(|w| w == b"/ImageType"), overprint, "the image in the file, overprint {overprint}");
        let drawn = u64::from(overprint);
        let reports = [
            (json!({}), drawn),
            (json!({"overprints": "preserve"}), drawn),
            (json!({"overprints": "discard"}), 0),
            (json!({"ids": [below, black]}), 0),
        ];
        for (p, expected) in reports {
            assert_eq!(preview(&mut s, p.clone())["counts"]["allRasterized"], expected, "{p}, overprint {overprint}");
        }
    }
}

/// A layer given by id stands for the art in its sublayers too: that art flattens in the sublayer
/// that holds it, and locked art there stays. A report on the whole document counts the sublayer.
#[test]
fn a_layer_flattens_the_art_in_its_sublayers() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let mut held = layer;
    for _ in 0..2 {
        held = NodeId(run(&mut s, "layer.newSublayer", json!({"parent": held.0}))["id"].as_u64().unwrap());
    }
    run(&mut s, "layer.setCurrent", json!({"id": held.0}));
    let (shown, locked) = (rect(&mut s, 10.0, 10.0, 40.0, 40.0, "#ff0000"), rect(&mut s, 100.0, 100.0, 40.0, 40.0, "#0000ff"));
    run(&mut s, "transparency.set", json!({"ids": [shown, locked], "opacity": 50}));
    run(&mut s, "object.lock", json!({"ids": [locked]}));

    let sublayer = s.doc().unwrap().doc.children(Some(layer)).unwrap()[0].id.0;
    assert_eq!(ids(&preview(&mut s, json!({"highlight": "transparentObjects"}))), [sublayer]);
    assert_eq!(ids(&preview(&mut s, json!({"ids": [layer.0], "highlight": "transparentObjects"}))), [shown]);

    run(&mut s, "object.flattenTransparency", json!({"ids": [layer.0]}));
    let d = &s.doc().unwrap().doc;
    assert!(d.node(NodeId(shown)).is_none(), "the square became flat art");
    assert_eq!(d.node(NodeId(locked)).map(|n| n.opacity), Some(0.5), "the locked square stays");
    assert_eq!(d.children(Some(held)).map(|c| c.len()), Some(2), "the flat art is in the sublayer");
}

/// A layer with opacity or a blend mode of its own counts as one transparent object, in a report on
/// the whole document and in one on the layer, though its art has no transparency. An effect of the
/// layer that only reshapes its art does not count.
#[test]
fn a_layer_with_its_own_transparency_counts_as_one_object() {
    for look in [json!({"opacity": 50}), json!({"blend": "Multiply"})] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        rect(&mut s, 10.0, 10.0, 40.0, 40.0, "#ff0000");
        rect(&mut s, 30.0, 30.0, 40.0, 40.0, "#0000ff");
        let mut set = look.clone();
        set["ids"] = json!([layer]);
        run(&mut s, "transparency.set", set);
        for p in [json!({}), json!({"ids": [layer]})] {
            for highlight in ["transparentObjects", "allAffected"] {
                let mut p = p.clone();
                p["highlight"] = json!(highlight);
                let v = preview(&mut s, p);
                assert_eq!((ids(&v), &v["counts"][highlight]), (vec![layer], &json!(1)), "{look}, {highlight}");
                let b = &v["regions"][0]["bounds"];
                assert_eq!(*b, json!({"x": 10.0, "y": 10.0, "width": 60.0, "height": 60.0}), "{look}, {highlight}");
            }
        }
    }
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    rect(&mut s, 10.0, 10.0, 40.0, 40.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"ids": [layer], "effect": "distort.transform", "params": {"moveH": 20}}));
    assert_eq!(preview(&mut s, json!({}))["counts"]["transparentObjects"], 0);
}

#[test]
fn an_opaque_document_reports_nothing() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    rect(&mut s, 50.0, 50.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "text.create", json!({"x": 20, "y": 200, "text": "Solid", "size": 30}));
    for h in Highlight::ALL {
        let v = preview(&mut s, json!({ "highlight": h.id(), "preset": "low" }));
        assert!(v["regions"].as_array().unwrap().is_empty(), "{}", h.id());
        assert!(v["counts"].as_object().unwrap().values().all(|c| c == 0), "{}: {}", h.id(), v["counts"]);
        assert_eq!(v["highlight"], h.id());
    }
}

#[test]
fn rasterized_areas_follow_the_balance_and_raster_effects() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50}));
    // Balance 0 rasterizes the group whole: a complex region, also among all rasterized ones.
    let v = preview(&mut s, json!({"highlight": "rasterizedRegions", "balance": 0}));
    assert_eq!((v["counts"]["rasterizedRegions"].as_u64(), v["counts"]["allRasterized"].as_u64()), (Some(1), Some(1)));
    let r = &v["regions"][0]["bounds"];
    assert!(r["x"].as_f64().unwrap() <= 10.0 && r["width"].as_f64().unwrap() >= 150.0, "{r}");
    // A raster effect rasterizes where it reaches, whatever the balance.
    let e = rect(&mut s, 200.0, 200.0, 50.0, 50.0, "#20a040");
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [e]}));
    let v = preview(&mut s, json!({"highlight": "allRasterized", "preset": "high"}));
    assert_eq!((v["counts"]["rasterizedRegions"].as_u64(), v["counts"]["allRasterized"].as_u64()), (Some(0), Some(1)));
    assert_eq!(v["counts"]["transparentObjects"], 2);
    // Only some objects (`ids`), and the options in force.
    let v = preview(&mut s, json!({"ids": [a], "highlight": "allAffected"}));
    assert_eq!(v["counts"]["allAffected"], 0, "alone, the red square has no transparency");
    assert!(s.execute("flattener.preview", &json!({"highlight": "sparkles"})).is_err());
    assert!(s.execute("flattener.preview", &json!({"overprints": "maybe"})).is_err());
}

/// A report on the whole document gives a filled group's bounds without its template sublayer. A
/// report on the group itself counts the sublayer.
#[test]
fn regions_leave_out_the_template_sublayers_the_report_leaves_out() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, Node, NodeKind, Symbol};

    let mut s = session();
    let mut id = 0;
    s.edit("Art", |d, _| {
        let [near, far] = [10.0, 100.0].map(|at| {
            let square = shapes::rectangle(Rect::new(at, at, at + 20.0, at + 20.0));
            Arc::new(Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        });
        let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
            *template = true;
            children.push(far);
        }
        let mut group = Node::group(d.alloc_id(), vec![near, Arc::new(notes)]);
        group.appearance.set_fill(Paint::solid(Color::BLACK));
        group.opacity = 0.5;
        id = group.id.0;
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        Ok(())
    })
    .unwrap();
    let mut widths = |p: Value| {
        let v = preview(&mut s, p);
        assert_eq!(ids(&v), [id]);
        v["regions"][0]["bounds"]["width"].as_f64().unwrap()
    };
    assert_eq!(widths(json!({"highlight": "transparentObjects"})), 20.0);
    assert_eq!(widths(json!({"highlight": "transparentObjects", "ids": [id]})), 110.0);
    // The group as the art of a symbol: the instance that replaces it measures by that art.
    s.edit("Symbol", |d, _| {
        let layer = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
        let art = layer.remove(0);
        let mut instance = Node::new(art.id, NodeKind::SymbolInstance { symbol: "Art".into(), xf: Default::default() });
        instance.opacity = 0.5;
        layer.push(Arc::new(instance));
        let art = Arc::new(Node { id: d.alloc_id(), ..Node::clone(&art) });
        d.symbols.push(Symbol { name: "Art".into(), art, dynamic: false });
        Ok(())
    })
    .unwrap();
    let v = preview(&mut s, json!({"highlight": "transparentObjects"}));
    assert_eq!(ids(&v), [id]);
    assert_eq!(v["regions"][0]["bounds"]["width"], 20.0, "an instance");
}

#[test]
fn overprints_and_patterns_are_reported() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#ff0000");
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let p = rect(&mut s, 100.0, 100.0, 100.0, 100.0, "#000000");
    run(&mut s, "paint.setFill", json!({"ids": [p], "swatch": "Dots"}));
    let top = rect(&mut s, 150.0, 150.0, 100.0, 100.0, "#ffcc00");
    run(&mut s, "transparency.set", json!({"ids": [top], "opacity": 60}));
    let v = preview(&mut s, json!({"highlight": "expandedPatterns"}));
    assert_eq!(ids(&v), [p]);
    // An overprinting object alone: affected once overprints are discarded.
    let op = rect(&mut s, 10.0, 220.0, 40.0, 40.0, "#00ffff");
    run(&mut s, "object.setOverprint", json!({"ids": [op], "fill": true}));
    assert_eq!(preview(&mut s, json!({}))["counts"]["allAffected"], 2);
    for o in ["discard", "simulate"] {
        let v = preview(&mut s, json!({ "overprints": o, "highlight": "allAffected" }));
        assert!(ids(&v).contains(&op), "{o}");
        assert_eq!(v["options"]["preserveOverprints"], false);
    }
}

/// A report on the whole document leaves out the art of its template layers, unlocked ones too: of a
/// template sublayer in a layer without an appearance, of a template layer, and of a template
/// sublayer in a filled layer inside that. A report on `ids`, or one `id`, takes the art it names.
#[test]
fn a_report_on_the_document_leaves_out_template_layers() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};

    let mut s = session();
    let (kept, shown, notes, top, nested) = s
        .edit("Art", |d, _| {
            let art = d.layers[0].id;
            let [kept, notes, top, filled, inner] = ["Kept", "Notes", "Top", "Filled", "Inner"].map(|name| d.add_layer(Some(name)));
            for (layer, parent) in [(kept, art), (notes, kept), (filled, top), (inner, filled)] {
                d.move_node(layer, Some(parent), 0)?;
            }
            for layer in [notes, top, inner] {
                if let Some(NodeKind::Layer { template, .. }) = d.node_mut(layer).map(|n| &mut n.kind) {
                    *template = true;
                }
            }
            d.node_mut(filled).unwrap().appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
            let mut square = |layer: NodeId, at: f64| {
                let id = d.alloc_id();
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(at, at, at + 20.0, at + 20.0));
                d.insert(Some(layer), usize::MAX, Node::path(id, path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0)))?;
                Ok::<_, EngineError>(id.0)
            };
            Ok((kept.0, square(kept, 10.0)?, square(notes, 200.0)?, square(top, 100.0)?, square(inner, 150.0)?))
        })
        .unwrap();
    let strokes = |s: &mut Session, mut p: Value| {
        p["highlight"] = json!("outlinedStrokes");
        p["strokesToOutlines"] = json!(true);
        let mut found = ids(&preview(s, p));
        found.sort_unstable();
        found
    };
    assert_eq!(strokes(&mut s, json!({})), [shown]);
    let v = preview(&mut s, json!({"highlight": "allAffected", "strokesToOutlines": true}));
    assert_eq!((ids(&v), &v["counts"]["allAffected"]), (vec![kept], &json!(1)));
    let bounds = &v["regions"][0]["bounds"];
    assert!(bounds["x"].as_f64().unwrap() + bounds["width"].as_f64().unwrap() < 100.0, "the template's square is not measured: {bounds}");
    // Named art is reported wherever it is.
    assert_eq!(strokes(&mut s, json!({"ids": [kept]})), [shown, notes]);
    assert_eq!(strokes(&mut s, json!({"ids": [top, nested]})), [top, nested]);
    assert_eq!(strokes(&mut s, json!({"id": top})), [top]);
    // A transparent sublayer counts for its own art, not when only its template sublayer has any.
    s.edit("Opacity", |d, _| {
        d.node_mut(NodeId(kept)).unwrap().opacity = 0.5;
        Ok(())
    })
    .unwrap();
    assert_eq!(preview(&mut s, json!({}))["counts"]["transparentObjects"], 1);
    s.edit("Remove", |d, _| Ok(d.remove(NodeId(shown))?)).unwrap();
    assert_eq!(preview(&mut s, json!({}))["counts"]["transparentObjects"], 0);
}

/// A transparent instance of a symbol counts when the symbol has art outside its template
/// sublayers, also through the instances in the symbol's own art.
#[test]
fn a_report_on_the_document_leaves_out_instances_of_template_art() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, LayerColor, Node, NodeKind, Symbol};

    for (template, nested) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut s = session();
        s.edit("Art", |d, _| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 80.0, 80.0));
            let square = Node::path(d.alloc_id(), path, Appearance::default_art());
            let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            if let NodeKind::Layer { template: is_template, .. } = &mut notes.kind {
                *is_template = template;
            }
            notes.children_mut().unwrap().push(Arc::new(square));
            let mut art = Node::layer(d.alloc_id(), "Art", LayerColor::Preset(0));
            art.children_mut().unwrap().push(Arc::new(notes));
            d.symbols.push(Symbol { name: "Inner".into(), art: Arc::new(art), dynamic: false });
            let mut instance = |symbol: &str| {
                let xf = craft_geom::Affine::IDENTITY;
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
            };
            let (inner, mut shown) = (instance("Inner"), instance(if nested { "Outer" } else { "Inner" }));
            d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(inner), dynamic: false });
            shown.opacity = 0.5;
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, shown)?;
            Ok(())
        })
        .unwrap();
        let counted = &preview(&mut s, json!({}))["counts"]["transparentObjects"];
        assert_eq!(*counted, json!(u32::from(!template)), "template sublayer: {template}, nested: {nested}");
    }
}

/// The bounds of a transparent sublayer take in a symbol instance in it by the symbol's art, and leave
/// out an instance whose symbol holds only a template sublayer.
#[test]
fn a_sublayer_is_measured_by_the_art_its_symbol_instances_draw() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, Node, NodeKind, Symbol};

    for (template, width) in [(true, 20.0), (false, 150.0)] {
        let mut s = session();
        s.edit("Art", |d, _| {
            let mut square = |at: f64, size: f64| {
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(at, at, at + size, at + size));
                Arc::new(Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
            };
            let (near, held) = (square(10.0, 20.0), square(0.0, 60.0));
            let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            if let NodeKind::Layer { template: is_template, children, .. } = &mut notes.kind {
                (*is_template, *children) = (template, vec![held]);
            }
            let mut art = Node::layer(d.alloc_id(), "Art", LayerColor::Preset(0));
            art.children_mut().unwrap().push(Arc::new(notes));
            d.symbols.push(Symbol { name: "Notes".into(), art: Arc::new(art), dynamic: false });
            let xf = craft_geom::Affine::translate((100.0, 100.0));
            let far = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Notes".into(), xf });
            let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", LayerColor::Preset(2));
            sublayer.opacity = 0.5;
            *sublayer.children_mut().unwrap() = vec![near, Arc::new(far)];
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, sublayer)?;
            Ok(())
        })
        .unwrap();
        let v = preview(&mut s, json!({"highlight": "transparentObjects"}));
        let regions = v["regions"].as_array().unwrap();
        assert_eq!(regions.len(), 1, "template sublayer: {template}");
        assert_eq!(regions[0]["bounds"], json!({"x": 10.0, "y": 10.0, "width": width, "height": width}), "template sublayer: {template}");
    }
}

/// A transparent blend, envelope, repeat or Intertwine object of symbol instances counts when the
/// symbol has art outside its template sublayers. The boundary of a Repeater is not art it draws.
#[test]
fn a_report_on_the_document_leaves_out_live_objects_of_template_art() {
    use std::sync::Arc;
    use vectorcraft_doc::live::EnvelopeOptions;
    use vectorcraft_doc::{
        Appearance, BlendSpacing, BlendSpec, EnvelopeKind, LayerColor, Node, NodeKind, RepeatKind, RepeatSpec, Symbol, repeater::RepeaterGrid,
    };

    let square = |at: f64| craft_geom::shapes::rectangle(craft_geom::Rect::new(at, at, at + 60.0, at + 60.0));
    for template in [true, false] {
        for holder in ["blend", "envelope", "radial repeat", "repeater", "intertwine"] {
            let mut s = session();
            s.edit("Art", |d, _| {
                let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
                if let NodeKind::Layer { template: is_template, .. } = &mut notes.kind {
                    *is_template = template;
                }
                let art = Node::path(d.alloc_id(), square(20.0), Appearance::default_art());
                notes.children_mut().unwrap().push(Arc::new(art));
                let mut art = Node::layer(d.alloc_id(), "Art", LayerColor::Preset(0));
                art.children_mut().unwrap().push(Arc::new(notes));
                d.symbols.push(Symbol { name: "Notes".into(), art: Arc::new(art), dynamic: false });
                let mut children: Vec<_> = [0.0, 100.0]
                    .map(|x| {
                        let xf = craft_geom::Affine::translate((x, 0.0));
                        Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Notes".into(), xf }))
                    })
                    .into();
                let kind = match holder {
                    "blend" => {
                        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
                        NodeKind::Blend { children, spec: Box::new(spec) }
                    }
                    "envelope" => NodeKind::Envelope {
                        content: children,
                        kind: Box::new(EnvelopeKind::TopObject { path: square(20.0), corners: None, axes: None }),
                        fidelity: 50.0,
                        editing: false,
                        options: EnvelopeOptions::default(),
                        frame: Box::default(),
                    },
                    "radial repeat" => NodeKind::Repeat(RepeatSpec {
                        kind: RepeatKind::Radial {
                            instances: 3,
                            radius: 40.0,
                            center: craft_geom::Point::new(100.0, 100.0),
                            reverse_overlap: false,
                            start_angle: 0.0,
                            end_angle: 360.0,
                        },
                        source: children,
                    }),
                    "repeater" => {
                        children.push(Arc::new(Node::path(d.alloc_id(), square(20.0), Appearance::default_art())));
                        let grid = RepeaterGrid::for_source(craft_geom::Rect::new(0.0, 0.0, 60.0, 60.0));
                        NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source: children })
                    }
                    _ => NodeKind::Intertwine { children },
                };
                let shown = Node { opacity: 0.5, ..Node::new(d.alloc_id(), kind) };
                let layer = d.layers[0].id;
                d.insert(Some(layer), 0, shown)?;
                Ok(())
            })
            .unwrap();
            let counted = &preview(&mut s, json!({}))["counts"]["transparentObjects"];
            assert_eq!(*counted, json!(u32::from(!template)), "template sublayer: {template}, {holder}");
        }
    }
}
