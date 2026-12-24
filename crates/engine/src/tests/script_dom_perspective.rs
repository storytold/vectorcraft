//! The script object model's perspective grid members and `app.getPresetSettings`.

use serde_json::{Value, json};

use crate::*;

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

/// The message of the run's failure.
fn failure(s: &mut Session, source: &str) -> String {
    run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string()
}

fn doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

fn grid(s: &mut Session) -> Value {
    s.execute("perspective.grid.get", &json!({})).unwrap()["grid"].clone()
}

#[test]
fn show_and_hide_change_the_view_without_an_undo_step() {
    let mut s = doc();
    let before = undo_steps(&s);
    let out =
        log(&mut s, "var d = app.activeDocument; vc.log(d.hidePerspectiveGrid()); vc.log(d.showPerspectiveGrid()); vc.log(d.showPerspectiveGrid());");
    assert_eq!(out, vec![json!(false), json!(true), json!(true)]);
    assert_eq!(grid(&mut s)["visible"], true);
    assert_eq!(undo_steps(&s), before);
    let out = log(&mut s, "var d = app.activeDocument; vc.log(d.hidePerspectiveGrid()); vc.log(d.hidePerspectiveGrid());");
    assert_eq!(out, vec![json!(true), json!(false)]);
    assert_eq!(grid(&mut s)["visible"], false);
    assert_eq!(undo_steps(&s), before);
}

#[test]
fn grid_view_migrates_legacy_attachments_without_an_undo_step() {
    use vectorcraft_tools::distort::perspective::{self as persp, PerspectiveGrid, Plane};

    for (call, edit) in [("showPerspectiveGrid", false), ("hidePerspectiveGrid", false), ("showPerspectiveGrid", true), ("hidePerspectiveGrid", true)]
    {
        let mut s = doc();
        let made = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let st = s.doc_mut().unwrap();
        let d = std::sync::Arc::make_mut(&mut st.doc);
        let mut g = PerspectiveGrid::current(d);
        g.visible = call == "hidePerspectiveGrid";
        g.attached.insert(id.0.to_string(), Plane::Right);
        d.unknown.insert(persp::DOC_KEY.into(), serde_json::to_value(&g).unwrap());
        let before = undo_steps(&s);
        let draw = if edit { "vc.run('shape.rectangle', {x: 50, y: 50, width: 10, height: 10});" } else { "" };
        run(&mut s, &format!("app.activeDocument.{call}(); {draw}")).unwrap();
        assert_eq!(undo_steps(&s), before + usize::from(edit));
        let d = &s.active().unwrap().doc;
        assert_eq!(PerspectiveGrid::current(d).attachment_of(d, id), Some((Plane::Right, 0.0)));
        assert!(d.node(id).unwrap().extras().perspective.is_some());
    }
}

#[test]
fn grid_view_commands_in_a_run_add_no_undo_step_but_an_edit_still_does() {
    let mut s = doc();
    let before = undo_steps(&s);
    run(&mut s, "vc.run('perspective.grid.show', {visible: true}); vc.run('perspective.plane.set', {plane: 'ground'});").unwrap();
    assert_eq!((grid(&mut s)["visible"].clone(), grid(&mut s)["plane"].clone()), (json!(true), json!("ground")));
    assert_eq!(undo_steps(&s), before);
    run(&mut s, "app.activeDocument.hidePerspectiveGrid(); vc.run('shape.rectangle', {x: 0, y: 0, width: 10, height: 10});").unwrap();
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(grid(&mut s)["visible"], true);
}

#[test]
fn a_grid_view_run_after_an_edit_adds_no_undo_step() {
    let mut s = doc();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    let before = undo_steps(&s);
    let drawn = s.active().unwrap().doc.node_count();
    run(&mut s, "app.activeDocument.showPerspectiveGrid(); vc.run('perspective.plane.set', {plane: 'ground'});").unwrap();
    assert_eq!((grid(&mut s)["visible"].clone(), grid(&mut s)["plane"].clone()), (json!(true), json!("ground")));
    assert_eq!(undo_steps(&s), before);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.node_count(), drawn - 1);
}

#[test]
fn a_grid_edit_that_changes_only_view_fields_keeps_its_undo_step_in_a_run() {
    let mut s = doc();
    let before = undo_steps(&s);
    s.execute("perspective.grid.set", &json!({"locked": true})).unwrap();
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    let mut s = doc();
    let source = "vc.run('perspective.grid.set', {locked: true}); app.activeDocument.setActivePlane(PerspectiveGridPlaneType.GRIDFLOORPLANETYPE);";
    run(&mut s, source).unwrap();
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!((grid(&mut s)["locked"].clone(), grid(&mut s)["plane"].clone()), (json!(true), json!("ground")));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!grid(&mut s).get("locked").and_then(Value::as_bool).unwrap_or(false));
}

#[test]
fn the_active_plane_round_trips_and_a_failed_run_puts_it_back() {
    let mut s = doc();
    let out = log(
        &mut s,
        "var d = app.activeDocument; vc.log(d.getPerspectiveActivePlane());\
         vc.log(d.setActivePlane(PerspectiveGridPlaneType.GRIDFLOORPLANETYPE)); vc.log(d.getPerspectiveActivePlane());\
         d.setActivePlane(PerspectiveGridPlaneType.INVALIDGRIDPLANETYPE); vc.log(d.getPerspectiveActivePlane());",
    );
    let expected = ["PerspectiveGridPlaneType.GRIDLEFTPLANETYPE", "PerspectiveGridPlaneType.GRIDFLOORPLANETYPE"];
    assert_eq!(out[..3], [json!(expected[0]), json!(true), json!(expected[1])]);
    assert_eq!(out[3], json!("PerspectiveGridPlaneType.INVALIDGRIDPLANETYPE"));
    assert_eq!(grid(&mut s)["plane"], "none");
    failure(&mut s, "var d = app.activeDocument; d.setActivePlane(PerspectiveGridPlaneType.GRIDRIGHTPLANETYPE); d.showPerspectiveGrid(); throw 1;");
    assert_eq!(grid(&mut s)["plane"], "none");
    assert_eq!(grid(&mut s)["visible"], false);
}

#[test]
fn a_bad_plane_or_a_right_plane_on_a_one_point_grid_throws() {
    let mut s = doc();
    for bad in ["'left'", "0", "PerspectiveGridType.OnePointPerspectiveGridType", "undefined"] {
        let e = failure(&mut s, &format!("app.activeDocument.setActivePlane({bad});"));
        assert!(e.contains("PerspectiveGridPlaneType"), "{bad}: {e}");
    }
    s.execute("perspective.grid.preset", &json!({"kind": 1})).unwrap();
    let e = failure(&mut s, "app.activeDocument.setActivePlane(PerspectiveGridPlaneType.GRIDRIGHTPLANETYPE);");
    assert!(e.contains("one-point grid"), "{e}");
    assert_eq!(grid(&mut s)["plane"], "left");
    let out = log(
        &mut s,
        "var d = app.activeDocument; d.setActivePlane(PerspectiveGridPlaneType.GRIDFLOORPLANETYPE); vc.log(d.getPerspectiveActivePlane());",
    );
    assert_eq!(out, vec![json!("PerspectiveGridPlaneType.GRIDFLOORPLANETYPE")]);
}

/// The document's perspective grid.
fn grid_of(s: &Session) -> vectorcraft_tools::distort::perspective::PerspectiveGrid {
    vectorcraft_tools::distort::perspective::PerspectiveGrid::current(&s.active().unwrap().doc)
}

/// A document point as the script sees it: Y up from the bottom of the first artboard.
fn to_script(s: &Session, p: craft_geom::Point) -> [f64; 2] {
    let board = s.active().unwrap().doc.artboards[0].rect;
    [p.x - board.x0, board.y1 - p.y]
}

/// The four anchors of the path on top, in script coordinates.
fn anchors(s: &mut Session) -> Vec<[f64; 2]> {
    let out = log(s, "var p = app.activeDocument.pageItems[0].pathPoints; for (var k = 0; k < p.length; k++) vc.log(p[k].anchor);");
    assert_eq!(out.len(), 4);
    out.iter().map(|a| [a[0].as_f64().unwrap(), a[1].as_f64().unwrap()]).collect()
}

/// How far `p` is from the nearest of `points`.
fn nearest(points: &[[f64; 2]], p: [f64; 2]) -> f64 {
    points.iter().map(|q| (q[0] - p[0]).hypot(q[1] - p[1])).fold(f64::INFINITY, f64::min)
}

fn bring(at: [f64; 2], plane: &str) -> String {
    format!("app.activeDocument.pageItems[0].bringInPerspective({}, {}, PerspectiveGridPlaneType.{plane});", at[0], at[1])
}

#[test]
fn bring_in_perspective_puts_the_top_left_corner_at_the_position_on_the_plane() {
    use vectorcraft_tools::distort::perspective::Plane;

    for (plane, name) in [(Plane::Left, "GRIDLEFTPLANETYPE"), (Plane::Right, "GRIDRIGHTPLANETYPE"), (Plane::Ground, "GRIDFLOORPLANETYPE")] {
        let mut s = doc();
        let made = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 8, "height": 6})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let g = grid_of(&s);
        let at = |s: &Session, u: f64, v: f64| {
            let d = g.domain(plane);
            to_script(s, g.to_page(plane, craft_geom::Point::new(d.x0 + d.width() * u, d.y0 + d.height() * v)).unwrap())
        };
        let (first, second) = (at(&s, 0.4, 0.4), at(&s, 0.5, 0.5));
        let on = |s: &Session| grid_of(s).attachment_of(&s.active().unwrap().doc, id).map(|(p, _)| p);
        assert_eq!(on(&s), None);
        let steps = undo_steps(&s);
        run(&mut s, &bring(first, name)).unwrap();
        assert_eq!(on(&s), Some(plane));
        assert_eq!(undo_steps(&s), steps + 1, "{name}: the move and the attachment are one step");
        let before = anchors(&mut s);
        assert!(nearest(&before, first) < 1e-6, "{name}: {before:?} has a corner at {first:?}");
        // The same call again finds the corner at the position.
        run(&mut s, &bring(first, name)).unwrap();
        assert_eq!(anchors(&mut s), before, "{name}");
        assert_eq!(undo_steps(&s), steps + 1, "{name}");
        // On the plane already: the object slides along it until that corner is at the position.
        let board = s.active().unwrap().doc.artboards[0].rect;
        let page = |p: [f64; 2]| craft_geom::Point::new(p[0] + board.x0, board.y1 - p[1]);
        let slide = g.move_map(plane, page(first), page(second)).unwrap();
        run(&mut s, &bring(second, name)).unwrap();
        assert_eq!(on(&s), Some(plane));
        assert_eq!(undo_steps(&s), steps + 2, "{name}");
        let after = anchors(&mut s);
        for p in &before {
            let expected = to_script(&s, slide(page(*p)).unwrap());
            assert!(nearest(&after, expected) < 1e-6, "{name}: {after:?} has a corner at {expected:?}");
        }
    }
}

/// Type and symbol instances keep their flat art and are drawn through a projection, and an image
/// takes the nearest affine map; the same call again finds each one's corner at the position.
#[test]
fn bring_in_perspective_again_leaves_type_symbols_and_images_where_they_are() {
    use vectorcraft_tools::distort::perspective::Plane;

    for (kind, id, params) in [
        ("type", "text.create", json!({"x": 20, "y": 40, "text": "Hi", "size": 12})),
        ("symbol", "symbol.new", json!({"name": "Box"})),
        ("image", "object.rasterize", json!({"ppi": 72})),
    ] {
        let mut s = doc();
        // Selected, it becomes the symbol or the image.
        s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 24, "height": 12})).unwrap();
        let id = NodeId(s.execute(id, &params).unwrap()["id"].as_u64().unwrap());
        let made = s.active().unwrap().doc.node(id).unwrap().clone();
        let is_kind = match kind {
            "type" => matches!(made.kind, NodeKind::Text(_)),
            "symbol" => matches!(made.kind, NodeKind::SymbolInstance { .. }),
            _ => matches!(made.kind, NodeKind::Image(_)),
        };
        assert!(is_kind, "{kind}");
        let g = grid_of(&s);
        let at = to_script(&s, g.to_page(Plane::Left, g.domain(Plane::Left).center()).unwrap());
        let steps = undo_steps(&s);
        run(&mut s, &bring(at, "GRIDLEFTPLANETYPE")).unwrap();
        assert_eq!(undo_steps(&s), steps + 1, "{kind}");
        let placed = s.active().unwrap().doc.node(id).unwrap().clone();
        assert_ne!(placed, made, "{kind}");
        run(&mut s, &bring(at, "GRIDLEFTPLANETYPE")).unwrap();
        assert_eq!(undo_steps(&s), steps + 1, "{kind}");
        assert_eq!(s.active().unwrap().doc.node(id), Some(&placed), "{kind}");
    }
}

/// Align to Pixel Grid keeps the corner within half a point of the position on each axis, and the same
/// call again changes nothing.
#[test]
fn bring_in_perspective_again_leaves_a_pixel_aligned_object_where_it_is() {
    let mut s = doc();
    let made = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 40, "height": 30})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.execute("object.setPixelAligned", &json!({"ids": [id.0], "on": true})).unwrap();
    let g = grid_of(&s);
    let plane = vectorcraft_tools::distort::perspective::Plane::Left;
    // A quarter point off the half-point lines that a one-point centered stroke snaps to.
    let center = to_script(&s, g.to_page(plane, g.domain(plane).center()).unwrap());
    let at = [center[0].floor() + 0.25, center[1]];
    let steps = undo_steps(&s);
    run(&mut s, &bring(at, "GRIDLEFTPLANETYPE")).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    let corners = anchors(&mut s);
    let by = |q: &[f64; 2]| (q[0] - at[0]).abs() <= 0.5 + 1e-6 && (q[1] - at[1]).abs() <= 0.5 + 1e-6;
    assert!(corners.iter().any(by), "{corners:?} has a corner by {at:?}");
    let placed = s.active().unwrap().doc.node(id).unwrap().clone();
    run(&mut s, &bring(at, "GRIDLEFTPLANETYPE")).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(s.active().unwrap().doc.node(id), Some(&placed));
}

/// With `CoordinateSystem.ARTBOARDCOORDINATESYSTEM` the position has Y down from the active
/// artboard's top-left corner.
#[test]
fn bring_in_perspective_takes_the_position_in_the_runs_coordinates() {
    use vectorcraft_tools::distort::perspective::Plane;

    let mut s = doc();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 8, "height": 6})).unwrap();
    let g = grid_of(&s);
    let d = g.domain(Plane::Left);
    let at = g.to_page(Plane::Left, d.center()).unwrap();
    let board = s.active().unwrap().doc.artboards[0].rect;
    let call = bring([at.x - board.x0, at.y - board.y0], "GRIDLEFTPLANETYPE");
    run(&mut s, &format!("app.coordinateSystem = CoordinateSystem.ARTBOARDCOORDINATESYSTEM; {call}")).unwrap();
    let (corners, expected) = (anchors(&mut s), to_script(&s, at));
    assert!(nearest(&corners, expected) < 1e-6, "{corners:?} has a corner at {expected:?}");
}

#[test]
fn bring_in_perspective_refuses_a_bad_call_and_leaves_the_object() {
    let mut s = doc();
    let made = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 8, "height": 6})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    let (steps, before) = (undo_steps(&s), s.active().unwrap().doc.node(id).unwrap().clone());
    // Nothing on the floor plane lies above the horizon.
    let above = to_script(&s, craft_geom::Point::new(200.0, grid_of(&s).horizon - 40.0));
    let left = "PerspectiveGridPlaneType.GRIDLEFTPLANETYPE";
    let calls = [
        ("(0, 0)".into(), "perspectiveGridPlane must be a PerspectiveGridPlaneType value"),
        ("(0, 0, 'left')".into(), "perspectiveGridPlane must be a PerspectiveGridPlaneType value"),
        ("(0, 0, PerspectiveGridPlaneType.INVALIDGRIDPLANETYPE)".into(), "is not a plane to bring an object into"),
        (format!("('0', 0, {left})"), "posX must be a finite number"),
        (format!("(0, '0', {left})"), "posY must be a finite number"),
        (format!("(0, NaN, {left})"), "is not a finite number"),
        (format!("(1e12, 0, {left})"), "posX is outside the canvas"),
        (format!("({}, {}, PerspectiveGridPlaneType.GRIDFLOORPLANETYPE)", above[0], above[1]), "horizon"),
    ];
    for (call, part) in &calls {
        // The error is caught in the script, so the run keeps what the call left.
        let out = log(
            &mut s,
            &format!("var e = ''; try {{ app.activeDocument.pageItems[0].bringInPerspective{call}; }} catch (x) {{ e = String(x); }} vc.log(e);"),
        );
        let e = out[0].as_str().unwrap_or_default();
        assert!(e.contains(part), "{call}: {e}");
        assert_eq!(s.active().unwrap().doc.node(id), Some(&before), "{call}");
        assert_eq!(undo_steps(&s), steps, "{call}");
    }
    // An object in a locked layer is not moved.
    let layer = s.active().unwrap().doc.layers[0].id.0;
    s.execute("object.setProps", &json!({"ids": [layer], "locked": true})).unwrap();
    let e = failure(&mut s, &bring([100.0, 100.0], "GRIDLEFTPLANETYPE"));
    assert!(e.contains("Cannot edit"), "{e}");
    s.execute("object.setProps", &json!({"ids": [layer], "locked": false})).unwrap();
    // Nor is an object that is locked itself.
    s.execute("object.setProps", &json!({"ids": [id.0], "locked": true})).unwrap();
    let e = failure(&mut s, &bring([100.0, 100.0], "GRIDLEFTPLANETYPE"));
    assert!(e.contains("Cannot select"), "{e}");
    s.execute("object.setProps", &json!({"ids": [id.0], "locked": false})).unwrap();
    s.execute("perspective.grid.preset", &json!({"kind": 1})).unwrap();
    let e = failure(&mut s, &bring([100.0, 100.0], "GRIDRIGHTPLANETYPE"));
    assert!(e.contains("one-point grid"), "{e}");
    assert_eq!(s.active().unwrap().doc.node(id), Some(&before));
}

#[test]
fn select_perspective_preset_checks_the_type_and_the_name() {
    let mut s = doc();
    let one = s.execute("perspective.presets.list", &json!({})).unwrap()["presets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["kind"] == 1)
        .map(|p| p["name"].as_str().unwrap().to_string())
        .unwrap();
    let before = undo_steps(&s);
    for (call, message) in [
        (format!("PerspectiveGridType.TwoPointPerspectiveGridType, '{one}'"), "not a grid of that type"),
        (format!("PerspectiveGridType.InvalidPerspectiveGridType, '{one}'"), "has no presets"),
        ("PerspectiveGridType.OnePointPerspectiveGridType, 'No Such Preset'".to_string(), "no perspective grid preset called"),
        (format!("'one', '{one}'"), "PerspectiveGridType value"),
        ("PerspectiveGridType.OnePointPerspectiveGridType, 7".to_string(), "presetName must be a string"),
        (format!("PerspectiveGridType.OnePointPerspectiveGridType, '{}'", "x".repeat(5000)), "too long"),
    ] {
        let e = failure(&mut s, &format!("app.activeDocument.selectPerspectivePreset({call});"));
        assert!(e.contains(message), "{call}: {e}");
    }
    assert_eq!(undo_steps(&s), before);
    assert_eq!(grid(&mut s)["kind"], 2);
    let out = log(
        &mut s,
        &format!("vc.log(app.activeDocument.selectPerspectivePreset(PerspectiveGridType.OnePointPerspectiveGridType, '{}'));", one.to_uppercase()),
    );
    assert_eq!(out, vec![json!(true)]);
    let g = grid(&mut s);
    assert_eq!((g["kind"].clone(), g["visible"].clone()), (json!(1), json!(true)));
    assert_eq!(undo_steps(&s), before + 1);
}

#[test]
fn hostile_names_and_numbers_throw_with_nothing_changed() {
    let mut s = doc();
    s.execute("perspective.presets.save", &json!({"name": "Mine"})).unwrap();
    let before = (undo_steps(&s), grid(&mut s));
    for name in ["../Mine", "..\\\\Mine", "/Mine", "C:\\\\Mine", "Mine/..", "Mi\\u0000ne", "~/Mine"] {
        for call in [
            format!("app.activeDocument.selectPerspectivePreset(PerspectiveGridType.TwoPointPerspectiveGridType, '{name}');"),
            format!("app.getPresetSettings('{name}');"),
        ] {
            let e = failure(&mut s, &call);
            assert!(e.contains("no perspective grid preset called") || e.contains("no startup preset called"), "{call}: {e}");
        }
    }
    // The script host refuses a number that is not finite before the member runs.
    for value in ["NaN", "Infinity", "-1e308", "1e308", "2"] {
        let refused = |e: &str, message: &str| e.contains(message) || e.contains("is not a finite number");
        let e = failure(&mut s, &format!("app.activeDocument.selectPerspectivePreset({value}, 'Mine');"));
        assert!(refused(&e, "PerspectiveGridType value"), "{value}: {e}");
        let e = failure(&mut s, &format!("app.activeDocument.setActivePlane({value});"));
        assert!(refused(&e, "PerspectiveGridPlaneType value"), "{value}: {e}");
        let e = failure(&mut s, &format!("app.activeDocument.selectPerspectivePreset(PerspectiveGridType.TwoPointPerspectiveGridType, {value});"));
        assert!(refused(&e, "presetName must be a string"), "{value}: {e}");
    }
    assert_eq!((undo_steps(&s), grid(&mut s)), before);
}

#[test]
fn a_closed_document_throws_on_every_grid_member() {
    let mut s = doc();
    run(&mut s, "#targetengine keep\nvar held = app.activeDocument;").unwrap();
    let e = failure(&mut s, "#targetengine keep\nheld.showPerspectiveGrid();");
    assert!(e.contains("Stale document"), "{e}");
    let e = failure(&mut s, "var d = app.activeDocument; vc.run('file.close', {}); d.hidePerspectiveGrid();");
    assert!(e.contains("Stale document"), "{e}");
    let e = failure(&mut s, "Document.prototype.getPerspectiveActivePlane.call({});");
    assert!(e.contains("not a Document"), "{e}");
}

#[test]
fn get_preset_settings_gives_a_copy_add_document_takes() {
    let mut s = Session::new();
    let out = log(
        &mut s,
        "var p = app.getPresetSettings('Basic CMYK'); vc.log(p.typename); vc.log(p.colorMode); vc.log(p.width); vc.log(p.height);\
         vc.log(p.numArtboards); p.width = 100; vc.log(app.getPresetSettings('Basic CMYK').width);\
         var d = app.documents.addDocument('Basic CMYK', p); vc.log(d.width); vc.log(d.documentColorSpace);\
         vc.log(app.getPresetSettings(DocumentPresetType.BasicRGB).colorMode);",
    );
    let expected = [json!("DocumentPreset"), json!("DocumentColorSpace.CMYK"), json!(612), json!(792), json!(1), json!(612)];
    assert_eq!(out[..6], expected);
    assert_eq!(out[6..], [json!(100), json!("DocumentColorSpace.CMYK"), json!("DocumentColorSpace.RGB")]);
    for (call, message) in [("'No Such Preset'", "no startup preset called"), ("3", "startup preset's name"), ("undefined", "startup preset's name")]
    {
        let e = failure(&mut s, &format!("app.getPresetSettings({call});"));
        assert!(e.contains(message), "{call}: {e}");
    }
    let e = failure(&mut s, &format!("app.getPresetSettings('{}');", "x".repeat(5000)));
    assert!(e.contains("too long"), "{e}");
}

#[test]
fn get_preset_settings_of_a_profile_gives_what_add_document_starts_from() {
    let mut s = Session::new();
    for preset in ["Video", "Web", "Mobile", "Print", "DocumentPresetType.Video"] {
        let out = log(
            &mut s,
            &format!(
                "var p = app.getPresetSettings('{preset}'); var d = app.documents.addDocument('{preset}');\
                 vc.log([p.width, p.height, p.units, p.colorMode]); vc.log([d.width, d.height, d.rulerUnits, d.documentColorSpace]);"
            ),
        );
        assert_eq!(out[0], out[1], "{preset}");
    }
    let out = log(&mut s, "var p = app.getPresetSettings('Video'); vc.log([p.width, p.height]);");
    assert_ne!(out[0], json!([612, 792]));
}

#[test]
fn get_preset_settings_given_back_to_add_document_makes_the_same_document() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "unitsGeneral", "value": "feet"})).unwrap();
    let layout = json!({"layout": "gridByColumn", "rows": 3, "spacing": 30});
    s.execute("file.newPresets.save", &json!({"name": "Letter", "artboards": 5, "artboardLayout": layout})).unwrap();
    let out = log(
        &mut s,
        "var p = app.getPresetSettings('Print'); vc.log(p.numArtboards); vc.log(p.units === undefined);\
         function boards(d) { var r = []; for (var i = 0; i < d.artboards.length; i++) r.push(d.artboards[i].artboardRect); return r; }\
         var a = app.documents.addDocument('Print'); var b = app.documents.addDocument('Print', p);\
         vc.log(boards(a)); vc.log(boards(b)); vc.log(a.rulerUnits === b.rulerUnits);",
    );
    // A saved preset with the built-in preset's name changes neither the settings nor the document.
    assert_eq!(out[..2], [json!(1), json!(true)]);
    assert_eq!(out[2], out[3]);
    assert_eq!(out[2].as_array().map(Vec::len), Some(1));
    assert_eq!(out[4], json!(true));
    for (artboards, layout) in [
        (6, json!({"layout": "gridByColumn", "columns": 4})),
        (150, json!({"layout": "gridByRow", "columns": 12})),
        (7, json!({"layout": "gridByRow", "columns": 3, "rightToLeft": true})),
    ] {
        s.execute("file.newPresets.save", &json!({"name": "Letter", "artboards": artboards, "artboardLayout": layout})).unwrap();
        let out = log(
            &mut s,
            "var p = app.getPresetSettings('Print'); vc.log(p.numArtboards);\
             function boards(d) { var r = []; for (var i = 0; i < d.artboards.length; i++) r.push(d.artboards[i].artboardRect); return r; }\
             vc.log(boards(app.documents.addDocument('Print'))); vc.log(boards(app.documents.addDocument('Print', p)));",
        );
        assert_eq!(out[0], json!(1), "{artboards} {layout}");
        assert_eq!(out[1].as_array().map(Vec::len), Some(1), "{layout}");
        assert_eq!(out[1], out[2], "{artboards} {layout}");
    }
}

#[test]
fn pixel_preview_preset_settings_can_be_given_back_to_add_document() {
    let mut s = Session::new();
    s.execute("file.newPresets.save", &json!({"name": "Letter", "previewMode": "pixel"})).unwrap();
    let out = log(
        &mut s,
        "var p = app.getPresetSettings('Print'); vc.log(p.previewMode);\
         var a = app.documents.addDocument('Print'); var b = app.documents.addDocument('Print', p);\
         vc.log([a.width, a.height, a.documentColorSpace]); vc.log([b.width, b.height, b.documentColorSpace]);",
    );
    // The saved preset's Pixel Preview does not replace the built-in preset's preview mode.
    assert_eq!(out[0], json!("DocumentPreviewMode.DefaultPreview"));
    assert_eq!(out[1], out[2]);
    assert_eq!(out[1], json!([612, 792, "DocumentColorSpace.CMYK"]));
}

#[test]
fn startup_presets_list_names_presets_add_document_takes() {
    let mut s = Session::new();
    let out = log(
        &mut s,
        "var l = app.startupPresetsList; vc.log(l); l.push('Mine'); l[0] = 'x'; vc.log(app.startupPresetsList.length === l.length - 1);\
         vc.log(app.startupPresetsList[0] !== 'x');\
         for (var i = 0; i < l.length - 1; i++) { var n = app.startupPresetsList[i]; var p = app.getPresetSettings(n);\
         var d = app.documents.addDocument(n); vc.log([n, d.width === p.width && d.documentColorSpace === p.colorMode]); }",
    );
    let names: Vec<&str> = out[0].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    // VectorCraft's own order puts Print first.
    assert_eq!(names.first(), Some(&"Print"));
    // Every New Document profile and both Basic presets, each once.
    let mut sorted = names.clone();
    sorted.sort_unstable();
    let mut listed: Vec<&str> = crate::cmd::newdoc::profile_names().chain(["Basic CMYK", "Basic RGB"]).collect();
    listed.sort_unstable();
    assert_eq!(sorted, listed);
    assert_eq!(out[1..3], [json!(true), json!(true)]);
    assert_eq!(out.len(), 3 + names.len());
    for (name, made) in names.iter().zip(&out[3..]) {
        assert_eq!(made, &json!([name, true]), "{name}");
    }
    assert_eq!(s.documents().len(), names.len());
}

#[test]
fn members_not_built_yet_say_so() {
    let mut s = doc();
    for (owner, member) in [
        ("app", "saveWorkspace"),
        ("app", "switchWorkspace"),
        ("app", "deleteWorkspace"),
        ("app", "resetWorkspace"),
        ("app", "loadColorSettings"),
        ("app", "showPresets"),
        ("app.activeDocument", "exportPerspectiveGridPreset"),
        ("app.activeDocument", "importPerspectiveGridPreset"),
    ] {
        let e = failure(&mut s, &format!("{owner}.{member}('x');"));
        assert!(e.contains(&format!("{member} is not available yet")), "{member}: {e}");
    }
}
