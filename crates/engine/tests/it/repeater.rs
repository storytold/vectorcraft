//! Repeater command refusals, boundary roles, and atomic option updates.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use std::sync::Arc;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, RepeatKind, SymbolRegistration};
use vectorcraft_engine::cmd::{REPEATER_BOUNDARY_KINDS, can_make_repeater};
use vectorcraft_engine::{Prefs, Session, UiRequest, ViewInfo};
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
fn style_edits_sources_as_one_step_without_touching_the_boundary() {
    let mut s = session();
    for (name, w) in [("Block", 9.0), ("Dash", 12.0)] {
        let art = rect(&mut s, 180.0, 0.0, w, 8.0);
        select(&mut s, &[art]);
        s.execute("symbol.new", &json!({ "name": name, "keepArt": true, "registration": 0 })).unwrap();
    }
    let (boundary, square) = shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap()).0;
    let before = undo_steps(&s);
    let added = s.execute("object.repeater.editSources", &json!({ "id": id, "action": "add", "symbol": "Block" })).unwrap();
    let block = added["sources"][1]["id"].as_u64().unwrap();
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(added["sources"][0]["id"], square.0);
    assert_ne!(block, boundary.0);
    let doc = &s.doc().unwrap().doc;
    let NodeKind::Repeat(spec) = &doc.node(NodeId(id)).unwrap().kind else { panic!("missing Repeater") };
    let symbols = doc.symbol_boxes();
    let centers: Vec<_> = spec.repeated().iter().map(|source| source.geometric_bounds_with(&symbols).unwrap().center()).collect();
    assert!(centers[0].distance(centers[1]) < 1e-9, "registration does not move the added source away from the selection");
    let moved = s.execute("object.repeater.editSources", &json!({ "action": "move", "source": block, "to": 0 })).unwrap();
    assert_eq!(moved["sources"][0]["symbol"], "Block");
    assert_eq!(undo_steps(&s), before + 2);
    let replaced = s.execute("object.repeater.editSources", &json!({ "action": "replace", "source": block, "symbol": "Dash" })).unwrap();
    assert_eq!(replaced["sources"][0]["id"], block);
    assert_eq!(replaced["sources"][0]["symbol"], "Dash");
    for unchanged in [json!({ "action": "replace", "source": block, "symbol": "Dash" }), json!({ "action": "move", "source": block, "to": 0 })] {
        assert_eq!(s.execute("object.repeater.editSources", &unchanged).unwrap(), replaced);
        assert_eq!(undo_steps(&s), before + 3, "{unchanged} changes nothing");
    }
    assert!(s.execute("object.repeater.editSources", &json!({ "action": "remove", "source": boundary.0 })).is_err());
    assert_eq!(undo_steps(&s), before + 3);
    s.execute("edit.undo", &json!({})).unwrap();
    let undone = s.execute("object.repeater.sources", &json!({ "id": id })).unwrap();
    assert_eq!(undone, moved);
    s.execute("object.repeater.editSources", &json!({ "action": "remove", "source": block })).unwrap();
    assert!(s.execute("object.repeater.editSources", &json!({ "action": "remove", "source": square.0 })).is_err());
    assert_eq!(info(&mut s)["boundary"], boundary.0);
}

#[test]
fn style_centers_added_and_replaced_symbols_by_their_art() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let target = rect(&mut s, 10.0, 15.0, 6.0, 4.0);
    let art = rect(&mut s, 45.0, 35.0, 18.0, 8.0);
    select(&mut s, &[art]);
    let existing = id_of(&s.execute("symbol.new", &json!({ "name": "Offset", "registration": 0 })).unwrap());
    s.edit("Displace the symbol art and name the target", |doc, _| {
        Arc::make_mut(&mut doc.symbols[0].art).transform(Affine::translate((18.0, -12.0)), false);
        doc.node_mut(target).unwrap().name = Some("Keep this name".into());
        Ok(())
    })
    .unwrap();

    let (add_at, replace_at, existing_center, existing_xf) = {
        let doc = &s.doc().unwrap().doc;
        let symbols = doc.symbol_boxes();
        let target = doc.node(target).unwrap().geometric_bounds_with(&symbols).unwrap();
        let existing = doc.node(existing).unwrap();
        let NodeKind::SymbolInstance { xf, .. } = &existing.kind else { panic!("missing symbol instance") };
        let actual = existing.geometric_bounds_with(&symbols).unwrap();
        let add_at = target.union(actual).center();
        let nominal = target.union(existing.geometric_bounds().unwrap()).center();
        assert!(add_at.distance(nominal) > 1.0, "the displaced art changes the center of the source bounds");
        (add_at, target.center(), actual.center(), *xf)
    };
    let id = id_of(&s.execute("object.repeater.make", &json!({ "ids": [boundary.0, target.0, existing.0], "boundary": boundary.0 })).unwrap());
    let check_source = |s: &Session, source: NodeId, at: Point| {
        let doc = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("missing Repeater") };
        let source = spec.repeated().iter().find(|node| node.id == source).unwrap();
        let NodeKind::SymbolInstance { symbol, xf } = &source.kind else { panic!("missing symbol instance") };
        assert_eq!(symbol, "Offset");
        let bounds = source.geometric_bounds_with(&doc.symbol_boxes()).unwrap();
        assert!(bounds.center().distance(at) < 1e-9, "expected center {at:?}, got {bounds:?}");
        assert_eq!(doc.symbol_registration(symbol), SymbolRegistration(0));
        let expected = Affine::translate(at - existing_center) * existing_xf;
        let error: f64 = xf.as_coeffs().into_iter().zip(expected.as_coeffs()).map(|(got, want)| (got - want).abs()).sum();
        assert!(error < 1e-9, "centering preserves the natural scale and moves the registration point with the art: {error}");
    };

    let added = s.execute("object.repeater.editSources", &json!({ "id": id.0, "action": "add", "symbol": "Offset" })).unwrap();
    let sources = added["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 3);
    check_source(&s, id_of(&sources[2]), add_at);
    let replaced =
        s.execute("object.repeater.editSources", &json!({ "id": id.0, "action": "replace", "source": target.0, "symbol": "Offset" })).unwrap();
    let replaced = replaced["sources"].as_array().unwrap().iter().find(|source| source["id"] == target.0).unwrap();
    assert_eq!(replaced["name"], "Keep this name");
    check_source(&s, target, replace_at);
}

#[test]
fn style_geometry_copies_applies_and_round_trips_without_replacing_art() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({ "spaceX": 19 })).unwrap()).0;
    let packet = s.execute("object.repeater.geometry.copy", &json!({ "id": id })).unwrap();
    s.execute("object.repeater.geometry.save", &json!({ "id": id, "name": "Open grid" })).unwrap();
    s.execute("object.repeater.geometry.save", &json!({ "id": id, "name": "Wide grid", "scope": "preset" })).unwrap();
    let drawing = serde_json::to_vec(&s.doc().unwrap().doc).unwrap();
    let file: Document = serde_json::from_slice(&drawing).unwrap();
    assert!(file.repeater_styles.contains_key("Open grid"));
    assert!(!file.repeater_styles.contains_key("Wide grid"));
    let prefs: Prefs = serde_json::from_slice(&serde_json::to_vec(&s.prefs).unwrap()).unwrap();
    assert!(prefs.repeater_presets.contains_key("Wide grid"));
    s.execute("object.repeater.options", &json!({ "spaceX": 3, "ids": [id] })).unwrap();
    let before = undo_steps(&s);
    assert_eq!(s.execute("object.repeater.geometry.paste", &json!({ "id": id, "data": packet })).unwrap()["changed"], true);
    assert_eq!(info(&mut s)["spaceX"], 19.0);
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(s.execute("object.repeater.geometry.apply", &json!({ "id": id, "name": "Open grid" })).unwrap()["changed"], false);
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(s.execute("object.repeater.sources", &json!({ "id": id })).unwrap()["sources"][0]["id"], square.0);
    assert_eq!(info(&mut s)["boundary"], boundary.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], 3.0);
}

#[test]
fn style_geometry_keeps_target_source_rotation_history() {
    let mut s = session();
    let make_rotated = |s: &mut Session, angle| {
        let boundary = rect(s, 0.0, 0.0, 100.0, 60.0);
        let art = rect(s, 10.0, 10.0, 12.0, 4.0);
        select(s, &[boundary, art]);
        let id = id_of(&s.execute("object.repeater.make", &json!({"geometry":"alongPath","pathOptions":{"rotateByPath":true}})).unwrap());
        s.execute("object.rotate", &json!({"angle":angle,"origin":[0,0]})).unwrap();
        id.0
    };
    let art_angle = |s: &Session, id| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("missing Repeater") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("missing Repeater geometry") };
        grid.guide_art_angle
    };
    let donor = make_rotated(&mut s, 90);
    let target = make_rotated(&mut s, 180);
    s.execute("object.repeater.options", &json!({"ids":[donor],"pathOptions":{"fixedCount":7}})).unwrap();
    let donor_angle = art_angle(&s, donor);
    let target_angle = art_angle(&s, target);
    assert_ne!(donor_angle, 0.0);
    assert_ne!(target_angle, 0.0);
    assert_ne!(donor_angle, target_angle);

    let mut packet = s.execute("object.repeater.geometry.copy", &json!({"id":donor})).unwrap();
    assert!(packet["geometry"].get("guideArtAngle").is_none());
    for scope in ["style", "preset"] {
        s.execute("object.repeater.geometry.save", &json!({"id":donor,"name":"Along Path","scope":scope})).unwrap();
        let saved = if scope == "style" { &s.doc().unwrap().doc.repeater_styles } else { &s.prefs.repeater_presets };
        assert_eq!(saved["Along Path"].guide_art_angle, 0.0);
        assert_eq!(s.execute("object.repeater.geometry.apply", &json!({"id":target,"name":"Along Path","scope":scope})).unwrap()["changed"], true);
        assert_eq!(art_angle(&s, target), target_angle);
        assert_eq!(s.execute("object.repeater.info", &json!({"ids":[target]})).unwrap()["repeaters"][0]["pathOptions"]["fixedCount"], 7);
        s.execute("edit.undo", &json!({})).unwrap();
    }

    assert_eq!(s.execute("object.repeater.geometry.paste", &json!({"id":target})).unwrap()["changed"], true);
    assert_eq!(art_angle(&s, target), target_angle);
    s.execute("edit.undo", &json!({})).unwrap();
    packet["geometry"]["guideArtAngle"] = json!(donor_angle);
    assert_eq!(s.execute("object.repeater.geometry.paste", &json!({"id":target,"data":packet})).unwrap()["changed"], true);
    assert_eq!(art_angle(&s, target), target_angle);
}

#[test]
fn style_distorted_switch_applies_boundary_effects_to_the_repeated_art() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    s.edit("Move Boundary Appearance", |doc, _| {
        doc.node_mut(boundary).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({ "moveH": 40 }),
            visible: true,
        });
        Ok(())
    })
    .unwrap();
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let evaluated = |session: &Session| {
        let doc = &session.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("missing Repeater") };
        spec.expand(Some(doc))
    };
    let artwork = evaluated(&s);
    assert!(artwork[0].appearance.effects.is_empty());
    let clip = &artwork[0].children().unwrap()[0];
    assert!(clip.geometric_bounds().unwrap().x0 > 0.0);
    let steps = undo_steps(&s);
    s.execute("object.repeater.options", &json!({ "distorted": true })).unwrap();
    let distorted = evaluated(&s);
    assert_eq!(distorted[0].appearance.effects[0].id, "distort.transform");
    assert_eq!(distorted[0].appearance.effects[0].params["moveH"], 40);
    assert_eq!(distorted[0].children().unwrap()[0].geometric_bounds().unwrap().x0, 0.0);
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn every_vector_export_warns_of_a_distorted_repeater_that_stays_live() {
    use vectorcraft_render::effects::{REPEATER_UNDISTORTED, with_repeater_allowance};
    let mut s = session();
    let (boundary, art) = shapes(&mut s);
    s.execute("effect.apply", &json!({ "ids": [boundary.0], "effect": "distort.transform", "params": { "moveH": 40 } })).unwrap();
    select(&mut s, &[boundary, art]);
    s.execute("object.repeater.make", &json!({ "distorted": true })).unwrap();
    // With each: how often the export warns when the Repeater fits in the allowance, and when not.
    // Flattening for EPS draws a live one with its distortion; the editing data doesn't.
    let mut wrong = vec![];
    for (params, fits, live) in [
        (json!({ "format": "svg" }), 0, 1),
        (json!({ "format": "pdf" }), 0, 1),
        (json!({ "format": "ai" }), 0, 1),
        (json!({ "format": "ai", "pdfCompatible": false }), 0, 1),
        (json!({ "format": "ai", "aiVersion": "7" }), 0, 1),
        (json!({ "format": "eps" }), 0, 0),
        (json!({ "format": "eps", "editableEps": true }), 0, 1),
        (json!({ "format": "dxf" }), 0, 1),
        (json!({ "format": "emf" }), 0, 1),
        (json!({ "format": "wmf" }), 0, 1),
        (json!({ "format": "pict" }), 0, 1),
        (json!({ "format": "hpgl" }), 0, 1),
    ] {
        let mut warned = || {
            let out = s.execute("document.export", &params).unwrap();
            out["warnings"].as_array().into_iter().flatten().filter(|w| *w == REPEATER_UNDISTORTED).count()
        };
        let got = (warned(), with_repeater_allowance(0, &mut warned));
        if got != (fits, live) {
            wrong.push(format!("{params}: {got:?}, not {:?}", (fits, live)));
        }
    }
    // The EPS writer by itself, on art that was not flattened first.
    let doc = s.doc().unwrap().doc.clone();
    let o = vectorcraft_eps::EpsOptions { region: craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0), ..Default::default() };
    let warned = || vectorcraft_eps::export(&doc, &o, None, None).unwrap().warnings.iter().filter(|w| *w == REPEATER_UNDISTORTED).count();
    let got = (warned(), with_repeater_allowance(0, warned));
    if got != (0, 1) {
        wrong.push(format!("the EPS writer: {got:?}, not (0, 1)"));
    }
    // The Repeater in the art of a placed document is baked too when it fits, but not one in an opacity
    // mask or a pattern tile there. These count in the files that hold masks or patterns.
    let (mut masked, mut tiled) = (Document::clone(&doc), Document::clone(&doc));
    let layer = doc.default_layer().unwrap();
    let repeater = doc.node(layer).unwrap().children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Repeat(_))).unwrap().clone();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0));
    let mut square = Node::path(Document::clone(&doc).alloc_id(), path, vectorcraft_doc::Appearance::default_art());
    square.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
    tiled.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![repeater.clone()]));
    tiled.remove(repeater.id).unwrap();
    tiled.insert(Some(layer), 0, square.clone()).unwrap();
    square.appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    square.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*repeater).clone(), true)));
    masked.remove(repeater.id).unwrap();
    masked.insert(Some(layer), 0, square).unwrap();
    let mut clear = Document::clone(&doc);
    clear.node_mut(repeater.id).unwrap().opacity = 0.0;
    let path = std::env::temp_dir().join(format!("vectorcraft-placed-repeater-{}.vectorcraft", std::process::id()));
    // With each: the files that don't warn when the Repeater does not fit in the allowance, and
    // whether it is baked when it does.
    for (what, doc, without, bakes) in [
        ("a placed document", &*doc, &[][..], true),
        ("a mask in a placed document", &masked, &["tiny12", "ai7", "dxf", "emf", "wmf", "pict", "hpgl"][..], false),
        ("a pattern in a placed document", &tiled, &["dxf", "wmf", "pict", "hpgl"][..], false),
        // These formats hold no opacity, so their writers leave the art out.
        ("art at 0% opacity in a placed document", &clear, &["ai7", "emf", "wmf", "pict", "hpgl"][..], true),
    ] {
        std::fs::write(&path, vectorcraft_format::save_file(doc)).unwrap();
        let mut s = session();
        s.execute("file.place", &json!({ "path": path.to_string_lossy() })).unwrap();
        let mut placed = 0;
        s.doc().unwrap().doc.visit_placed(|_, _| placed += 1);
        assert_eq!(placed, 1, "the document is placed as one object");
        for format in ["svg", "tiny12", "pdf", "ai", "ai7", "eps", "dxf", "emf", "wmf", "pict", "hpgl"] {
            let params = match format {
                "tiny12" => json!({ "format": "svg", "profile": "tiny12" }),
                "ai7" => json!({ "format": "ai", "aiVersion": "7" }),
                // The art and the editing data both lose the distortion: one warning.
                "eps" => json!({ "format": "eps", "editableEps": true }),
                _ => json!({ "format": format }),
            };
            let mut warned = || {
                let out = s.execute("document.export", &params).unwrap();
                out["warnings"].as_array().into_iter().flatten().filter(|w| *w == REPEATER_UNDISTORTED).count()
            };
            let got = (warned(), with_repeater_allowance(0, &mut warned));
            let live = usize::from(!without.contains(&format));
            // The legacy .ai writer doesn't bake the art of placed documents.
            let expected = (if bakes && format != "ai7" { 0 } else { live }, live);
            if got != expected {
                wrong.push(format!("{format}, in {what}: {got:?}, not {expected:?}"));
            }
        }
        std::fs::remove_file(&path).unwrap();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A live object can hold a distorted Repeater in art that a writer bakes first, leaves out, cuts off
/// or paints over: that Repeater is not written without its distortion, so the export doesn't warn.
/// Where the same art is written, it does.
#[test]
fn exports_warn_of_a_live_distorted_repeater_only_where_they_write_it() {
    use vectorcraft_doc::repeater::{BackdropMode, BoundaryDistortion};
    use vectorcraft_doc::{Appearance, Effect, RepeatSpec, Symbol, TextObject};
    use vectorcraft_render::effects::{REPEATER_UNDISTORTED, with_repeater_allowance};
    let square = |side| Node::path(NodeId(0), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, side, side)), Appearance::default_art());
    let repeater = |art: Node, distorted: bool, colorizer| {
        let mut spec = RepeatSpec::repeater(vec![Arc::new(art)], Arc::new(square(60.0)));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.distorted = distorted;
        grid.backdrop.colorizer = colorizer;
        let effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true }];
        grid.boundary_distortion = distorted.then(|| Box::new(BoundaryDistortion { outline: None, effects }));
        Node::new(NodeId(0), NodeKind::Repeat(spec))
    };
    let shows = |name: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    let grid = |art: Node| Node::new(NodeId(0), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(art)], 0.0, 0.0)));
    let mut tiled = square(20.0);
    tiled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
    let mut text = TextObject::point(Point::new(10.0, 40.0), "A", Default::default());
    text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Copies"), Default::default()));
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
    let plain = || repeater(square(10.0), true, BackdropMode::None);
    // A distorted Repeater in `levels` intertwined objects, one in another.
    let nest = |levels| (0..levels).fold(plain(), |art, _| Node::new(NodeId(0), NodeKind::Intertwine { children: vec![Arc::new(art)] }));
    let doc = |art: Node| {
        let mut d = Document::new(100.0, 100.0);
        // Link 0 shows Link 1, and so on to Link 9, which shows Copies.
        let links = (0..10).map(|i| (format!("Link {i}"), shows(&if i < 9 { format!("Link {}", i + 1) } else { "Copies".into() })));
        for (name, art) in links.chain([("Copies".into(), plain())]) {
            d.symbols.push(Symbol { name, dynamic: false, art: Arc::new(art) });
        }
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(plain())]));
        let art = Node { id: d.alloc_id(), ..art };
        let layer = d.default_layer();
        d.insert(layer, 0, art).unwrap();
        d
    };
    let mut wrong = vec![];
    // `fits`: whether a distorted Repeater that is baked fits in the export's allowance.
    for (what, art, format, fits, live) in [
        // HP-GL bakes the art of each symbol instance that it places.
        ("a symbol", grid(shows("Copies")), "hpgl", true, false),
        ("a symbol", grid(shows("Copies")), "hpgl", false, true),
        // It expands live objects 8 levels deep.
        ("a Repeater at the deepest level", nest(7), "hpgl", false, true),
        ("a Repeater past the deepest level", nest(8), "hpgl", false, false),
        // It leaves the graphics in type out.
        ("a graphic in type", grid(text.clone()), "hpgl", false, false),
        ("a graphic in type", grid(text), "svg", false, true),
        // The sampled color of a copy replaces its pattern.
        ("a pattern in colored copies", repeater(tiled.clone(), false, BackdropMode::BackdropContent), "svg", false, false),
        ("a pattern in colored copies", repeater(tiled.clone(), false, BackdropMode::BackdropContent), "pdf", false, false),
        ("a pattern in copies", repeater(tiled.clone(), false, BackdropMode::None), "svg", false, true),
        ("a pattern in copies", repeater(tiled, false, BackdropMode::None), "pdf", false, true),
        // A legacy .ai file holds the art of symbols with a distorted Repeater at any depth.
        ("a symbol", grid(shows("Copies")), "ai7", true, false),
        ("a chain of symbols", grid(shows("Link 0")), "ai7", true, false),
        ("a chain of symbols", grid(shows("Link 0")), "ai7", false, true),
        ("the end of a chain of symbols", grid(shows("Link 8")), "ai7", false, true),
        // The writers that place a symbol's art still find the Repeater in it, through other symbols too.
        ("a symbol in a symbol", grid(shows("Link 9")), "svg", false, true),
        ("a symbol in a symbol", grid(shows("Link 9")), "pdf", false, true),
        ("a symbol in a symbol", grid(shows("Link 9")), "ai", false, true),
        ("a symbol in a symbol", grid(shows("Link 9")), "dxf", false, true),
        ("a symbol in a symbol", grid(shows("Link 9")), "emf", false, true),
        ("a symbol in a symbol", grid(shows("Link 9")), "wmf", false, true),
        ("a symbol in a symbol", grid(shows("Link 9")), "pict", false, true),
    ] {
        let params = match format {
            "ai7" => json!({ "format": "ai", "aiVersion": "7" }),
            // The editing data holds the pattern swatch too, whether or not the art shows it.
            "pdf" => json!({ "format": "pdf", "preserveEditing": false }),
            _ => json!({ "format": format }),
        };
        let mut s = Session::new();
        s.add_document(doc(art), None);
        let mut export = || s.execute("document.export", &params).unwrap();
        let out = if fits { export() } else { with_repeater_allowance(0, export) };
        let warnings = out["warnings"].as_array().cloned().unwrap_or_default();
        if warnings.iter().any(|w| w == REPEATER_UNDISTORTED) != live {
            wrong.push(format!("{format}, {what}, fits: {fits}: {warnings:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn pasting_geometry_keeps_the_distortion_a_plain_boundary_stored() {
    let mut s = session();
    let (boundary, art) = shapes(&mut s);
    s.execute("effect.apply", &json!({ "ids": [boundary.0], "effect": "distort.transform", "params": { "moveH": 40 } })).unwrap();
    select(&mut s, &[boundary, art]);
    let id = id_of(&s.execute("object.repeater.make", &json!({ "distorted": true })).unwrap());
    // A drawing can hold the stored distortion alone, without the effect on the boundary.
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(boundary).unwrap().appearance.effects.clear();
    let distortion = |s: &Session| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("missing Repeater") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("missing Repeater geometry") };
        grid.boundary_distortion.clone()
    };
    let stored = distortion(&s);
    assert_eq!(stored.as_ref().unwrap().effects[0].id, "distort.transform");
    let mut packet = s.execute("object.repeater.geometry.copy", &json!({ "id": id.0 })).unwrap();
    let steps = undo_steps(&s);
    assert_eq!(s.execute("object.repeater.geometry.paste", &json!({ "id": id.0, "data": packet })).unwrap()["changed"], false);
    assert_eq!((undo_steps(&s), distortion(&s)), (steps, stored.clone()));
    packet["geometry"]["spaceX"] = json!(7);
    assert_eq!(s.execute("object.repeater.geometry.paste", &json!({ "id": id.0, "data": packet })).unwrap()["changed"], true);
    assert_eq!(distortion(&s), stored, "a changed geometry keeps the target's distortion too");
}

#[test]
fn expand_keeps_the_random_boundary_effects_where_they_draw() {
    for clipped in [false, true] {
        let mut s = session();
        let (boundary, _) = shapes(&mut s);
        s.edit("Move Boundary Appearance", |doc, _| {
            doc.node_mut(boundary).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: json!({ "moveH": 1000, "moveV": 1000, "random": true }),
                visible: true,
            });
            Ok(())
        })
        .unwrap();
        let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
        s.execute("object.repeater.options", &json!({ "ids": [id.0], "distorted": true, "clipped": clipped })).unwrap();
        let drawn = {
            let doc = &s.doc().unwrap().doc;
            let live = doc.node(id).unwrap();
            vectorcraft_render::effects::expand_live_for_drawing(Some(doc), live)
                .iter()
                .filter_map(|art| vectorcraft_render::painted_bounds(doc, art))
                .reduce(|a, b| a.union(b))
                .unwrap()
        };
        s.execute("object.repeat.expand", &json!({ "ids": [id.0] })).unwrap();
        let doc = &s.doc().unwrap().doc;
        let expanded = doc.node(id).unwrap();
        assert!(!matches!(expanded.kind, NodeKind::Repeat(_)), "clipped {clipped}: Expand replaced the Repeater");
        let mut holders = 0;
        expanded.walk(&mut |c| holders += usize::from(c.id == id));
        assert_eq!(holders, 1, "clipped {clipped}: one object keeps the Repeater's id");
        assert_eq!(vectorcraft_render::painted_bounds(doc, expanded), Some(drawn), "clipped {clipped}: the copies stay where they drew");
    }
}

#[test]
fn repeat_commands_refuse_explicit_targets_on_locked_artboards() {
    for command in ["object.repeat.expand", "object.repeat.release"] {
        let mut s = session();
        shapes(&mut s);
        let target = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
        select(&mut s, &[]);
        {
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            d.artboards[0].rect = craft_geom::Rect::new(-500.0, -500.0, 500.0, 500.0);
            d.artboards[0].locked = true;
            assert!(d.on_locked_artboard(target));
        }
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        assert!(s.execute(command, &json!({"ids":[target.0]})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_steps(&s), steps);

        Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[0].locked = false;
        select(&mut s, &[]);
        s.execute(command, &json!({"ids":[target.0]})).unwrap();
    }
}

#[test]
fn make_chooses_the_default_boundary_from_paths_even_with_larger_grouped_art() {
    let mut s = session();
    let large = rect(&mut s, 0.0, 0.0, 80.0, 80.0);
    let boundary = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    select(&mut s, &[large]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let id = id_of(&s.execute("object.repeater.make", &json!({"ids": [group.0, large.0, boundary.0]})).unwrap());
    let node = s.doc().unwrap().doc.node(id).unwrap();
    let NodeKind::Repeat(spec) = &node.kind else { panic!("a Repeat") };
    assert_eq!(spec.source.iter().map(|node| node.id).collect::<Vec<_>>(), [group, boundary]);
    assert_eq!(info(&mut s)["boundary"], json!(boundary.0));
}

#[test]
fn make_chooses_the_backmost_compound_boundary_when_areas_tie() {
    let mut s = session();
    let outer = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    let hole = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    select(&mut s, &[outer, hole]);
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let top = rect(&mut s, 50.0, 0.0, 40.0, 40.0);
    s.execute("object.repeater.make", &json!({"ids": [top.0, compound.0]})).unwrap();
    assert_eq!(info(&mut s)["boundary"], json!(compound.0));
}

#[test]
fn make_refuses_a_default_boundary_when_only_groups_are_selected() {
    let mut s = session();
    for size in [40.0, 80.0] {
        let path = rect(&mut s, 0.0, 0.0, size, size);
        select(&mut s, &[path]);
        s.execute("object.group", &json!({})).unwrap();
    }
    s.execute("select.all", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    let error = s.execute("object.repeater.make", &json!({})).unwrap_err().to_string();
    assert!(error.contains(REPEATER_BOUNDARY_KINDS), "{error}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
}

/// Text around a circle 80 pt wide.
fn text_on_circle(s: &mut Session) -> NodeId {
    let circle = s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap()["id"].clone();
    id_of(&s.execute("text.createInPath", &json!({"path": circle, "mode": "onPath", "text": "Around", "size": 8})).unwrap())
}

/// The ids of the Repeater's sources, its boundary last.
fn source_ids(s: &Session, id: NodeId) -> Vec<NodeId> {
    let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a Repeat") };
    spec.source.iter().map(|node| node.id).collect()
}

const MAKE: &str = "object.repeater.make";

/// Large type in the bundled Inter, and a dot smaller than its letters, both selected.
fn letters_and_dot(s: &mut Session) -> (NodeId, NodeId) {
    let text = id_of(&s.execute("text.create", &json!({"x": 5, "y": 60, "text": "HI", "size": 60, "font": "Inter"})).unwrap());
    let dot = rect(s, 0.0, 0.0, 2.0, 2.0);
    select(s, &[text, dot]);
    (text, dot)
}

/// A placed image 40 pt wide and high.
fn image(s: &mut Session) -> NodeId {
    let mut png = Vec::new();
    let pixels = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.execute("file.place", &json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [20, 20]})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let bounds = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    s.execute("object.scale", &json!({"sx": 4000.0 / bounds.width(), "sy": 4000.0 / bounds.height()})).unwrap();
    id
}

/// The Repeater `id` of the active document.
fn repeater(s: &Session, id: NodeId) -> vectorcraft_doc::RepeatSpec {
    let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a Repeat") };
    spec.clone()
}

/// The bounds of the boundary's shape in the Repeater `id`.
fn filled(s: &Session, id: NodeId) -> craft_geom::Rect {
    repeater(s, id).boundary_area().unwrap().geometric_bounds().unwrap()
}

/// Whether two rectangles are the same within a hundredth of a point.
fn close(a: craft_geom::Rect, b: craft_geom::Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 0.01)
}

#[test]
fn make_fills_the_letters_of_the_largest_object() {
    let mut s = session();
    let (text, dot) = letters_and_dot(&mut s);
    assert_eq!(can_make_repeater(&s), Ok(()));
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    assert_eq!(source_ids(&s, id), [dot, text], "the type is the boundary");
    let letters = repeater(&s, id).boundary_area().unwrap();
    // The copies whose centers are in the letters are fewer than those that the box of the letters holds.
    let area = letters.path_data().unwrap().to_bezpath();
    let centers: Vec<Point> = {
        s.execute("object.repeater.options", &json!({"clipped": false})).unwrap();
        let spec = repeater(&s, id);
        let middle = spec.source_bounds().unwrap().center();
        spec.transforms(None).iter().map(|place| *place * middle).collect()
    };
    assert!(centers.len() > 4, "{}", centers.len());
    assert!(centers.iter().all(|at| craft_geom::kurbo::Shape::winding(&area, *at) != 0), "every copy is centered in a letter");
}

#[test]
fn copies_follow_an_edit_of_the_boundary_text() {
    let mut s = session();
    let (text, _) = letters_and_dot(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    let before = (filled(&s, id), info(&mut s)["copies"].as_u64().unwrap());
    s.execute("text.setText", &json!({"id": text.0, "text": "H"})).unwrap();
    select(&mut s, &[id]);
    let after = (filled(&s, id), info(&mut s)["copies"].as_u64().unwrap());
    assert!(after.0.width() < before.0.width() && after.1 < before.1, "{before:?} {after:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(close(filled(&s, id), before.0), "Undo gives the letters back");
}

#[test]
fn opening_a_drawing_lays_out_its_repeater_boundary_text_again() {
    use craft_geom::{FillRule, Rect, shapes};

    let mut s = session();
    let (text, _) = letters_and_dot(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({"boundary": text.0})).unwrap());
    let letters = filled(&s, id);
    let mut saved = Document::clone(&s.doc().unwrap().doc);
    let NodeKind::Repeat(spec) = &mut saved.node_mut(id).unwrap().kind else { panic!("a Repeat") };
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    let stale = Rect::new(1.0, 1.0, 3.0, 3.0);
    grid.boundary_region = Some(Box::new((shapes::rectangle(stale), FillRule::NonZero)));
    assert!(!close(letters, stale));
    let (_, anchors) = saved.native_read_size();
    let mut bare = saved.clone();
    let NodeKind::Repeat(spec) = &mut bare.node_mut(id).unwrap().kind else { panic!("a Repeat") };
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.boundary_region = None;
    assert_eq!(anchors, bare.native_read_size().1 + shapes::rectangle(stale).anchor_count(), "the saved letters count as read");
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&saved));
    s.execute("document.open", &json!({"name": "letters.vectorcraft", "dataBase64": data})).unwrap();
    assert!(close(filled(&s, id), letters));
}

/// A brush of the file can hold the only Repeater that fills type.
#[test]
fn opening_a_drawing_lays_out_the_boundary_text_of_a_brush_again() {
    use craft_geom::{FillRule, Rect, shapes};

    /// The Repeater of the brush "Band" in `brushes`.
    fn band(brushes: &mut [vectorcraft_brush::Brush]) -> &mut vectorcraft_doc::RepeatSpec {
        let brush = brushes.iter_mut().find(|brush| brush.name == "Band").unwrap();
        let NodeKind::Repeat(spec) = &mut brush.art_mut().remove(0).kind else { panic!("a Repeat") };
        spec
    }
    let bounds = |doc: &Document| band(&mut vectorcraft_brush::library(doc)).boundary_area().unwrap().geometric_bounds().unwrap();

    let mut s = session();
    let (text, _) = letters_and_dot(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({"boundary": text.0})).unwrap());
    s.execute("brush.new", &json!({"type": "art", "name": "Band", "ids": [id.0]})).unwrap();
    select(&mut s, &[id]);
    s.execute("edit.clear", &json!({})).unwrap();
    let mut saved = Document::clone(&s.doc().unwrap().doc);
    let letters = bounds(&saved);
    let stale = Rect::new(1.0, 1.0, 3.0, 3.0);
    let mut brushes = vectorcraft_brush::library(&saved);
    let RepeatKind::Repeater(grid) = &mut band(&mut brushes).kind else { panic!("a Repeater") };
    grid.boundary_region = Some(Box::new((shapes::rectangle(stale), FillRule::NonZero)));
    vectorcraft_brush::store(&mut saved, &brushes);
    assert!(close(bounds(&saved), stale) && !close(letters, stale));
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&saved));
    s.execute("document.open", &json!({"name": "brush.vectorcraft", "dataBase64": data})).unwrap();
    let opened = bounds(&s.doc().unwrap().doc);
    assert!(close(opened, letters), "{opened:?} {letters:?}");
}

/// The boundary's letters go around an inline symbol, whose size a file does not hold.
#[test]
fn opening_a_drawing_keeps_the_copies_in_reshaped_letters_beside_a_symbol() {
    let mut s = session();
    let bar = rect(&mut s, 0.0, 0.0, 30.0, 10.0);
    s.execute("symbol.new", &json!({"ids": [bar.0], "name": "Bar"})).unwrap();
    let (text, dot) = letters_and_dot(&mut s);
    s.execute("text.insertInline", &json!({"id": text.0, "at": 0, "symbol": "Bar"})).unwrap();
    s.execute("effect.apply", &json!({"ids": [text.0], "item": null, "effect": "distort.transform", "params": {"rotate": 30}})).unwrap();
    let id = id_of(&s.execute(MAKE, &json!({"ids": [text.0, dot.0], "boundary": text.0, "distorted": false})).unwrap());
    let places = |s: &Session| repeater(s, id).transforms(Some(&s.doc().unwrap().doc));
    let before = places(&s);
    assert!(before.len() > 1);
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&s.doc().unwrap().doc));
    s.execute("document.open", &json!({"name": "bar.vectorcraft", "dataBase64": data})).unwrap();
    let after = places(&s);
    assert_eq!(after.len(), before.len());
    let moved = after.iter().zip(&before).map(|(a, b)| (a.translation() - b.translation()).hypot()).fold(0.0, f64::max);
    assert!(moved < 0.01, "a copy moved by {moved} pt");
}

/// Art that takes the place of the boundary's type is filled by the area it covers, and nothing is once it is empty.
#[test]
fn a_group_in_place_of_the_boundary_text_is_filled() {
    let mut s = session();
    let (text, _) = letters_and_dot(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    let square = craft_geom::Rect::new(10.0, 10.0, 40.0, 40.0);
    for full in [true, false] {
        s.edit("Replace the boundary", |d, _| {
            let path = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(square), vectorcraft_doc::Appearance::default_art());
            let art = if full { vec![Arc::new(path)] } else { vec![] };
            *d.node_mut(text).unwrap() = Node::group(text, art);
            Ok(())
        })
        .unwrap();
        let spec = repeater(&s, id);
        let copies = spec.transforms(None).len();
        if full {
            assert!(close(filled(&s, id), square));
            assert!(copies > 1, "{copies}");
        } else {
            assert_eq!(copies, 0);
        }
    }
}

/// In a clipping path, Create Outlines turns a Repeater into the region it clips to, as it does another live object.
#[test]
fn outlining_the_boundary_text_in_a_clipping_path_replaces_its_repeater() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 90.0, 90.0);
    let (text, _) = letters_and_dot(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    select(&mut s, &[art, id]);
    let mask = id_of(&s.execute("object.group", &json!({})).unwrap());
    // Make Clipping Mask takes no Repeater, which a file can hold as a clipping path.
    s.edit("Clip by the Repeater", |d, _| {
        d.node_mut(mask).unwrap().set_clips(true);
        d.node_mut(id).unwrap().set_clipping_path(true);
        Ok(())
    })
    .unwrap();
    select(&mut s, &[text]);
    let reply = s.execute("type.createOutlines", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(id).is_none_or(|n| !matches!(n.kind, NodeKind::Repeat(_))), "the clip is no longer live");
    let group = doc.node(mask).unwrap();
    let region = group.children().unwrap()[group.clipping_path_index().unwrap()].id;
    assert_eq!(reply["ids"], json!([region.0]), "the region takes the Repeater's place as the clipping path");
}

#[test]
fn a_moved_repeater_moves_the_letters_it_fills() {
    let mut s = session();
    letters_and_dot(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    let before = filled(&s, id);
    s.execute("object.move", &json!({"dx": 7, "dy": 3})).unwrap();
    assert!(close(filled(&s, id), before + craft_geom::Vec2::new(7.0, 3.0)));
}

#[test]
fn an_image_is_filled_by_its_frame() {
    let mut s = session();
    let picture = image(&mut s);
    let dot = rect(&mut s, 0.0, 0.0, 4.0, 4.0);
    select(&mut s, &[picture, dot]);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    assert_eq!(source_ids(&s, id), [dot, picture]);
    let frame = s.doc().unwrap().doc.node(picture).unwrap().geometric_bounds().unwrap();
    assert!(close(filled(&s, id), frame));
    let RepeatKind::Repeater(grid) = repeater(&s, id).kind else { panic!("a Repeater") };
    assert!(grid.boundary_region.is_none(), "the frame is read from the image");
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 9);
}

#[test]
fn expand_clips_the_copies_to_the_letters_and_to_the_frame() {
    for with_text in [true, false] {
        let mut s = session();
        if with_text {
            letters_and_dot(&mut s);
        } else {
            let picture = image(&mut s);
            let dot = rect(&mut s, 0.0, 0.0, 4.0, 4.0);
            select(&mut s, &[picture, dot]);
        }
        let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
        let area = filled(&s, id);
        s.execute("object.repeat.expand", &json!({})).unwrap();
        let mut clips = vec![];
        for layer in &s.doc().unwrap().doc.layers {
            layer.walk(&mut |n| {
                if matches!(n.kind, NodeKind::Path { clipping: true, .. }) {
                    clips.push(n.geometric_bounds().unwrap());
                }
            });
        }
        assert_eq!(clips.len(), 1, "text: {with_text}");
        assert!(close(clips[0], area), "text: {with_text}");
    }
}

#[test]
fn outlining_the_boundary_text_keeps_the_copies() {
    let mut s = session();
    let (text, _) = letters_and_dot(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    let (before, copies) = (filled(&s, id), info(&mut s)["copies"].clone());
    select(&mut s, &[text]);
    let reply = s.execute("type.createOutlines", &json!({})).unwrap();
    assert_eq!(reply["ids"], json!([text.0]));
    assert_eq!(s.doc().unwrap().selection.objects, [text], "the outlines stay selected");
    assert!(matches!(repeater(&s, id).boundary().unwrap().kind, NodeKind::Path { .. }), "the type is a path of its letters now");
    assert!(close(filled(&s, id), before));
    select(&mut s, &[id]);
    assert_eq!(info(&mut s)["copies"], copies);
}

#[test]
fn outlining_the_boundary_text_keeps_the_paint_of_its_first_character() {
    for mixed in [false, true] {
        let mut s = session();
        let (text, _) = letters_and_dot(&mut s);
        s.execute("text.setStyle", &json!({"id": text.0, "fill": "#ff0000"})).unwrap();
        if mixed {
            s.execute("text.setStyle", &json!({"id": text.0, "start": 1, "end": 2, "fill": "#0000ff"})).unwrap();
        }
        s.execute(MAKE, &json!({})).unwrap();
        select(&mut s, &[text]);
        let reply = s.execute("type.createOutlines", &json!({})).unwrap();
        assert_eq!(reply.get("warning").is_some(), mixed, "{reply}");
        let outlines = s.doc().unwrap().doc.node(text).unwrap().appearance.fill_paint();
        let vectorcraft_doc::color::Paint::Solid { color, .. } = outlines else { panic!("a solid fill") };
        assert_eq!(color.to_rgba8(1.0), [255, 0, 0, 255]);
    }
}

/// A space before the letters has no outline, so its paint is neither used nor reported as left out.
#[test]
fn outlining_the_boundary_text_passes_over_the_paint_of_a_leading_space() {
    let mut s = session();
    let text = id_of(&s.execute("text.create", &json!({"x": 5, "y": 60, "text": " A", "size": 60, "font": "Inter"})).unwrap());
    s.execute("text.setStyle", &json!({"id": text.0, "start": 0, "end": 1, "fill": "#ff0000"})).unwrap();
    s.execute("text.setStyle", &json!({"id": text.0, "start": 1, "end": 2, "fill": "#0000ff"})).unwrap();
    let dot = rect(&mut s, 0.0, 0.0, 2.0, 2.0);
    s.execute(MAKE, &json!({"ids": [text.0, dot.0], "boundary": text.0})).unwrap();
    select(&mut s, &[text]);
    let reply = s.execute("type.createOutlines", &json!({})).unwrap();
    assert!(reply.get("warning").is_none(), "{reply}");
    let outlines = s.doc().unwrap().doc.node(text).unwrap().appearance.fill_paint();
    let vectorcraft_doc::color::Paint::Solid { color, .. } = outlines else { panic!("a solid fill") };
    assert_eq!(color.to_rgba8(1.0), [0, 0, 255, 255]);
}

#[test]
fn outlining_the_boundary_text_with_uniform_ruby_keeps_the_letters_without_warning() {
    let mut s = session();
    let (text, dot) = letters_and_dot(&mut s);
    s.execute("type.ruby", &json!({"id": text.0, "text": "hi", "start": 0, "end": 2})).unwrap();
    let id = id_of(&s.execute(MAKE, &json!({"ids": [text.0, dot.0], "boundary": text.0})).unwrap());
    let before = filled(&s, id);
    select(&mut s, &[text]);
    let reply = s.execute("type.createOutlines", &json!({})).unwrap();
    assert!(reply.get("warning").is_none(), "{reply}");
    assert!(close(filled(&s, id), before));
}

#[test]
fn outlining_the_boundary_text_warns_when_omitting_a_frame_or_object_fill() {
    use vectorcraft_doc::Appearance;
    use vectorcraft_doc::color::{Color, Paint};

    for frame in [true, false] {
        let mut s = session();
        let text = id_of(&s.execute("text.create", &json!({"x": 5, "y": 5, "text": "HI", "size": 36, "area": {"width": 80, "height": 80}})).unwrap());
        s.execute("text.setStyle", &json!({"id": text.0, "fill": "#ff0000"})).unwrap();
        s.edit("Paint the frame or object", |d, _| {
            let n = d.node_mut(text).unwrap();
            let paint = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
            if frame {
                let NodeKind::Text(t) = &mut n.kind else { panic!("area type") };
                t.type_path_paint = Some(Box::new(paint));
            } else {
                n.appearance.items = paint.items;
                n.appearance.set_contents_at(1);
            }
            Ok(())
        })
        .unwrap();
        let dot = rect(&mut s, 0.0, 0.0, 2.0, 2.0);
        select(&mut s, &[text, dot]);
        s.execute(MAKE, &json!({"boundary": text.0})).unwrap();
        select(&mut s, &[text]);
        let reply = s.execute("type.createOutlines", &json!({})).unwrap();
        assert!(reply.get("warning").is_some(), "{reply}");
        let outlines = s.doc().unwrap().doc.node(text).unwrap().appearance.fill_paint();
        let Paint::Solid { color, .. } = outlines else { panic!("a solid fill") };
        assert_eq!(color.to_rgba8(1.0), [255, 0, 0, 255]);
    }
}

#[test]
fn outlining_the_boundary_text_with_geometry_effects_requires_uniform_paint() {
    for mixed in [false, true] {
        let mut s = session();
        let (text, dot) = letters_and_dot(&mut s);
        s.execute("text.setStyle", &json!({"id": text.0, "fill": "#ff0000"})).unwrap();
        if mixed {
            s.execute("text.setStyle", &json!({"id": text.0, "start": 1, "end": 2, "fill": "#0000ff"})).unwrap();
        }
        s.execute("effect.apply", &json!({"ids": [text.0], "item": null, "effect": "distort.transform", "params": {"moveH": 5}})).unwrap();
        s.execute(MAKE, &json!({"ids": [text.0, dot.0], "boundary": text.0})).unwrap();
        select(&mut s, &[text]);
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute("type.createOutlines", &json!({}));
        if mixed {
            assert!(result.is_err());
            assert_eq!(s.doc().unwrap().doc, before);
        } else {
            let reply = result.unwrap();
            assert_eq!(reply["ids"], json!([text.0]));
            assert!(reply.get("warning").is_none(), "{reply}");
        }
    }
}

fn boundary_text_on_plane(s: &mut Session) -> (NodeId, NodeId) {
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let text = id_of(&s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HI", "size": 48})).unwrap());
    s.execute("perspective.attach", &json!({"ids": [text.0], "plane": "right"})).unwrap();
    let dot = rect(s, 0.0, 0.0, 2.0, 2.0);
    select(s, &[text, dot]);
    (text, dot)
}

#[test]
fn outlining_the_boundary_text_keeps_its_perspective_plane() {
    let mut s = Session::new();
    let (text, _) = boundary_text_on_plane(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({"boundary": text.0})).unwrap());
    let before = filled(&s, id);
    select(&mut s, &[text]);
    s.execute("type.createOutlines", &json!({})).unwrap();
    let spec = repeater(&s, id);
    let boundary = spec.boundary().unwrap();
    assert!(matches!(boundary.kind, NodeKind::Path { .. }));
    let attachment = boundary.extras().perspective.as_deref().unwrap();
    assert_eq!(attachment.plane, "right");
    assert!(attachment.projection.is_none(), "the letters are already projected");
    assert!(close(filled(&s, id), before));
}

#[test]
fn outlining_the_boundary_text_in_perspective_with_geometry_effects_is_refused() {
    let mut s = Session::new();
    let (text, dot) = boundary_text_on_plane(&mut s);
    s.execute("effect.apply", &json!({"ids": [text.0], "item": null, "effect": "distort.transform", "params": {"moveH": 5}})).unwrap();
    select(&mut s, &[text, dot]);
    s.execute(MAKE, &json!({"boundary": text.0})).unwrap();
    select(&mut s, &[text]);
    let before = s.doc().unwrap().doc.clone();
    assert!(before.node(text).unwrap().projection().is_some());
    assert!(s.execute("type.createOutlines", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn outlining_the_boundary_text_keeps_its_wrap_options() {
    let mut s = session();
    let (text, dot) = letters_and_dot(&mut s);
    s.execute("object.textWrap.make", &json!({"ids": [text.0], "offset": 3})).unwrap();
    select(&mut s, &[text, dot]);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    let wrap = repeater(&s, id).boundary().unwrap().extras().wrap.unwrap();
    select(&mut s, &[text]);
    s.execute("type.createOutlines", &json!({})).unwrap();
    let spec = repeater(&s, id);
    let boundary = spec.boundary().unwrap();
    assert!(matches!(boundary.kind, NodeKind::Path { .. }));
    assert_eq!(boundary.extras().wrap, Some(wrap));
}

#[test]
fn pasted_geometry_keeps_the_letters_of_the_target() {
    let mut s = session();
    letters_and_dot(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    let letters = filled(&s, id);
    let packet = s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
    assert!(packet["geometry"].get("boundaryRegion").is_none(), "copied geometry leaves out the letters");
    let mut turned = packet;
    turned["geometry"]["angle"] = json!(20);
    s.execute("object.repeater.geometry.paste", &json!({ "data": turned })).unwrap();
    assert!(close(filled(&s, id), letters));
}

#[test]
fn a_saved_repeater_keeps_the_letters_it_fills() {
    let mut s = session();
    letters_and_dot(&mut s);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    let doc = &s.doc().unwrap().doc;
    let read: Document = serde_json::from_value(serde_json::to_value(&**doc).unwrap()).unwrap();
    let (NodeKind::Repeat(was), NodeKind::Repeat(now)) = (&doc.node(id).unwrap().kind, &read.node(id).unwrap().kind) else { panic!("Repeats") };
    let copies = was.transforms(None).len();
    assert!(copies > 1);
    assert_eq!(now.transforms(None).len(), copies);
}

#[test]
fn the_create_mode_chooses_what_make_fills() {
    let mut s = session();
    let large = rect(&mut s, 0.0, 0.0, 80.0, 80.0);
    let small = rect(&mut s, 0.0, 0.0, 30.0, 30.0);
    let dot = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    for (mode, sources) in [("largest", [small, dot, large]), ("first", [large, dot, small])] {
        // The preference and the param choose alike, and the journal holds the preference's choice.
        for named in [false, true] {
            s.execute("prefs.set", &json!({"key": "repeaterCreateMode", "value": if named { "all" } else { mode }})).unwrap();
            select(&mut s, &[small, dot, large]);
            let start = s.journal.len();
            let id = id_of(&s.execute(MAKE, &if named { json!({ "createMode": mode }) } else { json!({}) }).unwrap());
            assert_eq!(source_ids(&s, id), sources, "{mode}");
            let (_, params) = s.journal.since(start).last().cloned().unwrap();
            assert_eq!(params["createMode"], json!(mode));
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
    // With `ids`, the first of them counts, not the object selected or painted first.
    select(&mut s, &[small, dot, large]);
    let id = id_of(&s.execute(MAKE, &json!({"ids": [dot.0, large.0, small.0], "createMode": "first"})).unwrap());
    assert_eq!(source_ids(&s, id), [large, small, dot]);
}

#[test]
fn create_from_all_repeats_every_object_without_a_boundary_shape() {
    let mut s = session();
    let left = rect(&mut s, 20.0, 20.0, 10.0, 10.0);
    let right = rect(&mut s, 40.0, 20.0, 10.0, 10.0);
    s.execute("prefs.set", &json!({"key": "repeaterCreateMode", "value": "all"})).unwrap();
    for ids in [vec![left, right], vec![left]] {
        select(&mut s, &ids);
        assert_eq!(can_make_repeater(&s), Ok(()));
        let id = id_of(&s.execute(MAKE, &json!({"angle": 30})).unwrap());
        let sources = source_ids(&s, id);
        assert_eq!(&sources[..ids.len()], &ids[..]);
        assert_eq!(sources.len(), ids.len() + 1, "a new boundary comes last");
        let spec = repeater(&s, id);
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("a Repeater") };
        assert!(!grid.clipped, "the copies are whole");
        assert_eq!(spec.transforms(None).len(), 9, "three cells across and down");
        let boundary = spec.boundary().unwrap();
        assert!(boundary.appearance.fill_paint().is_none() && boundary.appearance.stroke_paint().is_none());
        assert!(boundary.geometric_bounds().unwrap().center().distance(spec.source_bounds().unwrap().center()) < 1e-6);
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn make_refuses_a_create_mode_it_cannot_follow() {
    let mut s = session();
    let (boundary, art) = shapes(&mut s);
    select(&mut s, &[art]);
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    select(&mut s, &[group, boundary]);
    let before = s.doc().unwrap().doc.clone();
    for (params, reason) in [
        (json!({"createMode": "biggest"}), "createMode"),
        (json!({"createMode": "all", "boundary": boundary.0}), "createMode"),
        // The first object is a group.
        (json!({"createMode": "first"}), REPEATER_BOUNDARY_KINDS),
    ] {
        let error = s.execute(MAKE, &params).unwrap_err().to_string();
        assert!(error.contains(reason), "{params}: {error}");
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

/// A step saved before the Create Mode existed fills the path it filled then, whatever the preference is.
#[test]
fn a_saved_make_without_a_create_mode_fills_the_largest_path() {
    let mut s = session();
    let (text, dot) = letters_and_dot(&mut s);
    s.execute("prefs.set", &json!({"key": "repeaterCreateMode", "value": "first"})).unwrap();
    let id = id_of(&s.replay(MAKE, &json!({})).unwrap());
    assert_eq!(source_ids(&s, id), [text, dot]);
}

#[test]
fn make_passes_over_text_without_a_visible_character() {
    // Spaces, and zero-width spaces, which have no letters either.
    for blank in ["   ", "\u{200b}\u{200b}"] {
        let mut s = session();
        let area = json!({"x": 0, "y": 0, "text": blank, "size": 20, "font": "Inter", "area": {"width": 90, "height": 90}});
        let text = id_of(&s.execute("text.create", &area).unwrap());
        let path = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        let dot = rect(&mut s, 0.0, 0.0, 2.0, 2.0);
        select(&mut s, &[text, path, dot]);
        let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
        assert_eq!(source_ids(&s, id).last(), Some(&path), "{blank:?}");
    }
}

#[test]
fn make_fills_text_on_a_circle_with_a_smaller_path() {
    let mut s = session();
    let text = text_on_circle(&mut s);
    let small = rect(&mut s, 0.0, 40.0, 3.0, 3.0);
    select(&mut s, &[text, small]);
    let id = id_of(&s.execute(MAKE, &json!({})).unwrap());
    assert_eq!(source_ids(&s, id), [small, text]);
    // The path named as the boundary is filled with the text.
    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[text, small]);
    let id = id_of(&s.execute(MAKE, &json!({"boundary": small.0})).unwrap());
    assert_eq!(source_ids(&s, id), [text, small]);
}

#[test]
fn make_excludes_a_larger_guide_path_from_the_default_boundary() {
    let mut s = session();
    let guide = rect(&mut s, 0.0, 0.0, 90.0, 90.0);
    select(&mut s, &[guide]);
    assert_eq!(s.execute("view.guides.make", &json!({})).unwrap()["count"], json!(1));
    let boundary = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    let art = rect(&mut s, 15.0, 15.0, 20.0, 20.0);

    s.execute("object.repeater.make", &json!({"ids": [art.0, guide.0, boundary.0]})).unwrap();
    assert_eq!(info(&mut s)["boundary"], json!(boundary.0));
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
    let dense = json!({"extentW":0.0001,"extentH":0.0001,"spaceX":0,"spaceY":0,"clipped":false});
    let mut made = dense.clone();
    made["boundary"] = json!(boundary.0);
    let refused = |s: &mut Session, id: &str, params: &Value| {
        let error = s.execute(id, params).unwrap_err().to_string();
        assert!(error.contains("layout work limit"), "{id}: {error}");
    };
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    refused(&mut s, "object.repeater.make", &made);
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    s.execute("object.repeater.make", &json!({"boundary":boundary.0})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    refused(&mut s, "object.repeater.options", &dense);
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}

fn geometry_replay_session(doc: &Document) -> Session {
    let mut replay = session();
    replay
        .edit("Restore drawing", |drawing, _| {
            *drawing = doc.clone();
            Ok(())
        })
        .unwrap();
    replay
}

#[test]
fn style_geometry_clipboard_paste_records_replay_data() {
    let mut s = session();
    shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({"spaceX":19})).unwrap()).0;
    let mut packet = s.execute("object.repeater.geometry.copy", &json!({"id":id})).unwrap();
    s.execute("object.repeater.options", &json!({"spaceX":3})).unwrap();
    let drawing = s.doc().unwrap().doc.clone();
    s.execute("object.repeater.geometry.paste", &json!({"id":id})).unwrap();
    let (command, params) = s.journal.last().unwrap().clone();
    let mut replay = geometry_replay_session(&drawing);
    assert!(replay.execute(&command, &json!({"id":id})).unwrap_err().to_string().contains("copy Repeater geometry first"));
    replay.replay(&command, &params).unwrap();
    select(&mut replay, &[NodeId(id)]);
    assert_eq!(info(&mut replay)["spaceX"], 19.0);
    // Explicit packets win over the clipboard and retain extra fields verbatim.
    packet["geometry"]["spaceX"] = json!(7.0);
    packet["note"] = json!("explicit packet");
    s.execute(&command, &json!({"id":id,"data":packet})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["data"], packet);
    assert_eq!(info(&mut s)["spaceX"], 7.0);
    let before = s.doc().unwrap().doc.clone();
    let entries = s.journal.len();
    for data in [json!({"format":"bad"}), json!({"format":"vectorcraft.repeater.geometry","geometry":{}})] {
        assert!(s.execute(&command, &json!({"id":id,"data":data})).is_err());
    }
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.journal.len(), entries);
}

#[test]
fn a_failed_batch_or_script_keeps_the_geometry_copied_before_it() {
    let mut s = session();
    shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({"spaceX":19})).unwrap()).0;
    s.execute("object.repeater.geometry.copy", &json!({"id":id})).unwrap();
    s.execute("object.repeater.options", &json!({"spaceX":3})).unwrap();
    let pasted = |s: &mut Session| {
        s.execute("object.repeater.geometry.paste", &json!({"id":id})).unwrap();
        let space = info(s)["spaceX"].clone();
        s.execute("object.repeater.options", &json!({"spaceX":3})).unwrap();
        space
    };
    let steps = json!({"commands":[
        {"command":"object.repeater.geometry.copy","params":{"id":id}},
        {"command":"no.such.command","params":{}},
    ]});
    assert!(s.execute("command.batch", &steps).is_err());
    assert_eq!(pasted(&mut s), 19.0, "the failed batch");
    let copy = format!("vc.run('object.repeater.geometry.copy', {{id: {id}}});");
    let failing = json!({"name":"t.js","source":format!("{copy} throw new Error('stop');")});
    assert!(s.execute("script.run", &failing).is_err());
    assert_eq!(pasted(&mut s), 19.0, "the failed script");
    s.execute("script.run", &json!({"name":"t.js","source":copy})).unwrap();
    assert_eq!(pasted(&mut s), 3.0, "a script that ends keeps what it copied");
}

#[test]
fn a_failed_batch_or_script_keeps_the_geometry_presets_saved_before_it() {
    let mut s = session();
    shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({"spaceX":19})).unwrap()).0;
    let save = |name: &str| json!({"id":id,"name":name,"scope":"preset"});
    s.execute("object.repeater.geometry.save", &save("Wide")).unwrap();
    s.execute("object.repeater.options", &json!({"spaceX":3})).unwrap();
    let before = s.prefs.repeater_presets.clone();
    let step = |name: &str| json!({"command":"object.repeater.geometry.save","params":save(name)});
    // One step replaces a preset and the next adds one.
    let failing = json!({"commands":[step("Wide"), step("Narrow"), {"command":"no.such.command","params":{}}]});
    assert!(s.execute("command.batch", &failing).is_err());
    assert_eq!(s.prefs.repeater_presets, before, "the failed batch");
    let source = format!("vc.run('object.repeater.geometry.save', {}); throw new Error('stop');", save("Wide"));
    assert!(s.execute("script.run", &json!({"name":"t.js","source":source})).is_err());
    assert_eq!(s.prefs.repeater_presets, before, "the failed script");
    s.execute("command.batch", &json!({"commands":[step("Wide"), step("Narrow")]})).unwrap();
    assert_ne!(s.prefs.repeater_presets["Wide"], before["Wide"], "a batch that ends keeps what it saved");
    assert!(s.prefs.repeater_presets.contains_key("Narrow"));
}

#[test]
fn style_geometry_apply_records_resolved_style_and_preset() {
    for scope in ["style", "preset"] {
        let mut s = session();
        shapes(&mut s);
        let id = id_of(&s.execute("object.repeater.make", &json!({"spaceX":19})).unwrap()).0;
        s.execute("object.repeater.geometry.save", &json!({"id":id,"name":"Wide","scope":scope})).unwrap();
        s.execute("object.repeater.options", &json!({"spaceX":3})).unwrap();
        let drawing = s.doc().unwrap().doc.clone();
        s.execute("object.repeater.geometry.apply", &json!({"id":id,"name":"Wide","scope":scope})).unwrap();
        let (command, params) = s.journal.last().unwrap().clone();
        for conflicting in [false, true] {
            let mut replay = geometry_replay_session(&drawing);
            replay
                .edit("Clear styles", |doc, _| {
                    doc.repeater_styles.clear();
                    Ok(())
                })
                .unwrap();
            select(&mut replay, &[NodeId(id)]);
            if conflicting {
                replay.execute("object.repeater.geometry.save", &json!({"id":id,"name":"Wide","scope":scope})).unwrap();
            }
            replay.replay(&command, &params).unwrap();
            assert_eq!(info(&mut replay)["spaceX"], 19.0);
            let packet = params["data"].clone();
            assert_eq!(replay.execute(&command, &json!({"id":id,"data":packet})).unwrap()["changed"], false);
            assert_eq!(replay.journal.last().unwrap().1["data"], packet);
        }
        let before = s.doc().unwrap().doc.clone();
        let entries = s.journal.len();
        assert!(s.execute(&command, &json!({"id":id,"name":"Missing","scope":scope})).is_err());
        for data in [json!({"format":"bad"}), json!({"format":"vectorcraft.repeater.geometry","geometry":{}})] {
            assert!(s.execute(&command, &json!({"id":id,"data":data})).is_err());
        }
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.journal.len(), entries);
    }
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
    let doc = &s.doc().unwrap().doc;
    for id in [outer, inner] {
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("expected a Repeater at {id:?}") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("expected a Repeater grid at {id:?}") };
        assert_eq!(grid.content, 50.0, "{id:?}");
    }
}

#[test]
fn style_edits_keep_the_enclosing_repeater_valid() {
    let enclose = |s: &mut Session, inner: NodeId, options: Value| {
        let boundary = rect(s, 0.0, 0.0, 200.0, 200.0);
        let mut params = options;
        params["ids"] = json!([inner.0, boundary.0]);
        params["boundary"] = json!(boundary.0);
        s.execute("object.repeater.make", &params).unwrap();
    };
    let refused = |s: &mut Session, command: &str, params: &Value| {
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(s);
        assert!(s.execute(command, params).is_err(), "{command}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_steps(s), steps);
    };

    // Unclipped copies at no size leave the enclosing Grid nothing to fit in a cell.
    let mut s = session();
    shapes(&mut s);
    let params = json!({"extentW":100,"extentH":100,"spaceX":0,"spaceY":0,"fixedTileCount":true,"content":0});
    let inner = id_of(&s.execute("object.repeater.make", &params).unwrap());
    s.execute("object.repeater.options", &json!({"ids":[inner.0],"clipped":false})).unwrap();
    let packet = s.execute("object.repeater.geometry.copy", &json!({"id":inner.0})).unwrap();
    s.execute("object.repeater.geometry.save", &json!({"id":inner.0,"name":"Unclipped"})).unwrap();
    s.execute("object.repeater.options", &json!({"ids":[inner.0],"clipped":true})).unwrap();
    for (command, params) in [
        ("object.repeater.geometry.paste", json!({"id":inner.0,"data":packet})),
        ("object.repeater.geometry.apply", json!({"id":inner.0,"name":"Unclipped"})),
    ] {
        // The inner Repeater takes the geometry while no other Repeater holds it.
        assert_eq!(s.execute(command, &params).unwrap()["changed"], true, "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    enclose(&mut s, inner, json!({}));
    refused(&mut s, "object.repeater.geometry.paste", &json!({"id":inner.0,"data":packet}));
    refused(&mut s, "object.repeater.geometry.apply", &json!({"id":inner.0,"name":"Unclipped"}));

    // Without its large source the inner Repeater is so low that the waves one copy's height apart
    // pass the enclosing layout's work limit.
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let dash = rect(&mut s, 5.0, 5.0, 1.0, 0.05);
    let params = json!({"ids":[boundary.0,square.0,dash.0],"boundary":boundary.0,"geometry":"random","scatterOptions":{"count":1},"clipped":false});
    let inner = id_of(&s.execute("object.repeater.make", &params).unwrap());
    let remove = json!({"id":inner.0,"action":"remove","source":square.0});
    s.execute("object.repeater.editSources", &remove).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    enclose(&mut s, inner, json!({"geometry":"waves","pathOptions":{"gap":0,"spacing":10,"amplitude":2000,"frequency":1}}));
    refused(&mut s, "object.repeater.editSources", &remove);
}

#[test]
fn footer_targets_one_repeat() {
    for command in ["object.repeat.expand", "object.repeat.release"] {
        let mut s = session();
        let (boundary_a, source_a) = shapes(&mut s);
        let a = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
        let (boundary_b, source_b) = shapes(&mut s);
        let b = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
        select(&mut s, &[a, b]);
        let parent = s.doc().unwrap().doc.position(a).unwrap().0;
        let assert_art = |s: &Session, repeat, boundary, source| {
            let doc = &s.doc().unwrap().doc;
            if command == "object.repeat.expand" {
                assert!(matches!(&doc.node(repeat).unwrap().kind, NodeKind::Group { children, .. } if !children.is_empty()));
            } else {
                for id in [boundary, source] {
                    assert_eq!(doc.position(id).unwrap().0, parent);
                }
                assert!(doc.node(repeat).is_none());
            }
        };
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
        assert_art(&s, a, boundary_a, source_a);
        s.execute("edit.undo", &json!({})).unwrap();
        select(&mut s, &[a, b]);
        s.execute(command, &json!({})).unwrap();
        assert_art(&s, a, boundary_a, source_a);
        assert_art(&s, b, boundary_b, source_b);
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
fn style_source_edits_protect_locked_and_hidden_sources() {
    let mut s = session();
    let art = rect(&mut s, 150.0, 0.0, 10.0, 10.0);
    select(&mut s, &[art]);
    s.execute("symbol.new", &json!({"name":"Block"})).unwrap();
    let (_, source) = shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap()).0;
    s.execute("object.repeater.editSources", &json!({"id":id,"action":"add","symbol":"Block"})).unwrap();
    for hidden in [false, true] {
        s.edit("Protect source", |doc, _| {
            let node = doc.node_mut(source).unwrap();
            node.locked = !hidden;
            node.visible = !hidden;
            Ok(())
        })
        .unwrap();
        for action in ["remove", "replace", "move"] {
            let before = s.doc().unwrap().doc.clone();
            let steps = undo_steps(&s);
            assert!(
                s.execute("object.repeater.editSources", &json!({"id":id,"action":action,"source":source.0,"symbol":"Block","to":1})).is_err(),
                "{action}"
            );
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_steps(&s), steps);
        }
        s.execute("object.repeater.editSources", &json!({"id":id,"action":"add","symbol":"Block"})).unwrap();
    }
    s.edit("Unlock source", |doc, _| {
        let node = doc.node_mut(source).unwrap();
        node.locked = false;
        node.visible = true;
        Ok(())
    })
    .unwrap();
    s.execute("object.repeater.editSources", &json!({"id":id,"action":"remove","source":source.0})).unwrap();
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
    assert_eq!(copies.len(), 30, "all fractional rows must exist");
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

/// A Repeat made from the paths of a compound path, given by id, repeats the compound path whole. An
/// unknown id is an error that changes nothing.
#[test]
fn repeat_makers_take_the_compound_path_of_the_paths_given() {
    for command in ["object.repeat.radial", "object.repeat.grid", "object.repeat.mirror"] {
        for whole in [true, false] {
            let mut s = session();
            let (boundary, source) = shapes(&mut s);
            s.execute("object.compoundPath.make", &json!({})).unwrap();
            let compound = s.doc().unwrap().selection.objects[0];
            let before = s.doc().unwrap().doc.clone();
            let steps = undo_steps(&s);
            assert!(s.execute(command, &json!({"ids":[u64::MAX]})).is_err());
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_steps(&s), steps);
            let ids = if whole { vec![compound.0] } else { vec![source.0, boundary.0] };
            let id = id_of(&s.execute(command, &json!({ "ids": ids })).unwrap());
            assert_eq!(undo_steps(&s), steps + 1, "{command}");
            let doc = &s.doc().unwrap().doc;
            let NodeKind::Repeat(repeat) = &doc.node(id).unwrap().kind else { panic!("{command}: not a Repeat") };
            assert_eq!(repeat.source.len(), 1, "{command}");
            assert_eq!(repeat.source[0].as_ref(), before.node(compound).unwrap(), "{command}");
            assert!(doc.node(id).unwrap().geometric_bounds().is_some());
        }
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
fn object_expand_keeps_the_inner_repeaters_sampled_color() {
    let mut s = session();
    let source = rect(&mut s, 4.0, 4.0, 8.0, 8.0);
    let inner = rect(&mut s, 0.0, 0.0, 16.0, 16.0);
    let outer = rect(&mut s, 0.0, 0.0, 32.0, 32.0);
    s.execute("paint.setStroke", &json!({"ids":[source.0, inner.0, outer.0], "none":true})).unwrap();
    let mut art = source;
    for (boundary, size, color) in [(inner, 16, "#0000ff"), (outer, 32, "#ff0000")] {
        s.execute("paint.setFill", &json!({"ids":[boundary.0], "color":color})).unwrap();
        art = id_of(
            &s.execute(
                "object.repeater.make",
                &json!({
                    "ids":[art.0, boundary.0], "boundary":boundary.0, "colorizer":"backdropContent",
                    "extentW":size, "extentH":size, "spaceX":0, "spaceY":0, "fixedTileCount":true, "clipped":false
                }),
            )
            .unwrap(),
        );
    }
    let before = render(&s);
    let pixel = before.pixel(16, 16);
    assert!(pixel[2] > 220 && pixel[0] < 50 && pixel[3] > 235);
    s.execute("object.expand", &json!({"stroke":false,"fill":false})).unwrap();
    assert_eq!(render(&s).pixels, before.pixels);
    s.doc().unwrap().doc.node(art).unwrap().walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Repeat(_))));
}

fn check_sampled_symbol_grid_spacing(command: &str, shadow: bool) {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Symbol};

    let mut s = session();
    let source = rect(&mut s, 0.0, 0.0, 8.0, 8.0);
    s.edit("Place a narrow symbol", |d, _| {
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(-3.0, -8.0, 3.0, 8.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        d.symbols.push(Symbol { name: "Narrow".into(), art: Arc::new(art), dynamic: false });
        let symbol = d.node_mut(source).unwrap();
        symbol.kind = NodeKind::SymbolInstance { symbol: "Narrow".into(), xf: Affine::translate((20.0, 20.0)) };
        if shadow {
            symbol.appearance.effects.push(vectorcraft_doc::Effect {
                id: "stylize.dropShadow".into(),
                params: json!({"x":9,"y":9,"blur":0,"opacity":100,"mode":"normal","color":"#00ff00"}),
                visible: true,
            });
        }
        Ok(())
    })
    .unwrap();
    let grid = id_of(&s.execute("object.repeat.grid", &json!({"ids":[source.0],"rows":1,"cols":2,"hSpacing":3,"vSpacing":0})).unwrap());
    let boundary = rect(&mut s, 0.0, 0.0, 80.0, 60.0);
    s.execute("paint.setFill", &json!({"ids":[boundary.0],"color":"#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[boundary.0],"none":true})).unwrap();
    let outer = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "ids":[grid.0,boundary.0],"boundary":boundary.0,"extentW":80,"extentH":60,"spaceX":0,"spaceY":0,
                "fixedTileCount":true,"clipped":false,"colorizer":"backdropContent"
            }),
        )
        .unwrap(),
    );
    let before = render(&s);
    assert!(before.pixels.as_chunks::<4>().0.iter().any(|px| px[0] > 220 && px[1] < 40 && px[3] > 235));
    if shadow {
        assert!(before.pixels.as_chunks::<4>().0.iter().any(|px| px[1] > 220 && px[0] < 40 && px[3] > 235));
    }
    let params = if command == "object.expand" { json!({"stroke":false,"fill":false}) } else { json!({}) };
    s.execute(command, &params).unwrap();
    let after = render(&s);
    if shadow && command == "object.expand" {
        // Object Expand bakes the shadow into an image. Check both painted regions'
        // overlap while allowing the rasterized shadow's edges to change.
        let before_pixels = before.pixels.as_chunks::<4>().0;
        let after_pixels = after.pixels.as_chunks::<4>().0;
        for (channel, paint) in [(0, "sampled fill"), (1, "shadow")] {
            let matches = |pixel: &[u8; 4]| pixel[channel] > 220 && pixel[1 - channel] < 40 && pixel[3] > 235;
            let before_count = before_pixels.iter().filter(|px| matches(px)).count();
            let after_count = after_pixels.iter().filter(|px| matches(px)).count();
            let shared = before_pixels.iter().zip(after_pixels).filter(|(a, b)| matches(a) && matches(b)).count();
            assert!(before_count > 0 && shared * 5 >= before_count.max(after_count) * 4, "{paint} changed location on Object Expand");
        }
    } else {
        assert!(after.pixels == before.pixels, "{command} changed the nested grid's painted spacing");
    }

    let mut nested = None;
    s.doc().unwrap().doc.node(outer).unwrap().walk(&mut |n| {
        if matches!(n.kind, NodeKind::Repeat(_)) {
            nested = Some(n.id);
        }
    });
    if command == "object.repeat.expand" {
        let nested = nested.expect("the nested grid stays live");
        s.execute("object.repeat.expand", &json!({"ids":[nested.0]})).unwrap();
        assert!(render(&s).pixels == before.pixels, "expanding the remaining grid changed its spacing or sample");
    } else {
        assert!(nested.is_none(), "Object Expand expands the nested grid");
    }
}

#[test]
fn sampled_symbols_keep_nested_grid_spacing_on_repeat_expand() {
    check_sampled_symbol_grid_spacing("object.repeat.expand", false);
}

#[test]
fn sampled_symbols_keep_nested_grid_spacing_on_object_expand() {
    check_sampled_symbol_grid_spacing("object.expand", false);
}

#[test]
fn sampled_symbols_keep_instance_shadows_on_repeat_expand() {
    check_sampled_symbol_grid_spacing("object.repeat.expand", true);
}

#[test]
fn sampled_symbols_keep_instance_shadows_on_object_expand() {
    check_sampled_symbol_grid_spacing("object.expand", true);
}
#[test]
fn object_expand_does_not_look_up_generated_nested_repeats() {
    let mut s = session();
    let source = rect(&mut s, 4.0, 4.0, 8.0, 8.0);
    let inner = id_of(&s.execute("object.repeat.grid", &json!({"ids":[source.0],"rows":1,"cols":2,"hSpacing":0,"vSpacing":0})).unwrap());
    let middle = id_of(&s.execute("object.repeat.grid", &json!({"ids":[inner.0],"rows":1,"cols":2,"hSpacing":0,"vSpacing":0})).unwrap());
    let outer = id_of(&s.execute("object.repeat.grid", &json!({"ids":[middle.0],"rows":24,"cols":24,"hSpacing":0,"vSpacing":0})).unwrap());
    // Each placed middle Repeat creates another batch of IDs, after any cache rebuild for
    // the previous batch. A single outer generation could be covered by one rebuild.
    assert!(s.doc().unwrap().doc.node(outer).is_some(), "warm the lookup cache");
    let before = vectorcraft_doc::tree_walks();
    s.execute("object.expand", &json!({"stroke":false,"fill":false})).unwrap();
    let walks = vectorcraft_doc::tree_walks() - before;
    let doc = &s.doc().unwrap().doc;
    let mut paths = 0;
    doc.node(outer).unwrap().walk(&mut |node| {
        assert!(!matches!(node.kind, NodeKind::Repeat(_)));
        paths += usize::from(matches!(node.kind, NodeKind::Path { .. }));
    });
    assert_eq!(paths, 24 * 24 * 2 * 2);
    assert!(walks < 24, "expansion made {walks} lookup tree walks for hundreds of fresh copies");
}

#[test]
fn repeat_expand_keeps_placed_samples_over_stationary_tiles() {
    let mut s = session();
    s.edit("Add lower layer", |d, _| {
        d.add_layer(Some("Lower"));
        d.layers.rotate_right(1);
        Ok(())
    })
    .unwrap();
    let unrelated = rect(&mut s, 90.0, 90.0, 5.0, 5.0);
    let source = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let boundary = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let red = rect(&mut s, 120.0, 0.0, 10.0, 20.0);
    let blue = rect(&mut s, 130.0, 0.0, 10.0, 20.0);
    s.execute("paint.setStroke", &json!({"ids":[source.0, boundary.0, red.0, blue.0], "none":true})).unwrap();
    for (id, color) in [(red, "#ff0000"), (blue, "#0000ff")] {
        s.execute("paint.setFill", &json!({"ids":[id.0], "color":color})).unwrap();
    }
    s.execute("object.pattern.make", &json!({"ids":[red.0, blue.0], "name":"Stripe", "edit":false})).unwrap();
    s.execute("paint.setFill", &json!({"ids":[boundary.0], "swatch":"Stripe"})).unwrap();
    let repeat = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "ids":[source.0,boundary.0],"boundary":boundary.0,"colorizer":"backdropContent",
                "extentW":10,"extentH":10,"spaceX":0,"spaceY":0,"fixedTileCount":true,"clipped":false
            }),
        )
        .unwrap(),
    );
    let other_source = rect(&mut s, 70.0, 20.0, 10.0, 10.0);
    let other_boundary = rect(&mut s, 70.0, 20.0, 10.0, 10.0);
    s.execute("paint.setStroke", &json!({"ids":[other_source.0, other_boundary.0], "none":true})).unwrap();
    s.execute("paint.setFill", &json!({"ids":[other_boundary.0], "color":"#00ff00"})).unwrap();
    s.execute(
        "object.repeater.make",
        &json!({
            "ids":[other_source.0,other_boundary.0],"boundary":other_boundary.0,"colorizer":"backdropContent",
            "extentW":10,"extentH":10,"spaceX":0,"spaceY":0,"fixedTileCount":true,"clipped":false
        }),
    )
    .unwrap();
    s.execute("object.repeat.grid", &json!({"ids":[repeat.0],"rows":1,"cols":2,"hSpacing":0,"vSpacing":0})).unwrap();
    let before = render(&s);
    let p = before.pixel(15, 5);
    assert!(p[0] > 220 && p[2] < 50 && p[3] > 235, "{p:?}");
    s.execute("object.repeat.expand", &json!({})).unwrap();
    assert_eq!(render(&s).pixels, before.pixels);
    s.execute("text.rescanFonts", &json!({})).unwrap();
    assert_eq!(render(&s).pixel(15, 5), p, "a font scan preserves the placed stripe sample");
    s.execute("edit.clear", &json!({"ids":[unrelated.0]})).unwrap();
    let after_removal = render(&s).pixel(15, 5);
    s.execute("edit.undo", &json!({})).unwrap();
    s.edit("Remove lower layer", |d, _| {
        d.layers.remove(0);
        Ok(())
    })
    .unwrap();
    let after_layer_removal = render(&s).pixel(15, 5);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"ids":[other_boundary.0], "color":"#0000ff"})).unwrap();
    let after = render(&s);
    assert_ne!(after.pixel(75, 25), before.pixel(75, 25), "the edited Repeater should resample");
    assert_eq!(
        [after_removal, after_layer_removal, after.pixel(15, 5)],
        [p; 3],
        "an unrelated deletion or sample change must preserve the placed color"
    );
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

#[test]
fn review_compound_boundary_keeps_its_last_member() {
    let mut s = session();
    let (a, b) = shapes(&mut s);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let compound = s.doc().unwrap().selection.objects[0];
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let repeater = id_of(&s.execute("object.repeater.make", &json!({"ids":[art.0, compound.0],"boundary":compound.0})).unwrap());
    s.execute("edit.clear", &json!({"ids":[b.0],"keepEmpty":true})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    for keep in [true, false] {
        assert!(s.execute("edit.clear", &json!({"ids":[a.0],"keepEmpty":keep})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
    }
    let mut moved = (*before).clone();
    assert!(moved.remove(a).is_err());
    assert!(moved.move_node(a, Some(moved.layers[0].id), 0).is_err());
    assert_eq!(moved, *before);
    moved.move_node(a, Some(compound), 0).unwrap();
    let path = moved.node(a).unwrap().clone();
    moved.insert_beside(vec![(a, vec![path])], true).unwrap();
    assert_eq!(moved, *before);
    s.execute("object.repeat.release", &json!({"ids":[repeater.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids":[a.0],"keepEmpty":true})).unwrap();
    assert!(s.doc().unwrap().doc.node(compound).unwrap().children().unwrap().is_empty());
}

#[test]
fn review_pathfinder_refuses_partial_nonzero_boundary_edits() {
    let mut s = session();
    let outer = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let hole = rect(&mut s, 30.0, 30.0, 40.0, 40.0);
    select(&mut s, &[outer, hole]);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let boundary = s.doc().unwrap().selection.objects[0];
    s.edit("Set boundary winding", |doc, _| {
        let node = doc.node_mut(boundary).unwrap();
        let NodeKind::Compound { children, rule } = &mut node.kind else { panic!("compound boundary") };
        *rule = craft_geom::FillRule::NonZero;
        let outer = children[0].path_data().unwrap().subpaths[0].clone();
        let NodeKind::Path { path, .. } = &mut Arc::make_mut(&mut children[1]).kind else { panic!("hole path") };
        let contains = |hole: &craft_geom::SubPath, point| {
            let ring = craft_geom::PathData::new(vec![outer.clone(), hole.clone()]);
            craft_geom::hit::fill_contains(&ring.to_bezpath(), *rule, point)
        };
        let center = craft_geom::Point::new(50.0, 50.0);
        if contains(&path.subpaths[0], center) {
            path.subpaths[0].reverse();
        }
        assert!(!contains(&path.subpaths[0], center));
        assert!(contains(&path.subpaths[0], craft_geom::Point::new(10.0, 10.0)));
        Ok(())
    })
    .unwrap();
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    s.execute("object.repeater.make", &json!({"ids":[art.0, boundary.0],"boundary":boundary.0})).unwrap();
    let above = rect(&mut s, 45.0, 45.0, 10.0, 10.0);
    for ids in [vec![hole, above], vec![hole]] {
        select(&mut s, &ids);
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        assert!(s.execute("object.pathfinder.unite", &json!({})).is_err(), "partial Pathfinder must preserve the hole");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_steps(&s), steps);
    }
    let other = rect(&mut s, 50.0, 50.0, 10.0, 10.0);
    select(&mut s, &[above, other]);
    assert!(s.execute("object.pathfinder.unite", &json!({})).is_ok());
    assert!(s.doc().unwrap().doc.node(hole).is_some());
}

#[test]
fn mixed_pathfinder_selection_keeps_even_odd_boundary_members() {
    let mut s = session();
    let frame = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let member = rect(&mut s, 30.0, 30.0, 40.0, 40.0);
    select(&mut s, &[frame, member]);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let boundary = s.doc().unwrap().selection.objects[0];
    s.edit("Use even-odd fill", |doc, _| {
        let NodeKind::Compound { rule, .. } = &mut doc.node_mut(boundary).unwrap().kind else { panic!("compound") };
        *rule = craft_geom::FillRule::EvenOdd;
        Ok(())
    })
    .unwrap();
    let source = rect(&mut s, 110.0, 0.0, 10.0, 10.0);
    s.execute("object.repeater.make", &json!({"ids":[source.0, boundary.0], "boundary":boundary.0})).unwrap();
    let outside = rect(&mut s, 45.0, 45.0, 10.0, 10.0);
    select(&mut s, &[member, outside]);
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.pathfinder.unite", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    select(&mut s, &[frame, member]);
    assert!(s.execute("object.pathfinder.unite", &json!({})).is_ok());
}

#[test]
fn pathfinder_unite_uses_the_repeater_boundary_fill_rule() {
    use craft_geom::{FillRule, PathData, Point, SubPath, hit::fill_contains};

    let mut s = session();
    let star = rect(&mut s, 10.0, 10.0, 80.0, 80.0);
    let other = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    select(&mut s, &[star, other]);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let boundary = s.doc().unwrap().selection.objects[0];
    let center = Point::new(50.0, 50.0);
    s.edit("Set boundary fill rules", |doc, _| {
        let NodeKind::Compound { rule, .. } = &mut doc.node_mut(boundary).unwrap().kind else { panic!("expected a compound") };
        *rule = FillRule::EvenOdd;
        let NodeKind::Path { path, rule, live, .. } = &mut doc.node_mut(star).unwrap().kind else { panic!("expected a path") };
        let points = [(50.0, 10.0), (74.0, 82.0), (12.0, 38.0), (88.0, 38.0), (26.0, 82.0)].map(|(x, y)| Point::new(x, y));
        *path = PathData::single(SubPath::polyline(&points, true));
        *rule = FillRule::NonZero;
        *live = None;
        assert!(fill_contains(&path.to_bezpath(), *rule, center));
        assert!(!fill_contains(&path.to_bezpath(), FillRule::EvenOdd, center));
        Ok(())
    })
    .unwrap();
    let source = rect(&mut s, 110.0, 0.0, 10.0, 10.0);
    s.execute("object.repeater.make", &json!({"ids":[source.0, boundary.0], "boundary":boundary.0})).unwrap();

    select(&mut s, &[star, other]);
    s.execute("object.pathfinder.unite", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let [member] = doc.node(boundary).unwrap().children().unwrap().as_slice() else { panic!("expected one boundary member") };
    let result = member.path_data().unwrap().to_bezpath();
    assert!(!fill_contains(&result, FillRule::EvenOdd, center), "Unite must preserve the hole at the center of the star");
    assert!(fill_contains(&result, FillRule::EvenOdd, Point::new(50.0, 20.0)), "the star's tip must remain filled");
}

#[test]
fn wrapping_into_a_compound_boundary_can_read_a_root_layer() {
    let mut s = session();
    let frame = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let member = rect(&mut s, 30.0, 30.0, 40.0, 40.0);
    select(&mut s, &[frame, member]);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let boundary = s.doc().unwrap().selection.objects[0];
    let source = rect(&mut s, 110.0, 0.0, 10.0, 10.0);
    s.execute("object.repeater.make", &json!({"ids":[source.0, boundary.0], "boundary":boundary.0})).unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    doc.remove(member).unwrap();
    let layer = doc.add_layer(Some("Input"));
    let before = doc.clone();
    assert!(doc.wrap(&[layer, frame], |kids| Node::group(layer, kids)).is_err());
    assert_eq!(doc, before);
    assert_eq!(
        doc.wrap(&[layer, frame], |kids| {
            assert_eq!(kids[0].id, layer);
            (*kids[1]).clone()
        })
        .unwrap(),
        frame
    );
    assert_eq!(doc.parent_of(frame), Some(boundary));
    assert!(doc.node(layer).is_none());
}

#[test]
fn review_pathfinder_replaces_all_members_of_a_compound_boundary() {
    for (x, y) in [(0.0, 0.0), (125.0, 25.0)] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let b = rect(&mut s, x, y, 10.0, 10.0);
        select(&mut s, &[a, b]);
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        let compound = s.doc().unwrap().selection.objects[0];
        s.edit("Set boundary winding", |doc, _| {
            let NodeKind::Compound { rule, .. } = &mut doc.node_mut(compound).unwrap().kind else { panic!("compound") };
            *rule = craft_geom::FillRule::NonZero;
            Ok(())
        })
        .unwrap();
        let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
        s.execute("object.repeater.make", &json!({"ids":[art.0, compound.0],"boundary":compound.0})).unwrap();

        let mut doc = (*s.doc().unwrap().doc).clone();
        let before = doc.clone();
        assert!(doc.wrap(&[a, b], |children| Node::group(NodeId(999), children)).is_err());
        assert_eq!(doc, before);
        assert!(doc.wrap(&[a, b, art], |_| before.node(a).unwrap().clone()).is_err());
        assert_eq!(doc, before, "a path inserted into a different container cannot keep the boundary");

        select(&mut s, &[a, b]);
        s.execute("object.pathfinder.unite", &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let members = doc.node(compound).unwrap().children().unwrap();
        let [member] = members.as_slice() else { panic!("Unite must leave one member") };
        let path = member.path_data().unwrap();
        assert_eq!(path.bounds(), before.node(compound).unwrap().geometric_bounds());
        if x > 100.0 {
            assert_eq!(path.subpaths.len(), 2, "the replacement keeps both disjoint contours");
        }
    }
}

#[test]
fn repeat_makers_wrap_explicit_or_multiple_repeater_targets() {
    for command in ["object.repeat.radial", "object.repeat.grid", "object.repeat.mirror"] {
        let mut s = session();
        shapes(&mut s);
        let first = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
        let before = s.doc().unwrap().doc.clone();
        assert!(s.execute(command, &json!({})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);

        let wrapped = id_of(&s.execute(command, &json!({"ids":[first.0]})).unwrap());
        assert_eq!(s.doc().unwrap().doc.parent_of(first), Some(wrapped));
        s.execute("edit.undo", &json!({})).unwrap();

        shapes(&mut s);
        let second = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
        select(&mut s, &[first, second]);
        let wrapped = id_of(&s.execute(command, &json!({})).unwrap());
        assert_eq!(s.doc().unwrap().doc.parent_of(first), Some(wrapped));
        assert_eq!(s.doc().unwrap().doc.parent_of(second), Some(wrapped));
    }
}

#[test]
fn review_inline_bounds_follow_refreshed_backdrop() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::repeater::BackdropMode;
    use vectorcraft_doc::{Appearance, RepeatKind, RepeatSpec, Symbol};
    let mut s = session();
    s.edit("Inline symbol", |d, _| {
        let square = |id, r| Arc::new(Node::path(id, shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let mut r =
            RepeatSpec::repeater(vec![square(d.alloc_id(), Rect::new(0.0, 0.0, 10.0, 10.0))], square(d.alloc_id(), Rect::new(0.0, 0.0, 100.0, 20.0)));
        let RepeatKind::Repeater(g) = &mut r.kind else { panic!("grid") };
        g.clipped = false;
        g.extent_w = 30.0;
        g.extent_h = 20.0;
        g.fixed_tile_count = true;
        g.backdrop.scaling = BackdropMode::BackdropContent;
        let art = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(r)));
        d.symbols.push(Symbol { name: "Inline".into(), dynamic: false, art });
        Ok(())
    })
    .unwrap();
    let text = id_of(&s.execute("text.create", &json!({"x":0,"y":30,"text":"one two three","size":12,"area":{"width":100,"height":60}})).unwrap());
    s.execute("text.insertInline", &json!({"id":text.0,"at":0,"symbol":"Inline"})).unwrap();
    let area = id_of(&s.execute("text.create", &json!({"x":0,"y":30,"text":"word ".repeat(12),"size":12,"area":{"width":100,"height":60}})).unwrap());
    let source = id_of(&s.execute("text.create", &json!({"x":0,"y":38,"text":"X","size":12})).unwrap());
    s.execute("text.insertInline", &json!({"id":source.0,"at":0,"symbol":"Inline"})).unwrap();
    s.execute("object.textWrap.make", &json!({"ids":[source.0],"offset":0})).unwrap();
    s.edit("Store the text wrap stack in a symbol", |d, _| {
        let area = d.remove(area)?;
        let source = d.remove(source)?;
        let art = Arc::new(Node::group(d.alloc_id(), vec![area, source]));
        d.symbols.push(Symbol { name: "Stored Wrap".into(), dynamic: false, art });
        Ok(())
    })
    .unwrap();
    let stored_wrap = |d: &vectorcraft_doc::Document| {
        let stored = &d.symbols.iter().find(|symbol| symbol.name == "Stored Wrap").unwrap().art;
        let NodeKind::Text(text) = &stored.children().unwrap()[0].kind else { panic!("stored area text") };
        text.wrap.clone()
    };
    let before_wrap = stored_wrap(&s.doc().unwrap().doc);
    assert!(!before_wrap.is_empty(), "the inline point text wraps the stored area text");
    let measure = |d: &vectorcraft_doc::Document| {
        let NodeKind::Text(t) = &d.node(text).unwrap().kind else { panic!("text") };
        (t.runs.iter().find_map(|r| r.inline.as_ref()).unwrap().bounds, t.cached_bounds)
    };
    let before = measure(&s.doc().unwrap().doc);
    s.edit("Boundary color", |d, _| {
        let NodeKind::Repeat(r) = &mut Arc::make_mut(&mut d.symbols[0].art).kind else { panic!("repeat") };
        Arc::make_mut(r.source.last_mut().unwrap()).appearance.set_fill(Paint::solid(Color::WHITE));
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    let after = measure(d);
    let after_wrap = stored_wrap(d);
    assert_eq!(after_wrap.len(), before_wrap.len());
    assert_ne!(after_wrap, before_wrap, "the stored wrap follows the changed inline outline");
    let mut resolved = (**d).clone();
    resolved.resolve_inline_art();
    assert_eq!(after.0, measure(&resolved).0);
    assert_ne!(before.0, after.0);
    assert_ne!(before.1, after.1);
    let NodeKind::Text(t) = &d.node(text).unwrap().kind else { panic!("text") };
    let (layout, _) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), t);
    assert_eq!(after.1, Some(layout.bounds));

    let sample = |d: &vectorcraft_doc::Document| {
        let NodeKind::Repeat(repeat) = &d.symbols[0].art.kind else { panic!("inline repeat") };
        let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("inline grid") };
        grid.backdrop.sample.clone()
    };
    let before_scale = sample(d);
    s.edit("Scale sampled copies without changing the boundary", |doc, _| {
        let NodeKind::Repeat(repeat) = &mut Arc::make_mut(&mut doc.symbols[0].art).kind else { panic!("inline repeat") };
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("inline grid") };
        grid.backdrop.scale_min = 200.0;
        grid.backdrop.scale_max = 200.0;
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(sample(d), before_scale, "the background sample never changes during a scale-only edit");
    assert_ne!(measure(d).0, after.0, "the inline asset follows the repeated art's new size");
    assert_ne!(stored_wrap(d), after_wrap, "the same stored wrap follows the new inline size");
}

fn text_under_a_pattern_scaled_repeater() -> (Session, NodeId, NodeId) {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{Appearance, PatternDef};

    let mut s = session();
    let text = id_of(&s.execute("text.create", &json!({"x":0,"y":0,"text":"word ".repeat(40),"size":12,"area":{"width":100,"height":100}})).unwrap());
    let art = rect(&mut s, 20.0, 20.0, 10.0, 10.0);
    let boundary = rect(&mut s, 0.0, 0.0, 70.0, 60.0);
    s.edit("Pattern boundary", |d, _| {
        let tile = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
        );
        d.patterns.push(PatternDef::new("Tone", vec![Arc::new(tile)]));
        d.node_mut(boundary).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tone"));
        Ok(())
    })
    .unwrap();
    let repeater = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "ids":[art.0,boundary.0], "boundary":boundary.0, "scaling":"backdropContent", "clipped":false,
                "extentW":70,"extentH":60,"spaceX":0,"spaceY":0,"fixedTileCount":true
            }),
        )
        .unwrap(),
    );
    s.execute("object.textWrap.make", &json!({"ids":[repeater.0]})).unwrap();
    (s, text, repeater)
}

fn wrap_of(text: &Node) -> Vec<vectorcraft_doc::text::WrapShape> {
    let NodeKind::Text(t) = &text.kind else { panic!("area text") };
    t.wrap.clone()
}

#[test]
fn stored_symbols_and_masks_wrap_around_refreshed_repeaters() {
    for mask in [false, true] {
        let (mut s, text, repeat) = text_under_a_pattern_scaled_repeater();
        let owner = rect(&mut s, 120.0, 20.0, 20.0, 20.0);
        s.edit("Store artwork with Text Wrap", |d, _| {
            let area = d.remove(text)?;
            let wrap = d.remove(repeat)?;
            let art = Node::group(d.alloc_id(), vec![area, wrap]);
            if mask {
                d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            } else {
                d.symbols.push(vectorcraft_doc::Symbol { name: "Wrap".into(), dynamic: false, art: Arc::new(art) });
            }
            Ok(())
        })
        .unwrap();
        let shapes = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            let art = if mask { &d.node(owner).unwrap().extras().mask.as_ref().unwrap().art } else { &d.symbols[0].art };
            wrap_of(&art.children().unwrap()[0])
        };
        let before = shapes(&s);
        assert!(!before.is_empty());
        darken_backdrop_pattern(&mut s);
        assert_ne!(shapes(&s), before, "stored wrap must follow the sampled bounds");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(shapes(&s), before);
    }
}

#[test]
fn stored_pattern_wrap_retains_shapes_from_other_tile_roots() {
    use vectorcraft_doc::{PatternDef, TextWrap};

    for grouped in [true, false] {
        let (mut s, text, repeat) = text_under_a_pattern_scaled_repeater();
        let upper = rect(&mut s, 10.0, 10.0, 15.0, 15.0);
        s.edit("Wrap around a separate tile object", |d, _| {
            d.node_mut(upper).unwrap().extras_mut().wrap = Some(TextWrap::default());
            Ok(())
        })
        .unwrap();
        let original = wrap_of(s.doc().unwrap().doc.node(text).unwrap());
        assert_eq!(original.len(), 2, "the repeater and the upper object both contribute a wrap outline");
        s.edit("Store the multi-object tile", |d, _| {
            let mut roots = vec![d.remove(text)?, d.remove(repeat)?];
            if grouped {
                roots = vec![Arc::new(Node::group(d.alloc_id(), roots))];
            }
            roots.push(d.remove(upper)?);
            d.patterns.push(PatternDef::new("Wrapped Tile", roots));
            Ok(())
        })
        .unwrap();
        darken_backdrop_pattern(&mut s);
        let doc = &s.doc().unwrap().doc;
        let roots = &doc.pattern("Wrapped Tile").unwrap().art;
        let text = if grouped { &roots[0].children().unwrap()[0] } else { &roots[0] };
        let after = wrap_of(text);
        assert_eq!(after.len(), original.len(), "a changed repeater must keep wrap outlines from its tile siblings");
        assert_ne!(after[0], original[0], "the repeater's outline follows its sampled bounds");
        assert_eq!(after[1], original[1], "the top object's outline stays in the wrap stack");
    }
}

#[test]
fn backdrop_refresh_skips_layers_already_wrapped() {
    use craft_geom::{PathData, Rect, shapes};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{Appearance, TextWrap};

    let (mut s, text, _) = text_under_a_pattern_scaled_repeater();
    let light_wrap = wrap_of(s.doc().unwrap().doc.node(text).unwrap());
    // Install a separate wrap stack that fits once within the edit's budget.
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let source = d.node(text).unwrap().clone();
    let mut area = d.reid(&source);
    if let NodeKind::Text(t) = &mut area.kind {
        t.runs.clear();
        t.wrap.clear();
    }
    let frame = area.id;
    let mut frames: Vec<_> = (0..210).map(|_| Arc::new(d.reid(&area))).collect();
    frames.push(Arc::new(area));
    let layer = d.add_layer(Some("Complex Wrap"));
    let outline = shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0));
    let mut obstacle = Node::path(d.alloc_id(), PathData::new(vec![outline.subpaths[0].clone(); 1000]), Appearance::default_art());
    let obstacle_id = obstacle.id;
    obstacle.extras_mut().wrap = Some(TextWrap::default());
    frames.push(Arc::new(obstacle));
    let group = Node::group(d.alloc_id(), frames);
    d.insert(Some(layer), usize::MAX, group).unwrap();

    let steps = undo_steps(&s);
    s.edit("Change both wrap layers", |d, _| {
        d.node_mut(obstacle_id).unwrap().extras_mut().wrap = Some(TextWrap { offset: 12.0, invert: false });
        Arc::make_mut(&mut d.patterns[0].art[0]).appearance.set_fill(Paint::solid(Color::BLACK));
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    let complex_wrap = wrap_of(d.node(frame).unwrap());
    assert_eq!(complex_wrap.len(), 1);
    assert_eq!(complex_wrap[0].wrap.offset, 12.0);
    assert_ne!(wrap_of(d.node(text).unwrap()), light_wrap, "the sampled layer still reflows");
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn backdrop_refresh_refuses_excessive_wrap_copying_atomically() {
    use craft_geom::{PathData, Rect, shapes};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{Appearance, OpacityMask, PatternDef, Symbol, TextWrap};

    for kind in ["symbol", "mask", "pattern", "layer", "edited layer"] {
        let (mut s, text, repeat) = text_under_a_pattern_scaled_repeater();
        let owner = rect(&mut s, 120.0, 20.0, 20.0, 20.0);
        // Install a document fixture directly so setup does not reflow the expensive artwork.
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut area = d.remove(text).unwrap();
        if let NodeKind::Text(t) = &mut Arc::make_mut(&mut area).kind {
            t.runs.clear();
            t.wrap.clear();
        }
        let mut frames: Vec<_> = (0..401).map(|_| Arc::new(d.reid(&area))).collect();
        let mut outline = shapes::rectangle(Rect::new(300.0, 300.0, 310.0, 310.0));
        let subpath = outline.subpaths.pop().unwrap();
        let mut wrap = Node::path(d.alloc_id(), PathData::new(vec![subpath; 1000]), Appearance::default_art());
        wrap.extras_mut().wrap = Some(TextWrap::default());
        frames.push(Arc::new(wrap));
        let repeater = d.remove(repeat).unwrap();
        let NodeKind::Repeat(spec) = &repeater.kind else { panic!("expected a Repeater") };
        let boundary = spec.boundary().unwrap().id;
        frames.push(repeater);
        let art = Node::group(d.alloc_id(), frames);
        match kind {
            "symbol" => d.symbols.push(Symbol { name: "Complex Wrap".into(), dynamic: false, art: Arc::new(art) }),
            "mask" => d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true))),
            "pattern" => {
                let NodeKind::Group { children, .. } = art.kind else { panic!("expected tile roots") };
                d.patterns.push(PatternDef::new("Complex Wrap", children));
            }
            _ => {
                d.insert(d.default_layer(), usize::MAX, art).unwrap();
            }
        }
        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let steps = undo_steps(&s);
        let result = s.edit("Change wrap layer or pattern", |d, sel| {
            if kind == "edited layer" {
                // This changes the layer but leaves the sampled pixels unchanged. Only
                // the first wrap pass can object to the amount of work.
                d.node_mut(boundary).unwrap().name = Some("Renamed boundary".into());
            } else {
                Arc::make_mut(&mut d.patterns[0].art[0]).appearance.set_fill(Paint::solid(Color::BLACK));
            }
            sel.set([owner]);
            Ok(())
        });
        assert!(result.unwrap_err().to_string().contains("exceeds the wrap work limit"), "{kind}");
        assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before), "{kind}");
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_steps(&s), steps);
    }
}

fn darken_backdrop_pattern(s: &mut Session) {
    use vectorcraft_doc::color::{Color, Paint};
    s.edit("Darken pattern", |d, _| {
        Arc::make_mut(&mut d.patterns[0].art[0]).appearance.set_fill(Paint::solid(Color::BLACK));
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_connector_follows_a_symbols_resampled_repeater_in_the_same_edit() {
    let (mut s, _, repeater) = text_under_a_pattern_scaled_repeater();
    let instance = s
        .edit("Place sampled symbol", |d, _| {
            let art = d.remove(repeater)?;
            let symbol = String::from("Sampled");
            d.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), dynamic: false, art });
            let node = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
            Ok(d.insert(d.default_layer(), usize::MAX, node)?)
        })
        .unwrap();
    let connector = id_of(&s.execute("connector.create", &json!({"start":{"object":instance.0,"port":"right"},"end":[95.0,80.0]})).unwrap());
    let point_at_port = |s: &mut Session| {
        let bounds = s.doc().unwrap().doc.bounds_of(&[instance], false).unwrap();
        let endpoint = s.execute("connector.get", &json!({"id":connector.0})).unwrap()["points"][0].clone();
        assert_eq!(endpoint, json!([bounds.x1, bounds.center().y]));
        bounds.x1
    };
    let original = point_at_port(&mut s);
    let undo = undo_steps(&s);
    darken_backdrop_pattern(&mut s);
    assert!(point_at_port(&mut s) > original, "darker cells enlarged the symbol");
    assert_eq!(undo_steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(point_at_port(&mut s), original);
}

#[test]
fn symbol_edit_writes_resampled_connector_route_in_definition_space() {
    use vectorcraft_doc::Symbol;

    let (mut s, _, repeater) = text_under_a_pattern_scaled_repeater();
    let nested = s
        .edit("Place nested symbol", |doc, _| {
            let art = doc.remove(repeater)?;
            doc.symbols.push(Symbol { name: "Nested Repeat".into(), dynamic: false, art });
            let node = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Nested Repeat".into(), xf: Affine::IDENTITY });
            Ok(doc.insert(doc.default_layer(), usize::MAX, node)?)
        })
        .unwrap();
    let wire = id_of(&s.execute("connector.create", &json!({"start":{"object":nested.0,"port":"right"},"end":[95.0,80.0]})).unwrap());
    let xf = Affine::translate((18.0, 7.0)) * Affine::rotate(0.2);
    let outer = s
        .edit("Store the connector and its target together", |doc, _| {
            let children = vec![doc.remove(nested)?, doc.remove(wire)?];
            let art = Arc::new(Node::group(doc.alloc_id(), children));
            doc.symbols.push(Symbol { name: "Wired Repeat".into(), dynamic: false, art });
            let node = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Wired Repeat".into(), xf });
            Ok(doc.insert(doc.default_layer(), usize::MAX, node)?)
        })
        .unwrap();
    s.execute("symbol.edit", &json!({"id":outer.0})).unwrap();

    let start = |node: &Node| node.path_data().unwrap().subpaths[0].anchors[0].p;
    let endpoints = |session: &Session| {
        let doc = &session.doc().unwrap().doc;
        let stored = doc.symbols.iter().find(|sym| sym.name == "Wired Repeat").unwrap();
        let layer = doc.node(doc.symbol_edit.as_ref().unwrap().layer).unwrap();
        (start(&stored.art.children().unwrap()[1]), start(&layer.children().unwrap()[1]))
    };
    let (old, _) = endpoints(&s);
    darken_backdrop_pattern(&mut s);
    let (stored, edited) = endpoints(&s);
    assert_ne!(old, stored, "the stored connector must follow the larger symbol");
    assert!((xf * stored).distance(edited) < 1e-8, "the stored route uses definition coordinates");
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let placed = doc.place_symbol_art("Wired Repeat", &doc.symbols[1].art, xf).unwrap();
    let children = placed.children().unwrap();
    assert!(start(&children[1]).distance(edited) < 1e-8);
    assert_eq!(children[1].extras().connector.unwrap().start.unwrap().object, children[0].id);
}

#[test]
fn opening_rotated_symbol_edit_keeps_the_definition_and_history() {
    use vectorcraft_doc::repeater::BackdropSample;
    use vectorcraft_doc::{RepeatKind, Symbol};

    let (mut s, _, repeater) = text_under_a_pattern_scaled_repeater();
    darken_backdrop_pattern(&mut s);
    let xf = Affine::translate((40.0, 10.0)) * Affine::rotate(0.35);
    let instance = s
        .edit("Place rotated symbol", |d, _| {
            let art = d.remove(repeater)?;
            d.symbols.push(Symbol { name: "Rotated".into(), dynamic: false, art });
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Rotated".into(), xf });
            Ok(d.insert(d.default_layer(), usize::MAX, instance)?)
        })
        .unwrap();
    fn sample(art: &Node) -> &BackdropSample {
        let NodeKind::Repeat(spec) = &art.kind else { panic!("Repeater") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("Repeater grid") };
        grid.backdrop.sample.as_deref().unwrap()
    }
    let definition = s.doc().unwrap().doc.symbols[0].art.clone();
    let mut transformed = (*definition).clone();
    transformed.transform(xf, false);
    let undo = undo_steps(&s);
    s.execute("symbol.edit", &json!({"id":instance.0})).unwrap();
    {
        let doc = &s.doc().unwrap().doc;
        let edit = doc.symbol_edit.as_ref().unwrap();
        let layer = doc.node(edit.layer).unwrap();
        assert_ne!(sample(&layer.children().unwrap()[0]), sample(&transformed), "the transformed editing copy is resampled");
        assert!(Arc::ptr_eq(&doc.symbols[0].art, &definition), "opening the editor preserves the shared definition");
        assert!(!edit.changed);
    }
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert!(Arc::ptr_eq(&s.doc().unwrap().doc.symbols[0].art, &definition));
    assert_eq!(undo_steps(&s), undo, "exiting an untouched editor removes the entry step");
}

#[test]
fn editing_a_rotated_symbol_keeps_its_definition_space_backdrop() {
    use vectorcraft_doc::{RepeatKind, Symbol};

    let (mut s, _, repeater) = text_under_a_pattern_scaled_repeater();
    let instance = s
        .edit("Place rotated symbol", |d, _| {
            let art = d.remove(repeater)?;
            d.symbols.push(Symbol { name: "Rotated".into(), dynamic: false, art });
            let xf = Affine::translate((43.0, 11.0)) * Affine::rotate(0.35);
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Rotated".into(), xf });
            Ok(d.insert(d.default_layer(), usize::MAX, instance)?)
        })
        .unwrap();
    let mut reference = session();
    reference.doc_mut().unwrap().doc = s.doc().unwrap().doc.clone();
    s.execute("symbol.edit", &json!({"id":instance.0})).unwrap();
    darken_backdrop_pattern(&mut s);
    darken_backdrop_pattern(&mut reference);
    let sample = |art: &Node| {
        let NodeKind::Repeat(spec) = &art.kind else { panic!("Repeater") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("Repeater grid") };
        grid.backdrop.sample.clone().unwrap()
    };
    let expected = sample(&reference.doc().unwrap().doc.symbols[0].art);
    assert!(sample(&s.doc().unwrap().doc.symbols[0].art) == expected, "the shared sample matches a refresh outside the editor");
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert!(sample(&s.doc().unwrap().doc.symbols[0].art) == expected);
}

#[test]
fn symbol_editing_keeps_wrap_from_a_refreshed_repeater() {
    let (mut s, text, repeater) = text_under_a_pattern_scaled_repeater();
    s.edit("Store wrapped text as a symbol", |d, _| {
        let id = d.alloc_id();
        let text = d.remove(text)?;
        let repeat = d.remove(repeater)?;
        d.symbols.push(vectorcraft_doc::Symbol { name: "Wrap".into(), dynamic: false, art: Arc::new(Node::group(id, vec![text, repeat])) });
        Ok(())
    })
    .unwrap();

    let edited_wrap = |d: &vectorcraft_doc::Document| wrap_of(&d.node(d.symbol_edit.as_ref().unwrap().layer).unwrap().children().unwrap()[0]);
    let stored_wrap = |d: &vectorcraft_doc::Document| wrap_of(&d.symbols[0].art.children().unwrap()[0]);
    s.execute("symbol.edit", &json!({"name":"Wrap"})).unwrap();
    let small = edited_wrap(&s.doc().unwrap().doc);
    assert!(!small.is_empty());
    darken_backdrop_pattern(&mut s);
    let large = edited_wrap(&s.doc().unwrap().doc);
    assert_ne!(small, large, "the pattern changes how much space the Repeater occupies");
    assert_eq!(stored_wrap(&s.doc().unwrap().doc), large);
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert_eq!(stored_wrap(&s.doc().unwrap().doc), large);
}

#[test]
fn rotated_symbol_keeps_wrap_in_definition_space() {
    use vectorcraft_doc::text::{WrapShape, wrap_outline};

    let (mut s, text, repeater) = text_under_a_pattern_scaled_repeater();
    let instance = s
        .edit("Place rotated wrap symbol", |d, _| {
            let text = d.remove(text)?;
            let repeat = d.remove(repeater)?;
            let art = Arc::new(Node::group(d.alloc_id(), vec![text, repeat]));
            d.symbols.push(vectorcraft_doc::Symbol { name: "Wrap".into(), dynamic: false, art });
            let xf = Affine::translate((40.0, 10.0)) * Affine::rotate(0.35);
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wrap".into(), xf });
            Ok(d.insert(d.default_layer(), usize::MAX, instance)?)
        })
        .unwrap();
    s.execute("symbol.edit", &json!({"id":instance.0})).unwrap();
    let before = wrap_of(&s.doc().unwrap().doc.symbols[0].art.children().unwrap()[0]);
    darken_backdrop_pattern(&mut s);
    s.execute("symbol.exitEditing", &json!({})).unwrap();

    let children = s.doc().unwrap().doc.symbols[0].art.children().unwrap();
    let NodeKind::Text(text) = &children[0].kind else { panic!("area text") };
    let mut path = wrap_outline(&children[1]);
    path.transform(text.xf.inverse());
    let expected = vec![WrapShape { member_ends: Vec::new(), path, wrap: children[1].extras().wrap.unwrap() }];
    assert_ne!(expected, before, "the definition-space outline changes");
    assert!(text.wrap == expected, "the shared text wraps around the definition-space outline");
}

#[test]
fn symbol_wrap_writeback_resamples_pattern_boundaries() {
    use craft_geom::Rect;
    use vectorcraft_doc::{PatternDef, RepeatKind, Symbol};

    let (mut s, text, repeater) = text_under_a_pattern_scaled_repeater();
    s.edit("Store wrapped text in a pattern's symbol", |d, _| {
        let text = d.remove(text)?;
        let repeat = d.remove(repeater)?;
        let group = Node::group(d.alloc_id(), vec![text, repeat]);
        d.symbols.push(Symbol { name: "Wrap".into(), dynamic: false, art: Arc::new(group) });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wrap".into(), xf: Affine::IDENTITY });
        let mut pattern = PatternDef::new("Wrapped text", vec![Arc::new(instance)]);
        pattern.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        d.patterns.push(pattern);
        Ok(())
    })
    .unwrap();
    let art = rect(&mut s, 0.0, 0.0, 8.0, 8.0);
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.edit("Use the wrapped text as a boundary paint", |d, _| {
        d.node_mut(boundary).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Wrapped text"));
        Ok(())
    })
    .unwrap();
    let dependent = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "ids":[art.0,boundary.0], "boundary":boundary.0, "colorizer":"backdropContent"
            }),
        )
        .unwrap(),
    );
    let sample = |s: &Session| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(dependent).unwrap().kind else { panic!("Repeater") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("Repeater grid") };
        grid.backdrop.sample.clone().unwrap()
    };
    s.execute("symbol.edit", &json!({"name":"Wrap"})).unwrap();
    let before = sample(&s);
    darken_backdrop_pattern(&mut s);
    let committed = sample(&s);
    let mut reference = session();
    reference.doc_mut().unwrap().doc = s.doc().unwrap().doc.clone();
    // Repaint the boundary against the committed symbol layout with no further layout edit.
    reference
        .edit("Resample boundary", |d, _| {
            let NodeKind::Repeat(spec) = &mut d.node_mut(dependent).unwrap().kind else { panic!("Repeater") };
            let boundary = spec.source.last_mut().unwrap();
            *boundary = Arc::new((**boundary).clone());
            Ok(())
        })
        .unwrap();
    let expected = sample(&reference);
    assert!(expected != before, "the text layout changes what the pattern paints");
    assert!(committed == expected, "the same edit must sample the final symbol text");
}

#[test]
fn mask_editing_keeps_wrap_from_a_refreshed_repeater() {
    let (mut s, text, repeater) = text_under_a_pattern_scaled_repeater();
    let object = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.edit("Store wrapped text in an opacity mask", |d, _| {
        let id = d.alloc_id();
        let text = d.remove(text)?;
        let repeat = d.remove(repeater)?;
        let mask = vectorcraft_doc::node::OpacityMask::new(Node::group(id, vec![text, repeat]), true);
        d.node_mut(object).unwrap().extras_mut().mask = Some(Box::new(mask));
        Ok(())
    })
    .unwrap();
    let stored_wrap = |d: &vectorcraft_doc::Document| wrap_of(&d.node(object).unwrap().extras().mask.as_ref().unwrap().art.children().unwrap()[0]);
    s.execute("transparency.editOpacityMask", &json!({"id":object.0})).unwrap();
    let edited_wrap = |d: &vectorcraft_doc::Document| {
        let layer = d.node(d.mask_edit.unwrap().layer).unwrap();
        wrap_of(&layer.children().unwrap()[0].children().unwrap()[0])
    };
    let small = edited_wrap(&s.doc().unwrap().doc);
    assert!(!small.is_empty());
    darken_backdrop_pattern(&mut s);
    let large = edited_wrap(&s.doc().unwrap().doc);
    assert_ne!(small, large, "the pattern changes how much space the Repeater occupies");
    assert_eq!(stored_wrap(&s.doc().unwrap().doc), large);
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    assert_eq!(stored_wrap(&s.doc().unwrap().doc), large);
}

#[test]
fn mask_wrap_writeback_resamples_its_repeater_boundary() {
    use vectorcraft_doc::RepeatKind;
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::node::OpacityMask;

    let (mut s, text, inner) = text_under_a_pattern_scaled_repeater();
    let art = rect(&mut s, 0.0, 0.0, 8.0, 8.0);
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let outer = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "ids":[art.0,boundary.0], "boundary":boundary.0, "colorizer":"backdropContent"
            }),
        )
        .unwrap(),
    );
    s.edit("Use wrapped text in the boundary mask", |d, _| {
        let mut text = d.remove(text)?;
        vectorcraft_doc::node::whiten(Arc::make_mut(&mut text));
        let inner = d.remove(inner)?;
        let mask = OpacityMask::new(Node::group(d.alloc_id(), vec![text, inner]), true);
        let boundary = d.node_mut(boundary).unwrap();
        boundary.appearance.set_fill(Paint::solid(Color::BLACK));
        boundary.extras_mut().mask = Some(Box::new(mask));
        Ok(())
    })
    .unwrap();
    let sample = |s: &Session| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(outer).unwrap().kind else { panic!("outer Repeater") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("Repeater grid") };
        grid.backdrop.sample.clone().unwrap()
    };
    s.execute("transparency.editOpacityMask", &json!({"id":boundary.0})).unwrap();
    let before = sample(&s);
    darken_backdrop_pattern(&mut s);
    let committed = sample(&s);

    let mut reference = session();
    reference.doc_mut().unwrap().doc = s.doc().unwrap().doc.clone();
    reference
        .edit("Resample the final mask", |d, _| {
            let boundary = d.node_mut(boundary).unwrap();
            boundary.appearance.set_fill(Paint::solid(Color::BLACK));
            Ok(())
        })
        .unwrap();
    let expected = sample(&reference);
    assert!(expected != before, "the wrapped mask changes the boundary paint");
    assert!(committed == expected, "the same edit must sample the final mask text");
}

#[test]
fn assigning_a_profile_resamples_cmyk_backdrop_under_the_new_profile() {
    use vectorcraft_doc::Appearance;
    use vectorcraft_doc::color::{Color, Paint, cms};

    if !vectorcraft_testkit::in_own_process("repeater::assigning_a_profile_resamples_cmyk_backdrop_under_the_new_profile") {
        return;
    }
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    let ink = Color::cmyk(0.8, 0.15, 0.4, 0.1);
    let initial = cms::for_document(None, Some(cms::FOGRA51_CMYK));
    let assigned = cms::for_document(None, Some(cms::FOGRA52_CMYK));
    let rgb = |profile| {
        cms::with_active(profile, || {
            let [r, g, b, _] = ink.to_rgba8(1.0);
            [r, g, b]
        })
    };
    let previous = rgb(initial.clone());
    let expected = rgb(assigned);
    assert_ne!(previous, expected, "the profile assignment must change the boundary's display RGB");

    s.execute("edit.assignProfile", &json!({"cmyk":cms::FOGRA51_CMYK})).unwrap();
    s.edit("CMYK boundary", |d, _| {
        d.node_mut(boundary).unwrap().appearance = Appearance::basic(Paint::solid(ink), Paint::None, 0.0).into();
        Ok(())
    })
    .unwrap();
    let repeat = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({"colorizer":"backdropContent","clipped":false,"extentW":100,"extentH":100,"spaceX":0,"spaceY":0,"fixedTileCount":true}),
        )
        .unwrap(),
    );
    let sampled = |s: &Session| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(repeat).unwrap().kind else { panic!("repeat") };
        let copies = spec.expand(None);
        let [copy] = copies.as_slice() else { panic!("one copy samples the boundary's center") };
        copy.children().unwrap()[0].appearance.fill_paint().color().unwrap()
    };
    let lab = |rgb: [u8; 3]| {
        let lab = cms::lab::srgb_to_lab(rgb.map(|v| f32::from(v) / 255.0));
        Color::lab(lab.l, lab.a, lab.b)
    };
    assert_eq!(sampled(&s), lab(previous));
    cms::with_active(initial, || {
        assert!(s.execute("edit.assignProfile", &json!({"cmyk":"missing"})).is_err());
        assert_eq!(sampled(&s), lab(previous));
        s.execute("edit.assignProfile", &json!({"cmyk":cms::FOGRA52_CMYK})).unwrap();
        assert_eq!(sampled(&s), lab(expected));
        assert_eq!(ink.to_rgba8(1.0)[..3], previous, "sampling must restore the caller's color context");
    });
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(sampled(&s), lab(previous));
}
