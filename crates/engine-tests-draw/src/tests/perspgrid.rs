//! Perspective Grid definition, presets and view options (`perspective.grid.get` / `define`,
//! `perspective.presets.*`, View → Perspective Grid toggles, the grid widgets).

use craft_geom::Shape as _;
use serde_json::{Value, json};
use vectorcraft_tools::distort::perspective::{GridDefinition, PerspectiveGrid, Rgb};

use crate::*;

include!("../../../engine/src/tests/support/perspgrid.rs");

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// `cmd` with `p` fails with the error for `key`, which `p` gives as something other than true or false.
fn refuses_non_boolean(s: &mut Session, cmd: &str, p: &Value, key: &str) {
    let r = s.execute(cmd, p);
    let want = format!("`{key}` must be true or false");
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}");
}

/// Values for an on/off param that are not true, false or null.
fn not_booleans() -> [Value; 4] {
    [json!("true"), json!(1), json!("false"), json!([true])]
}

// ---------- a grid that can't be read ----------

/// The perspective grid as the document of `s` stores it.
fn stored_grid(s: &Session) -> Option<Value> {
    s.doc().unwrap().doc.unknown.get(vectorcraft_tools::distort::perspective::DOC_KEY).cloned()
}

/// A file with a square attached to the left plane and an unreadable active plane.
fn unreadable_grid_file() -> (u64, String) {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 3}));
    let square = run(&mut s, "shape.rectangle", json!({"x": 300, "y": 200, "width": 50, "height": 40}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "perspective.attach", json!({"ids": [square], "plane": "left"}));
    let mut doc = vectorcraft_doc::Document::clone(&s.doc().unwrap().doc);
    doc.unknown.get_mut(vectorcraft_tools::distort::perspective::DOC_KEY).unwrap()["plane"] = json!("ceiling");
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&doc, false));
    (square, data)
}

fn open_unreadable_grid() -> (Session, u64, Value) {
    let (square, data) = unreadable_grid_file();
    let mut s = Session::new();
    let opened = run(&mut s, "document.open", json!({"name": "street.vectorcraft", "dataBase64": data}));
    assert_eq!(stored_grid(&s).unwrap()["plane"], "ceiling");
    (s, square, opened)
}

#[test]
fn opening_a_file_warns_of_a_grid_that_cannot_be_read() {
    let (mut s, _, opened) = open_unreadable_grid();
    let warnings = opened["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains("ceiling")).count(), 1, "{warnings:?}");
    let r = run(&mut s, "perspective.grid.get", json!({}));
    assert_eq!((&r["defined"], &r["unreadable"]), (&json!(false), &warnings[0]));
    run(&mut s, "perspective.grid.preset", json!({"kind": 1}));
    let r = run(&mut s, "perspective.grid.get", json!({}));
    assert_eq!((&r["defined"], &r["unreadable"]), (&json!(true), &Value::Null));
}

/// Commands that change a part of the grid, or edit objects on its planes, have no grid to start from.
#[test]
fn a_grid_that_cannot_be_read_stays_stored_when_a_command_needs_it() {
    let (mut s, square, _) = open_unreadable_grid();
    let before = s.doc().unwrap().doc.clone();
    for (cmd, p) in [
        ("perspective.grid.show", json!({"visible": true})),
        ("perspective.grid.lock", json!({})),
        ("perspective.grid.set", json!({"cell": 40})),
        ("perspective.plane.set", json!({"plane": "right"})),
        ("perspective.plane.move", json!({"plane": "left", "by": 10})),
        ("perspective.plane.matchObject", json!({"id": square})),
        ("perspective.plane.infer", json!({"at": [100, 100]})),
        ("perspective.attach", json!({"ids": [square], "plane": "right"})),
        ("perspective.release", json!({"ids": [square]})),
        ("perspective.move", json!({"ids": [square], "from": [300, 200], "to": [320, 200]})),
        ("perspective.transform", json!({"ids": [square], "matrix": [1, 0, 0, 1, 5, 0]})),
        ("perspective.draw", json!({"command": "shape.ellipse", "params": {"x": 10, "y": 10, "width": 20, "height": 20}, "plane": "left"})),
        ("perspective.presets.save", json!({"name": "Street"})),
    ] {
        let error = s.execute(cmd, &p).expect_err(cmd).to_string();
        assert!(error.contains("ceiling"), "{cmd}: {error}");
        assert_eq!(s.doc().unwrap().doc, before, "{cmd}");
    }
    run(&mut s, "select.set", json!({"ids": [square]}));
    for (cmd, p) in [
        ("perspective.nudge", json!({"dx": 1})),
        ("perspective.move", json!({"from": [300, 200], "to": [320, 200]})),
        ("perspective.transform", json!({"matrix": [1.5, 0, 0, 1.5, 0, 0]})),
    ] {
        let error = s.execute(cmd, &p).expect_err(cmd).to_string();
        assert!(error.contains("ceiling"), "{cmd}: {error}");
        assert_eq!(s.doc().unwrap().doc, before, "{cmd}");
    }
    for tool in ["perspectiveGrid", "perspectiveSelection"] {
        assert!(s.select_tool(tool, ViewInfo::default()).unwrap_err().to_string().contains("ceiling"), "{tool}");
    }
    // A preset with every field given takes nothing from the grid.
    let fields = json!(GridDefinition { name: "Street".into(), kind: 1, ..Default::default() });
    assert_eq!(run(&mut s, "perspective.presets.save", fields)["definition"]["kind"], 1);
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_len(&s), 0);
}

#[test]
fn perspective_tools_are_inactive_after_opening_a_file_with_an_unreadable_grid() {
    use vectorcraft_doc::hit::{HitOptions, hit_test};
    use vectorcraft_tools::Cursor;

    let (square, data) = unreadable_grid_file();
    let view = ViewInfo::default();
    for tool in ["perspectiveGrid", "perspectiveSelection"] {
        let mut s = session();
        s.select_tool(tool, view).unwrap();
        run(&mut s, "document.open", json!({"name": "street.vectorcraft", "dataBase64": data}));
        assert_eq!(s.tool_id(), tool);
        assert_eq!(stored_grid(&s).unwrap()["plane"], "ceiling");
        run(&mut s, "select.set", json!({"ids": [square]}));
        let before = s.doc().unwrap().doc.clone();
        let id = NodeId(square);
        let from = before.bounds_of(&[id], false).unwrap().center();
        assert_eq!(hit_test(&before, from, HitOptions::default()).unwrap().top_object(None), id);
        let overlays = s.overlays(view);
        assert!(overlays.is_empty(), "{tool}: {overlays:?}");

        let g = PerspectiveGrid::current(&before);
        let handle = if tool == "perspectiveGrid" {
            Point::new(g.vp_left, g.horizon)
        } else {
            let (plane, depth, rect) = g.plane_bounds(&before, &[id]).unwrap();
            g.homography_at(plane, depth).unwrap().apply(Point::new(rect.x0, rect.y0)).unwrap()
        };
        assert_eq!(s.cursor(handle, Mods::default(), view), Cursor::Arrow, "{tool}");
        assert!(!s.tool_claims_key(ToolKey::Right, view), "{tool}");

        for (kind, x) in [(PointerKind::Down, from.x), (PointerKind::Drag, from.x + 30.0), (PointerKind::Up, from.x + 30.0)] {
            s.pointer(&PointerEvent::new(kind, x, from.y), view).unwrap();
            assert!(!s.tool_busy() && !s.in_interaction(), "{tool}: {kind:?}");
        }
        assert_eq!(s.doc().unwrap().doc, before, "{tool}");
        assert_eq!(undo_len(&s), 0, "{tool}");
        assert!(s.doc().unwrap().history.redo.is_empty(), "{tool}");
    }
}

#[test]
fn perspective_move_and_transform_refuse_an_unknown_plane_for_attached_objects() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 3}));
    let square = run(&mut s, "shape.rectangle", json!({"x": 300, "y": 200, "width": 50, "height": 40}))["id"].as_u64().unwrap();
    run(&mut s, "perspective.attach", json!({"ids": [square], "plane": "left"}));
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_len(&s);
    for (cmd, mut p) in [
        ("perspective.move", json!({"ids": [square], "from": [300, 200], "to": [320, 200]})),
        ("perspective.transform", json!({"ids": [square], "matrix": [1.5, 0, 0, 1.5, 0, 0]})),
    ] {
        for plane in [json!("ceiling"), json!(false), json!(3)] {
            p["plane"] = plane;
            let error = s.execute(cmd, &p).expect_err(cmd);
            assert!(
                matches!(&error, EngineError::BadParams { cmd: command, msg } if command == cmd && msg == "plane must be left|right|ground"),
                "{cmd} {p}: {error}"
            );
            assert_eq!(s.doc().unwrap().doc, before, "{cmd} {p}");
            assert_eq!(undo_len(&s), steps, "{cmd} {p}");
            assert!(s.doc().unwrap().history.redo.is_empty(), "{cmd} {p}");
        }
    }
}

#[test]
fn perspective_move_and_transform_with_no_fallback_plane_edit_only_attached_objects() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 3}));
    let attached = run(&mut s, "shape.rectangle", json!({"x": 300, "y": 200, "width": 50, "height": 40}))["id"].as_u64().unwrap();
    let loose = run(&mut s, "shape.rectangle", json!({"x": 360, "y": 200, "width": 50, "height": 40}))["id"].as_u64().unwrap();
    run(&mut s, "perspective.attach", json!({"ids": [attached], "plane": "left"}));
    run(&mut s, "perspective.plane.set", json!({"plane": "right"}));
    let id = NodeId(attached);
    for (cmd, mut p) in [
        ("perspective.move", json!({"from": [300, 200], "to": [320, 200], "plane": "none", "snap": false})),
        ("perspective.transform", json!({"matrix": [1, 0, 0, 1, 5, 0], "plane": "none"})),
    ] {
        let bounds = s.doc().unwrap().doc.bounds_of(&[id], false).unwrap();
        p["ids"] = json!([attached]);
        assert_eq!(run(&mut s, cmd, p.clone())["ids"], json!([attached]), "{cmd}");
        assert_ne!(s.doc().unwrap().doc.bounds_of(&[id], false).unwrap(), bounds, "{cmd}");
        run(&mut s, "edit.undo", json!({}));

        let st = s.doc().unwrap();
        let before = st.doc.clone();
        let history = (st.history.step(), st.history.undo.len(), st.history.redo.len());
        assert_eq!(grid(&s).plane, Plane::Right, "{cmd}");
        p["ids"] = json!([loose]);
        let error = s.execute(cmd, &p).expect_err(cmd);
        assert!(matches!(&error, EngineError::Other(msg) if msg == "the object isn't on a perspective plane"), "{cmd}: {error}");
        let st = s.doc().unwrap();
        assert_eq!(st.doc, before, "{cmd}");
        assert_eq!((st.history.step(), st.history.undo.len(), st.history.redo.len()), history, "{cmd}");
    }
}

/// A preset and Define Grid give a whole grid, which replaces the one that can't be read. Undo brings
/// that one back, also after a view option of the new grid changed without an undo step.
#[test]
fn a_new_grid_replaces_one_that_cannot_be_read_and_undo_brings_it_back() {
    for (cmd, p) in [("perspective.grid.preset", json!({"kind": 2})), ("perspective.grid.define", json!({}))] {
        let (mut s, _, _) = open_unreadable_grid();
        assert!(!s.doc().unwrap().is_dirty(), "{cmd}");
        let stored = stored_grid(&s);
        run(&mut s, cmd, p);
        assert_eq!(undo_len(&s), 1, "{cmd}");
        assert_eq!(PerspectiveGrid::from_doc(&s.doc().unwrap().doc).unwrap().kind, 2, "{cmd}");
        run(&mut s, "perspective.grid.lock", json!({"on": true}));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(stored_grid(&s), stored, "{cmd}");
        assert!(!s.doc().unwrap().is_dirty(), "{cmd}");
        run(&mut s, "edit.redo", json!({}));
        let restored = PerspectiveGrid::from_doc(&s.doc().unwrap().doc).unwrap();
        assert_eq!(restored.kind, 2, "{cmd}");
        assert!(restored.locked, "{cmd}");
    }
}

// ---------- M8.8: Define Grid ----------

#[test]
fn grid_get_reports_the_model_the_define_fields_and_the_station_point() {
    let mut s = session();
    let r = run(&mut s, "perspective.grid.get", json!({}));
    assert_eq!(r["defined"], json!(false), "the default grid until one is set");
    assert_eq!(r["grid"]["kind"], json!(2));
    assert_eq!(r["define"]["name"], json!("[2P-Normal View]"));
    assert_eq!((r["define"]["angle"].clone(), r["define"]["units"].clone()), (json!(45.0), json!("points")));
    let g = grid(&s);
    assert!(near(r["station"]["x"].as_f64().unwrap(), g.origin[0]), "the normal view looks at the corner");
    assert!(near(r["station"]["distance"].as_f64().unwrap(), (g.vp_right - g.vp_left) / 2.0));
    // A query: nothing to undo.
    assert_eq!(undo_len(&s), 0);
    run(&mut s, "perspective.grid.preset", json!({"kind": 1}));
    assert_eq!(run(&mut s, "perspective.grid.get", json!({}))["defined"], json!(true));
}

#[test]
fn define_sets_the_grid_from_the_dialog_fields_in_one_undo_step() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let before = grid(&s);
    let n = undo_len(&s);
    let r = run(
        &mut s,
        "perspective.grid.define",
        json!({"units": "inches", "gridline": 0.5, "angle": 30, "distance": 4, "horizonHeight": 2, "leftColor": "#00ff00", "opacity": 75}),
    );
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(r["units"], json!("inches"));
    let g = grid(&s);
    assert!(near(g.cell, 36.0) && near(g.origin[1] - g.horizon, 144.0));
    let st = g.station();
    assert!(near(st.distance, 288.0) && near(st.x, before.station().x), "the viewer stays put");
    assert!(near(g.viewing_angle(), 30.0));
    assert_eq!((g.left_color, g.opacity, g.name.as_str()), (Rgb([0, 255, 0]), 75.0, ""), "no longer the preset");
    // Unchanged fields leave the grid alone: no undo step.
    let same = run(&mut s, "perspective.grid.get", json!({}))["define"].clone();
    run(&mut s, "perspective.grid.define", same);
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(grid(&s), before);
    // Bad values are refused and change nothing.
    for bad in [json!({"angle": 0}), json!({"distance": -1}), json!({"units": "parsecs"}), json!({"kind": 5}), json!({"rightColor": "red"})] {
        assert!(s.execute("perspective.grid.define", &bad).is_err(), "{bad}");
    }
    assert_eq!(grid(&s), before);
}

#[test]
fn define_switches_the_type_around_the_station_point() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let st = grid(&s).station();
    run(&mut s, "perspective.grid.define", json!({"kind": 1}));
    let g = grid(&s);
    assert_eq!(g.kind, 1);
    assert!(near(g.vp_left, st.x) && near(g.distance, st.distance), "one-point looks straight at the station's centre of vision");
    run(&mut s, "perspective.grid.define", json!({"kind": 3, "thirdVp": [0, 500]}));
    let g = grid(&s);
    assert!(near(g.vp_vertical[0], g.station().x) && near(g.horizon - g.vp_vertical[1], 500.0));
}

#[test]
fn grid_definition_fields_survive_a_native_round_trip() {
    let mut s = session();
    run(&mut s, "perspective.grid.define", json!({"units": "cm", "scale": [1, 4], "angle": 40, "groundColor": "#123456", "opacity": 20}));
    let doc = s.doc().unwrap().doc.clone();
    vectorcraft_testkit::invariants::check_native_roundtrip_exact(&doc).unwrap();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(PerspectiveGrid::from_doc(&back), PerspectiveGrid::from_doc(&doc));
    let g = PerspectiveGrid::from_doc(&back).unwrap();
    assert_eq!((g.units.as_str(), g.scale, g.ground_color, g.opacity), ("centimeters", [1.0, 4.0], Rgb([0x12, 0x34, 0x56]), 20.0));
    // A grid saved before these fields loads with their defaults.
    let mut old = serde_json::to_value(&g).unwrap();
    for k in ["name", "angle", "units", "scale", "leftColor", "rightColor", "groundColor", "opacity"] {
        old.as_object_mut().unwrap().remove(k);
    }
    let g: PerspectiveGrid = serde_json::from_value(old).unwrap();
    assert_eq!((g.angle, g.units.as_str(), g.scale, g.opacity), (None, "points", [1.0, 1.0], 50.0));
}

// ---------- M8.9: presets ----------

fn preset_names(s: &mut Session) -> Vec<String> {
    let r = run(s, "perspective.presets.list", json!({}));
    r["presets"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect()
}

#[test]
fn built_in_views_apply_by_name_or_type() {
    let mut s = session();
    let names = preset_names(&mut s);
    assert_eq!(&names[..3], ["[1P-Normal View]", "[1P-Low View]", "[1P-High View]"]);
    assert!(names.contains(&"[3P-Normal View]".to_string()));
    let r = run(&mut s, "perspective.presets.list", json!({}));
    assert_eq!(r["presets"].as_array().unwrap().len(), 8);
    assert!(r["presets"].as_array().unwrap().iter().all(|p| p["builtIn"] == json!(true)));
    run(&mut s, "perspective.grid.preset", json!({"name": "[2P-low view]"}));
    let low = grid(&s);
    assert_eq!((low.name.as_str(), low.kind, low.visible), ("[2P-Low View]", 2, true));
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let normal = grid(&s);
    assert_eq!(normal.name, "[2P-Normal View]");
    assert!(low.origin[1] - low.horizon < normal.origin[1] - normal.horizon, "the low view's horizon is nearer the ground");
    assert!(s.execute("perspective.grid.preset", &json!({"name": "[9P-Fisheye]"})).is_err());
    assert!(s.execute("perspective.grid.preset", &json!({})).is_err());
}

#[test]
fn reapplying_the_current_grid_preset_records_no_undo_step() {
    let mut s = session();
    // On a document with no grid defined, a preset defines and shows one: an undo step.
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    assert_eq!(undo_len(&s), 1);
    let g = grid(&s);
    // The same preset again, by type or by name, leaves the grid as it is: no undo step.
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    run(&mut s, "perspective.grid.preset", json!({"name": "[2P-Normal View]"}));
    assert_eq!((grid(&s), undo_len(&s)), (g.clone(), 1));
    // Another active plane, or a hidden grid, is set back without an undo step.
    run(&mut s, "perspective.plane.set", json!({"plane": "ground"}));
    run(&mut s, "perspective.grid.show", json!({"visible": false}));
    assert_ne!(grid(&s), g);
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    assert_eq!((grid(&s), undo_len(&s)), (g, 1));
    // Another preset changes the grid.
    run(&mut s, "perspective.grid.preset", json!({"kind": 3}));
    assert_eq!((grid(&s).kind, undo_len(&s)), (3, 2));
}

#[test]
fn define_grid_with_unchanged_fields_records_no_undo_step() {
    let mut s = session();
    // On a document with no grid defined, `perspective.grid.set` stores the grid: an undo step,
    // and the grid no longer follows the first artboard.
    run(&mut s, "perspective.grid.set", json!({}));
    assert_eq!((run(&mut s, "perspective.grid.get", json!({}))["defined"].clone(), undo_len(&s)), (json!(true), 1));
    // The stored grid's own values, and the whole answer given back, leave it as it is: no undo step.
    let g = grid(&s);
    let answer = run(&mut s, "perspective.grid.set", json!({}));
    run(&mut s, "perspective.grid.set", answer);
    run(&mut s, "perspective.grid.set", json!({"cell": g.cell, "horizon": g.horizon}));
    assert_eq!((grid(&s), undo_len(&s)), (g, 1));
}

#[test]
fn presets_save_rename_delete_and_protect_the_built_in_ones() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 3}));
    run(&mut s, "perspective.grid.define", json!({"angle": 35, "opacity": 30}));
    // Save Grid as Preset: the document's grid under a name, not an undo step.
    let n = undo_len(&s);
    let r = run(&mut s, "perspective.presets.save", json!({"name": "Tower"}));
    assert_eq!((r["name"].clone(), r["created"].clone(), r["definition"]["kind"].clone()), (json!("Tower"), json!(true), json!(3)));
    assert_eq!(undo_len(&s), n);
    let saved = &s.prefs.perspective_presets[0];
    assert!((saved.angle - 35.0).abs() < 1e-9 && saved.opacity == 30.0);
    // A grid with its fields is that preset; changing one makes it custom again.
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    run(&mut s, "perspective.grid.preset", json!({"name": "tower"}));
    assert_eq!(grid(&s).name, "Tower");
    assert!((grid(&s).viewing_angle() - 35.0).abs() < 1e-9);
    run(&mut s, "perspective.grid.define", json!({"opacity": 31}));
    assert_eq!(grid(&s).name, "");
    run(&mut s, "perspective.grid.define", json!({"name": "Tower", "opacity": 30}));
    assert_eq!(grid(&s).name, "Tower");
    // Edit, rename, start from another preset.
    let r = run(&mut s, "perspective.presets.save", json!({"name": "Tower", "newName": "Spire", "gridline": 12}));
    assert_eq!((r["name"].clone(), r["created"].clone()), (json!("Spire"), json!(false)));
    assert_eq!(s.prefs.perspective_presets[0].gridline, 12.0);
    assert_eq!(run(&mut s, "perspective.presets.save", json!({"preset": "[1P-Normal View]"}))["name"], json!("Perspective Preset 1"));
    assert_eq!(s.prefs.perspective_presets[1].kind, 1);
    // Built-in names are protected and names stay unique.
    assert!(s.execute("perspective.presets.save", &json!({"name": "[2P-Normal View]"})).is_err());
    assert!(s.execute("perspective.presets.save", &json!({"name": "Spire", "newName": "[1P-Low View]"})).is_err());
    assert!(s.execute("perspective.presets.save", &json!({"name": "Spire", "newName": "perspective preset 1"})).is_err());
    assert!(s.execute("perspective.presets.save", &json!({"name": "Spire", "angle": 95})).is_err());
    assert!(s.execute("perspective.presets.delete", &json!({"name": "[3P-Low View]"})).is_err());
    assert_eq!(run(&mut s, "perspective.presets.delete", json!({"name": "spire"}))["deleted"], json!("Spire"));
    assert!(s.execute("perspective.presets.delete", &json!({"name": "Spire"})).is_err());
    assert_eq!(preset_names(&mut s).last().unwrap(), "Perspective Preset 1");
}

#[test]
fn presets_export_import_and_live_in_the_preferences() {
    let mut s = session();
    run(&mut s, "perspective.presets.save", json!({"name": "Street", "units": "inches", "gridline": 1, "distance": 8, "horizonHeight": 4}));
    let text = run(&mut s, "perspective.presets.export", json!({"names": ["Street", "[2P-High View]"]}))["data"].as_str().unwrap().to_string();
    assert!(text.contains("vcperspective"));
    let mut t = session();
    let r = run(&mut t, "perspective.presets.import", json!({"data": text}));
    assert_eq!(r["imported"], json!(["Street", "2P-High View"]), "a built-in view comes in as a saved copy");
    assert_eq!(t.prefs.perspective_presets[0], s.prefs.perspective_presets[0]);
    // Again: names in use get a number, or replace.
    assert_eq!(run(&mut t, "perspective.presets.import", json!({"data": text}))["imported"], json!(["Street 2", "2P-High View 2"]));
    assert_eq!(run(&mut t, "perspective.presets.import", json!({"data": text, "replace": true}))["imported"], json!(["Street", "2P-High View"]));
    assert_eq!(t.prefs.perspective_presets.len(), 4);
    // Bad files are refused whole.
    for bad in [
        json!({"data": "{}"}),
        json!({"data": "{\"format\": \"vcprintpresets\", \"presets\": []}"}),
        json!({"data": "{\"format\": \"vcperspective\", \"presets\": [{\"name\": \"ok\"}, {\"name\": \"x\", \"angle\": 120}]}"}),
        json!({"data": "{\"format\": \"vcperspective\", \"presets\": [{\"kind\": \"two\"}]}"}),
        json!({"dataBase64": "%%%"}),
        json!({}),
    ] {
        assert!(t.execute("perspective.presets.import", &bad).is_err(), "{bad}");
    }
    assert_eq!(t.prefs.perspective_presets.len(), 4);
    assert!(Session::new().execute("perspective.presets.export", &json!({})).is_err(), "nothing saved to export");
    // Saved with the preferences; older preferences have none.
    let back: Prefs = serde_json::from_value(serde_json::to_value(&t.prefs).unwrap()).unwrap();
    assert_eq!(back.perspective_presets, t.prefs.perspective_presets);
    assert!(serde_json::from_value::<Prefs>(json!({})).unwrap().perspective_presets.is_empty());
}

/// `names` picks the presets an import adds: in any case, each once, in the order named. A name the
/// file does not have, an empty list and a value that is not a list of names are errors, and
/// nothing is added.
#[test]
fn presets_import_takes_the_named_presets() {
    let mut s = session();
    let names = |s: &Session| s.prefs.perspective_presets.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    let text = json!({"format": "vcperspective", "presets": [{"name": "Street"}, {"name": "[2P-High View]"}, {"name": "Tower"}]}).to_string();
    let r = run(&mut s, "perspective.presets.import", json!({"data": text, "names": ["TOWER", "2p-high view", "tower"]}));
    assert_eq!(r["imported"], json!(["Tower", "2P-High View"]));
    assert_eq!(names(&s), ["Tower", "2P-High View"]);
    for bad in [json!(["Street", "Avenue"]), json!([" "]), json!([]), json!("Street"), json!([5])] {
        assert!(s.execute("perspective.presets.import", &json!({"data": text, "names": bad})).is_err(), "{bad}");
        assert_eq!(names(&s), ["Tower", "2P-High View"], "{bad}");
    }
    run(&mut s, "perspective.presets.import", json!({"data": text, "names": null}));
    assert_eq!(names(&s), ["Tower", "2P-High View", "Street", "2P-High View 2", "Tower 2"]);
    // An export takes the same list.
    for bad in [json!("Street"), json!([5])] {
        assert!(s.execute("perspective.presets.export", &json!({"names": bad})).is_err(), "{bad}");
    }
}

/// A name in `names` takes the preset that has it exactly before one that differs in case, and that
/// one before a built-in view's, whose brackets the name leaves out.
#[test]
fn presets_import_prefers_the_exact_name() {
    let presets = json!([
        {"name": "[1P-Low View]", "gridline": 10},
        {"name": "1p-low view", "gridline": 20},
        {"name": "1P-Low View ", "gridline": 30},
    ]);
    let text = json!({"format": "vcperspective", "presets": presets}).to_string();
    for (name, gridline) in [("1P-Low View", 30.0), ("1p-low view", 20.0), ("1P-LOW VIEW", 20.0), ("[1P-Low View]", 10.0), ("[1p-low view]", 10.0)] {
        let mut s = session();
        run(&mut s, "perspective.presets.import", json!({"data": text, "names": [name]}));
        assert_eq!(s.prefs.perspective_presets.iter().map(|p| p.gridline).collect::<Vec<_>>(), [gridline], "{name}");
    }
}

/// Preset names match in any case with letters outside ASCII too: in an import's `names`, for a name
/// that is taken, and for saving and deleting. Of two saved presets whose names differ only in
/// case, each name finds its own.
#[test]
fn preset_names_match_accented_letters_in_any_case() {
    let mut s = session();
    let names = |s: &Session| s.prefs.perspective_presets.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    let text = json!({"format": "vcperspective", "presets": [{"name": "Rue"}, {"name": "[Étage]"}, {"name": "ÉTAGE"}]}).to_string();
    let r = run(&mut s, "perspective.presets.import", json!({"data": text, "names": ["étage", "[étage]"]}));
    assert_eq!(r["imported"], json!(["ÉTAGE", "Étage 2"]));
    // Without the brackets, when no name matches with them.
    let text = json!({"format": "vcperspective", "presets": [{"name": "[Été]"}]}).to_string();
    assert_eq!(run(&mut s, "perspective.presets.import", json!({"data": text, "names": ["été"]}))["imported"], json!(["Été"]));
    let r = run(&mut s, "perspective.presets.save", json!({"name": "étage", "gridline": 7}));
    assert_eq!((&r["name"], &r["created"]), (&json!("ÉTAGE"), &json!(false)));
    assert!(s.execute("perspective.presets.save", &json!({"name": "été", "newName": "étage"})).is_err());
    assert_eq!(run(&mut s, "perspective.presets.delete", json!({"name": "ÉTAGE 2"}))["deleted"], json!("Étage 2"));
    assert_eq!(names(&s), ["ÉTAGE", "Été"]);
    // Preferences may hold both spellings.
    s.prefs.perspective_presets[1].name = "étage".into();
    assert_eq!(s.perspective_preset("étage").unwrap().name, "étage");
    let r = run(&mut s, "perspective.presets.save", json!({"name": "étage", "newName": "étage", "gridline": 9}));
    assert_eq!(r["name"], json!("étage"));
    assert_eq!(run(&mut s, "perspective.presets.delete", json!({"name": "étage"}))["deleted"], json!("étage"));
    assert_eq!(names(&s), ["ÉTAGE"]);
    // A final sigma is a sigma.
    run(&mut s, "perspective.presets.save", json!({"name": "Δρόμος"}));
    assert_eq!(run(&mut s, "perspective.presets.delete", json!({"name": "ΔΡΌΜΟΣ"}))["deleted"], json!("Δρόμος"));
}

/// An import with `replace` replaces the saved preset that has a name exactly, else the one that has
/// it in any case, so importing a file again adds nothing.
#[test]
fn presets_import_replaces_the_exact_name_first() {
    let presets = json!([{"name": "Étage", "gridline": 10}, {"name": "étage", "gridline": 20}]);
    let p = json!({"data": json!({"format": "vcperspective", "presets": presets}).to_string(), "replace": true});
    let saved = |s: &Session| s.prefs.perspective_presets.iter().map(|p| (p.name.clone(), p.gridline)).collect::<Vec<_>>();
    let mut s = session();
    for _ in 0..2 {
        assert_eq!(run(&mut s, "perspective.presets.import", p.clone())["imported"], json!(["Étage", "Étage"]));
        assert_eq!(saved(&s), [("Étage".into(), 20.0)]);
    }
    // Preferences that hold both spellings.
    let lower = GridDefinition { name: "étage".into(), ..s.prefs.perspective_presets[0].clone() };
    s.prefs.perspective_presets.insert(0, lower);
    assert_eq!(run(&mut s, "perspective.presets.import", p)["imported"], json!(["Étage", "étage"]));
    assert_eq!(saved(&s), [("étage".into(), 20.0), ("Étage".into(), 10.0)]);
}

/// With `replace`, the last of several imported presets of one name stays: the last in the file, or
/// with `names` the last in the order `names` first lists them. A name in `names` imports only the
/// first preset that has it.
#[test]
fn presets_import_keeps_the_last_of_one_name() {
    let presets = json!([{"name": "Street", "gridline": 10}, {"name": "STREET", "gridline": 20}, {"name": "Street", "gridline": 30}]);
    let text = json!({"format": "vcperspective", "presets": presets}).to_string();
    let cases = [(json!(null), 30.0), (json!(["Street"]), 10.0), (json!(["STREET", "Street"]), 10.0), (json!(["Street", "STREET", "Street"]), 20.0)];
    for (names, gridline) in cases {
        let mut s = session();
        run(&mut s, "perspective.presets.import", json!({"data": text, "names": names, "replace": true}));
        assert_eq!(s.prefs.perspective_presets.iter().map(|p| p.gridline).collect::<Vec<_>>(), [gridline], "{names}");
    }
}

/// An export writes only files an import takes: a preset's name is at most 4,000 bytes, with the
/// number a taken name gets, and a file has at most 1,000 presets.
#[test]
fn presets_files_that_are_written_can_be_imported() {
    let mut s = session();
    let long = "é".repeat(2000);
    run(&mut s, "perspective.presets.save", json!({"name": long}));
    let text = run(&mut s, "perspective.presets.export", json!({}))["data"].clone();
    run(&mut s, "perspective.presets.import", json!({"data": text}));
    let numbered = format!("{} 2", "é".repeat(1996));
    assert_eq!(s.prefs.perspective_presets.iter().map(|p| p.name.clone()).collect::<Vec<_>>(), [long.clone(), numbered]);
    let text = run(&mut s, "perspective.presets.export", json!({}))["data"].clone();
    run(&mut session(), "perspective.presets.import", json!({"data": text}));
    // A longer name is not saved, and one saved before is not exported.
    for p in [json!({"name": format!("{long}x")}), json!({"name": long, "newName": format!("{long}x")})] {
        let e = s.execute("perspective.presets.save", &p).unwrap_err().to_string();
        assert!(e.contains("longer than 4000 bytes"), "{e}");
    }
    assert_eq!(s.prefs.perspective_presets.len(), 2);
    s.prefs.perspective_presets[0].name = format!("{long}x");
    let e = s.execute("perspective.presets.export", &json!({})).unwrap_err().to_string();
    assert!(e.contains("longer than 4000 bytes"), "{e}");
    let one = s.prefs.perspective_presets[1].clone();
    s.prefs.perspective_presets[0] = GridDefinition { name: "Steep".into(), angle: 120.0, ..one.clone() };
    let e = s.execute("perspective.presets.export", &json!({})).unwrap_err().to_string();
    assert!(e.contains("`Steep`: the viewing angle"), "{e}");
    s.prefs.perspective_presets = (0..1001).map(|i| GridDefinition { name: format!("P{i}"), ..one.clone() }).collect();
    let e = s.execute("perspective.presets.export", &json!({})).unwrap_err().to_string();
    assert!(e.contains("more than 1000 presets"), "{e}");
    s.prefs.perspective_presets.pop();
    assert_eq!(run(&mut s, "perspective.presets.export", json!({}))["count"], json!(1000));
}

/// Import Perspective Grid Presets refuses a file given as text or as base64 that is over 8 MB.
#[test]
fn presets_import_refuses_a_large_file() {
    let mut s = session();
    let text = format!("{}{}", json!({"format": "vcperspective", "presets": [{"name": "Street"}]}), " ".repeat(8 << 20));
    let encoded = vectorcraft_format::base64_encode(text.as_bytes());
    for p in [json!({"data": text}), json!({"dataBase64": encoded})] {
        let e = s.execute("perspective.presets.import", &p).unwrap_err().to_string();
        assert!(e.contains("larger than 8 MB"), "{e}");
    }
    assert!(s.prefs.perspective_presets.is_empty());
    run(&mut s, "perspective.presets.import", json!({"data": text.trim_end()}));
    assert_eq!(s.prefs.perspective_presets.len(), 1);
}

/// Import Perspective Grid Presets refuses a `replace` given as text or as another value that is not
/// true or false: the saved presets stay as they were. Null is read as the key left out, so the
/// imported presets whose names are taken get a number.
#[test]
fn presets_import_refuses_replace_given_as_text() {
    let mut s = session();
    run(&mut s, "perspective.presets.save", json!({"name": "Street", "gridline": 1}));
    let text = run(&mut s, "perspective.presets.export", json!({}))["data"].as_str().unwrap().to_string();
    let before = s.prefs.perspective_presets.clone();
    for v in not_booleans() {
        refuses_non_boolean(&mut s, "perspective.presets.import", &json!({"data": text, "replace": v}), "replace");
        assert_eq!(s.prefs.perspective_presets, before, "{v}");
    }
    assert_eq!(run(&mut s, "perspective.presets.import", json!({"data": text}))["imported"], json!(["Street 2"]));
    assert_eq!(run(&mut s, "perspective.presets.import", json!({"data": text, "replace": true}))["imported"], json!(["Street"]));
    assert_eq!(s.prefs.perspective_presets.len(), 2);
}

// ---------- M8.10: view options ----------

use craft_geom::Point;
use vectorcraft_tools::distort::perspective::Plane;
use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

fn drag(s: &mut Session, tool: &str, from: Point, to: Point) {
    let v = ViewInfo::default();
    s.select_tool(tool, v).unwrap();
    for (k, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        s.pointer(&PointerEvent::new(k, p.x, p.y), v).unwrap();
    }
}

#[test]
fn view_options_toggle_without_undo_steps_and_survive_presets() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let n = undo_len(&s);
    let g = grid(&s);
    assert!(g.snap && !g.locked && !g.lock_station && !g.rulers, "Snap to Grid is on by default");
    for (id, on) in
        [("perspective.grid.lock", true), ("perspective.grid.lockStation", true), ("perspective.grid.snap", false), ("perspective.grid.rulers", true)]
    {
        assert_eq!(run(&mut s, id, json!({})), json!({"on": on}), "{id} toggles");
    }
    assert_eq!(run(&mut s, "perspective.grid.rulers", json!({"on": true})), json!({"on": true}));
    assert_eq!(undo_len(&s), n);
    run(&mut s, "perspective.grid.preset", json!({"name": "[2P-High View]"}));
    let g = grid(&s);
    assert!(g.locked && g.lock_station && !g.snap && g.rulers, "a preset keeps the view options");
    // Saved with the document.
    let doc = s.doc().unwrap().doc.clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(PerspectiveGrid::from_doc(&back), Some(g));
}

/// The view options are not undo steps, so undo and redo of other steps leave them as they are:
/// Lock Grid, Lock Station Point, Snap to Grid, Show Rulers and whether the grid shows. Undoing a
/// grid definition brings back the old grid with the current view options.
#[test]
fn undo_and_redo_keep_the_view_options() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let old = grid(&s);
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40}));
    run(&mut s, "perspective.grid.preset", json!({"kind": 1}));
    let n = undo_len(&s);
    for (id, on) in
        [("perspective.grid.lock", true), ("perspective.grid.lockStation", true), ("perspective.grid.snap", false), ("perspective.grid.rulers", true)]
    {
        run(&mut s, id, json!({"on": on}));
    }
    run(&mut s, "perspective.grid.show", json!({"visible": false}));
    assert_eq!(undo_len(&s), n);
    let view = |g: &PerspectiveGrid| (g.locked, g.lock_station, g.snap, g.rulers, g.visible);
    let want = (true, true, false, true, false);
    assert_eq!(view(&grid(&s)), want);
    // Undo the one-point preset: the two-point grid comes back with today's view options.
    s.execute("edit.undo", &json!({})).unwrap();
    let g = grid(&s);
    assert_eq!((g.kind, g.vp_left, view(&g)), (old.kind, old.vp_left, want));
    // Undo the rectangle, which left the grid alone.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(view(&grid(&s)), want);
    // An option changed now holds through the redo steps.
    run(&mut s, "perspective.grid.lock", json!({"on": false}));
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    let g = grid(&s);
    assert_eq!((g.kind, view(&g)), (1, (false, true, false, true, false)));
}

/// The view options set on a document whose steps hold no grid yet stay as they are when undo
/// brings back a step without one, and the active plane chosen without an undo step stays too.
#[test]
fn undo_keeps_the_view_options_of_a_grid_no_step_defined() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40}));
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 10, "width": 50, "height": 40}));
    assert!(!s.doc().unwrap().doc.unknown.contains_key(vectorcraft_tools::distort::perspective::DOC_KEY));
    run(&mut s, "perspective.grid.show", json!({"visible": true}));
    run(&mut s, "perspective.grid.lock", json!({"on": true}));
    run(&mut s, "perspective.grid.snap", json!({"on": false}));
    run(&mut s, "perspective.plane.set", json!({"plane": "ground"}));
    let view = |g: &PerspectiveGrid| (g.visible, g.locked, g.snap, g.plane);
    let want = (true, true, false, vectorcraft_tools::distort::perspective::Plane::Ground);
    assert_eq!(view(&grid(&s)), want);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(view(&grid(&s)), want);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(view(&grid(&s)), want);
}

/// A step that changed a view option itself takes it back on undo and sets it again on redo: a
/// preset shows the grid, and a grid definition can lock it.
#[test]
fn undo_takes_back_the_view_options_a_step_changed() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    run(&mut s, "perspective.grid.show", json!({"visible": false}));
    run(&mut s, "perspective.grid.preset", json!({"kind": 1}));
    assert!(grid(&s).visible);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!grid(&s).visible, "the preset showed the grid");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(grid(&s).visible);
    let cell = grid(&s).cell;
    run(&mut s, "perspective.grid.set", json!({"locked": true, "cell": cell + 10.0}));
    assert!(grid(&s).locked);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((grid(&s).locked, grid(&s).cell), (false, cell));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!((grid(&s).locked, grid(&s).cell), (true, cell + 10.0));
    // An option the step left alone and changed after it stays as it is.
    run(&mut s, "perspective.grid.snap", json!({"on": false}));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((grid(&s).locked, grid(&s).snap), (false, false));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!((grid(&s).locked, grid(&s).snap), (true, false));
}

/// Lock Grid, Lock Station Point, Snap to Grid and Show Rulers refuse an `on` given as text or as
/// another value that is not true or false: the grid and the undo history stay as they were. Null is
/// read as the key left out, so it toggles the option.
#[test]
fn view_options_refuse_on_given_as_text() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    run(&mut s, "perspective.grid.lock", json!({"on": true}));
    let before = (grid(&s), undo_len(&s));
    for id in ["perspective.grid.lock", "perspective.grid.lockStation", "perspective.grid.snap", "perspective.grid.rulers"] {
        for v in not_booleans() {
            refuses_non_boolean(&mut s, id, &json!({"on": v}), "on");
            assert_eq!((grid(&s), undo_len(&s)), before, "{id} {v}");
        }
    }
    for (id, on) in [
        ("perspective.grid.lock", false),
        ("perspective.grid.lockStation", true),
        ("perspective.grid.snap", false),
        ("perspective.grid.rulers", true),
    ] {
        assert_eq!(run(&mut s, id, json!({"on": null})), json!({"on": on}), "{id} toggles");
        assert_eq!(run(&mut s, id, json!({"on": on})), json!({"on": on}), "{id} is set");
    }
    assert_eq!(undo_len(&s), before.1);
}

#[test]
fn lock_grid_keeps_the_widgets_still_but_planes_switch() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    run(&mut s, "perspective.grid.lock", json!({"on": true}));
    let g = grid(&s);
    let n = undo_len(&s);
    drag(&mut s, "perspectiveGrid", Point::new(g.vp_left, g.horizon), Point::new(g.vp_left - 50.0, g.horizon));
    assert_eq!((grid(&s).vp_left, undo_len(&s)), (g.vp_left, n));
    let (faces, _) = g.widget(&s.doc().unwrap().doc, 1.0);
    let q = faces[2].1;
    let c = Point::new((q[0].x + q[2].x) / 2.0, (q[0].y + q[2].y) / 2.0);
    drag(&mut s, "perspectiveGrid", c, c);
    assert_eq!(grid(&s).plane, Plane::Ground);
    run(&mut s, "perspective.grid.lock", json!({"on": false}));
    drag(&mut s, "perspectiveGrid", Point::new(g.vp_left, g.horizon), Point::new(g.vp_left - 50.0, g.horizon));
    assert!((grid(&s).vp_left - (g.vp_left - 50.0)).abs() < 1e-6);
}

/// Neither the moves of a handle drag nor its release bring back the plane that was active at the press.
#[test]
fn a_plane_key_during_a_handle_drag_keeps_its_plane() {
    let v = ViewInfo::default();
    for ends in [&[(PointerKind::Drag, 60.0), (PointerKind::Up, 60.0)][..], &[(PointerKind::Up, 60.0)]] {
        let mut s = session();
        run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
        run(&mut s, "perspective.plane.set", json!({"plane": "right"}));
        s.select_tool("perspectiveGrid", v).unwrap();
        let g = grid(&s);
        let send = |s: &mut Session, kind, by: f64| s.pointer(&PointerEvent::new(kind, g.vp_left - by, g.horizon), v).unwrap();
        send(&mut s, PointerKind::Down, 0.0);
        send(&mut s, PointerKind::Drag, 40.0);
        s.tool_key(ToolKey::Digit(2), Mods::default(), v).unwrap();
        for (kind, by) in ends {
            send(&mut s, *kind, *by);
        }
        assert_eq!(grid(&s).plane, Plane::Ground, "{ends:?}");
        assert!(near(grid(&s).vp_left, g.vp_left - 60.0), "{ends:?}");
    }
}

#[test]
fn lock_station_point_swings_the_other_vanishing_point() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let g = grid(&s);
    let st = g.station();
    // Unlocked: only the dragged point moves (the viewing angle stays).
    drag(&mut s, "perspectiveGrid", Point::new(g.vp_left, g.horizon), Point::new(g.vp_left - 60.0, g.horizon));
    assert_eq!(grid(&s).vp_right, g.vp_right);
    s.execute("edit.undo", &json!({})).unwrap();
    run(&mut s, "perspective.grid.lockStation", json!({"on": true}));
    drag(&mut s, "perspectiveGrid", Point::new(g.vp_left, g.horizon), Point::new(g.vp_left - 60.0, g.horizon));
    let n = grid(&s);
    assert!((n.vp_left - (g.vp_left - 60.0)).abs() < 1e-6);
    assert!(n.vp_right < g.vp_right, "the right vanishing point comes in");
    let st2 = n.station();
    assert!((st2.x - st.x).abs() < 1e-6 && (st2.distance - st.distance).abs() < 1e-6, "the viewer stays put");
    assert!(n.viewing_angle() < 45.0);
}

#[test]
fn a_grid_dragged_off_its_preset_reports_no_preset_name() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"name": "[1P-Normal View]"}));
    let name = |s: &mut Session| run(s, "perspective.grid.get", json!({}))["define"]["name"].clone();
    assert_eq!(name(&mut s), json!("[1P-Normal View]"));
    // Moving a plane keeps the definition: still the preset.
    run(&mut s, "perspective.plane.move", json!({"plane": "ground", "by": 50}));
    assert_eq!(name(&mut s), json!("[1P-Normal View]"));
    let g = grid(&s);
    drag(&mut s, "perspectiveGrid", Point::new(g.vp_left, g.horizon), Point::new(g.vp_left - 40.0, g.horizon - 60.0));
    assert!(!near(grid(&s).horizon, g.horizon), "the horizon moved");
    assert_eq!(name(&mut s), json!(""), "a custom grid now");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(name(&mut s), json!("[1P-Normal View]"));
}

#[test]
fn snap_to_grid_lands_drawn_and_moved_art_on_gridlines() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let g = grid(&s);
    let on_line = |v: f64| (v / g.cell - (v / g.cell).round()).abs() < 1e-6;
    // A corner a little off the gridlines (within a quarter cell) is drawn on them.
    let a = g.to_page(Plane::Left, Point::new(2.0 * g.cell + 3.0, g.cell - 2.0)).unwrap();
    let b = g.to_page(Plane::Left, Point::new(4.0 * g.cell - 1.0, 3.0 * g.cell + 4.0)).unwrap();
    let rect = json!({"x": a.x.min(b.x), "y": a.y.min(b.y), "width": (a.x - b.x).abs(), "height": (a.y - b.y).abs()});
    let r = run(&mut s, "perspective.draw", json!({"command": "shape.rectangle", "params": rect, "plane": "left"}));
    let id = NodeId(r["id"].as_u64().unwrap());
    let corners = |s: &Session| -> Vec<Point> {
        let n = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
        n.anchors().map(|(_, _, an)| g.to_plane(Plane::Left, an.p).unwrap()).collect()
    };
    let drawn = corners(&s);
    assert!(drawn.len() == 4 && drawn.iter().all(|q| on_line(q.x) && on_line(q.y)), "{drawn:?}");
    // Moved a cell and a bit: it lands a whole cell over.
    let from = g.to_page(Plane::Left, Point::new(3.0 * g.cell, 2.0 * g.cell)).unwrap();
    let to = g.to_page(Plane::Left, Point::new(4.0 * g.cell + 2.0, 2.0 * g.cell)).unwrap();
    run(&mut s, "perspective.move", json!({"ids": [id.0], "from": [from.x, from.y], "to": [to.x, to.y]}));
    let moved = corners(&s);
    assert!(moved.len() == 4 && moved.iter().all(|q| on_line(q.x) && on_line(q.y)), "{moved:?}");
    // Without snapping it moves exactly.
    let before = corners(&s);
    run(&mut s, "perspective.move", json!({"ids": [id.0], "from": [from.x, from.y], "to": [to.x, to.y], "snap": false}));
    for (p, q) in before.iter().zip(corners(&s)) {
        assert!((q.x - p.x - (g.cell + 2.0)).abs() < 1e-6 && (q.y - p.y).abs() < 1e-6);
    }
}

/// `select: false` on the drawn shape changes only the selection: a shape whose projection
/// reaches past the canvas is refused either way, and the documents stay alike.
#[test]
fn drawing_in_perspective_checks_the_projected_shape_even_when_it_stays_unselected() {
    let objects = |s: &Session| s.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, |c| c.len())).sum::<usize>();
    let start = || {
        let mut s = session();
        run(&mut s, "perspective.grid.preset", json!({"kind": 3}));
        run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
        s
    };
    let (mut selected, mut unselected) = (start(), start());
    let prior = unselected.doc().unwrap().selection.objects.clone();
    let g = grid(&selected);
    let at = [0.5 * (g.vp_left + g.vp_right), g.horizon + 100.0];
    // Toward the far side of the left plane a wide enough rectangle's corner runs off the canvas.
    let draw = |s: &mut Session, width: f64, select: bool| {
        let rect = json!({"x": at[0], "y": at[1], "width": width, "height": 10, "select": select});
        s.execute("perspective.draw", &json!({"command": "shape.rectangle", "params": rect, "plane": "left", "at": at, "snap": false}))
    };
    let out_of_range = |e: &EngineError| e.to_string().contains("coordinates out of range");
    let mut refused = 0;
    for i in 0..5000 {
        let width = 615.0 + 0.002 * f64::from(i);
        match (draw(&mut selected, width, true), draw(&mut unselected, width, false)) {
            (Ok(_), Ok(_)) => {
                assert_eq!(unselected.doc().unwrap().selection.objects, prior, "{width}: the drawn shape stays unselected");
                run(&mut selected, "edit.undo", json!({}));
                run(&mut unselected, "edit.undo", json!({}));
            }
            (Err(a), Err(b)) => {
                assert_eq!(out_of_range(&a), out_of_range(&b), "{width}: {a} / {b}");
                refused += usize::from(out_of_range(&a));
            }
            (a, b) => panic!("{width}: selected {a:?}, unselected {b:?}"),
        }
        assert_eq!((objects(&selected), undo_len(&selected)), (objects(&unselected), undo_len(&unselected)), "{width}");
        assert_eq!(unselected.doc().unwrap().selection.objects, prior, "{width}");
    }
    assert!(refused > 0, "some widths reach past the canvas");
}

/// A drawing in perspective that is refused leaves the document, its selection and its undo and
/// redo steps as they were, whether or not the shape would be selected; one that is kept is one
/// undo step.
#[test]
fn a_refused_drawing_in_perspective_leaves_the_document_and_its_history_as_they_were() {
    let start = || {
        let mut s = session();
        run(&mut s, "perspective.grid.preset", json!({"kind": 3}));
        s
    };
    let mut s = start();
    let g = grid(&s);
    let at = [0.5 * (g.vp_left + g.vp_right), g.horizon + 100.0];
    let draw = |s: &mut Session, width: f64, select: bool| {
        let rect = json!({"x": at[0], "y": at[1], "width": width, "height": 10, "select": select});
        s.execute("perspective.draw", &json!({"command": "shape.rectangle", "params": rect, "plane": "left", "at": at, "snap": false}))
    };
    let out_of_range = |e: &EngineError| e.to_string().contains("coordinates out of range");
    // Toward the far side of the left plane a wide enough rectangle's corner runs off the canvas.
    let mut probe = start();
    let width = (0..5000)
        .map(|i| 615.0 + 0.002 * f64::from(i))
        .find(|&w| match draw(&mut probe, w, true) {
            Ok(_) => {
                run(&mut probe, "edit.undo", json!({}));
                false
            }
            Err(e) => out_of_range(&e),
        })
        .expect("some width reaches past the canvas");

    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "shape.rectangle", json!({"x": 40, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "edit.undo", json!({}));
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        ((*st.doc).clone(), st.selection.objects.clone(), st.history.step(), st.history.undo.len(), st.history.redo.len())
    };
    let before = state(&s);
    assert_eq!(before.4, 1, "a step to redo");
    // Refused before it changes anything, it leaves the revision too: nothing needs redrawing.
    let revision = s.doc().unwrap().revision;
    assert!(s.execute("perspective.draw", &json!({})).is_err());
    assert!(state(&s) == before && s.doc().unwrap().revision == revision, "a bad param changes nothing");
    for select in [true, false] {
        let error = draw(&mut s, width, select).unwrap_err();
        assert!(out_of_range(&error), "{select}: {error}");
        assert!(state(&s) == before, "{select}: the refused drawing left nothing behind");
    }
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, |c| c.len())).sum::<usize>(), 2, "the step kept to redo");

    let kept = state(&s);
    draw(&mut s, 100.0, false).unwrap();
    assert_eq!(undo_len(&s), kept.3 + 1, "one step");
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.as_ref() == &kept.0, "one undo takes the drawing back");
}

#[test]
fn a_perspective_arc_records_easing_only_on_the_drawing() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 3}));
    let g = grid(&s);
    let at = [0.5 * (g.vp_left + g.vp_right), g.horizon + 100.0];
    let id = run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "Original"}))["id"].clone();
    let view = ViewInfo::default();
    s.prefs.real_time_drawing = false;
    s.prefs.ease_arc_ends = true;
    s.select_tool("type", view).unwrap();
    s.set_tool_option("textSelection", &json!({"id": id, "start": 0, "end": "Original".len()}));
    s.tool_text("Pending", view).unwrap();
    let start = s.journal.len();

    let arc = json!({"x1": 0, "y1": 0, "x2": 20, "y2": 10, "slope": 50});
    run(&mut s, "perspective.draw", json!({"command": "shape.arc", "params": arc, "plane": "left", "at": at, "snap": false}));

    let steps = s.journal_for_action(start);
    assert_eq!(steps[0].0, "text.editRange");
    assert!(steps[0].1.get("easeEnds").is_none(), "{steps:?}");
    assert_eq!(steps[1].0, "perspective.draw");
    assert_eq!(steps[1].1["params"]["easeEnds"], true);
}

#[test]
fn grid_overlays_use_the_colours_opacity_and_rulers() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    run(&mut s, "perspective.grid.define", json!({"leftColor": "#102030", "opacity": 20}));
    let ov = s.overlays(ViewInfo::default());
    assert!(ov.iter().any(|o| matches!(o, Overlay::GridLine { color: [0x10, 0x20, 0x30, 51], .. })));
    let labels = |ov: &[Overlay]| ov.iter().filter(|o| matches!(o, Overlay::Label { .. })).count();
    assert_eq!(labels(&ov), 0);
    run(&mut s, "perspective.grid.rulers", json!({"on": true}));
    assert!(labels(&s.overlays(ViewInfo::default())) > 2);
}

#[test]
fn snapped_moves_keep_objects_on_a_plane_together() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let g = grid(&s);
    let rect_at = |s: &mut Session, u: f64, v: f64| {
        let (a, b) = (g.to_page(Plane::Left, Point::new(u, v)).unwrap(), g.to_page(Plane::Left, Point::new(u + g.cell, v + g.cell)).unwrap());
        let p = json!({"x": a.x.min(b.x), "y": a.y.min(b.y), "width": (a.x - b.x).abs(), "height": (a.y - b.y).abs()});
        NodeId(run(s, "perspective.draw", json!({"command": "shape.rectangle", "params": p, "plane": "left"}))["id"].as_u64().unwrap())
    };
    let (a, b) = (rect_at(&mut s, 2.0 * g.cell, g.cell), rect_at(&mut s, 4.0 * g.cell + 7.0, g.cell));
    let left = |s: &Session, id: NodeId| {
        let p = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
        p.anchors().map(|(_, _, an)| g.to_plane(Plane::Left, an.p).unwrap().x).fold(f64::MAX, f64::min)
    };
    let gap = left(&s, b) - left(&s, a);
    let from = g.to_page(Plane::Left, Point::new(3.0 * g.cell, 2.0 * g.cell)).unwrap();
    let to = g.to_page(Plane::Left, Point::new(4.0 * g.cell + 3.0, 2.0 * g.cell)).unwrap();
    run(&mut s, "perspective.move", json!({"ids": [a.0, b.0], "from": [from.x, from.y], "to": [to.x, to.y]}));
    assert!(near(left(&s, b) - left(&s, a), gap), "they move by the same amount");
    assert!(near(left(&s, a), 3.0 * g.cell), "the joint bounds land on a gridline");
}

// ---------- M8.11: grid widgets and the Plane Switching Widget ----------

use vectorcraft_tools::distort::perspective::widget::{WidgetCorner, WidgetPlace};
use vectorcraft_tools::{Mods, ScreenFrame, ToolKey};

/// A 1000 × 700 window at zoom 2 showing the document from (100, 50).
fn screen() -> ScreenFrame {
    ScreenFrame {
        origin: Point::new(100.0, 50.0),
        right: craft_geom::Vec2::new(0.5, 0.0),
        down: craft_geom::Vec2::new(0.0, 0.5),
        size: (1000.0, 700.0),
        bars: (0.0, 0.0),
    }
}

fn windowed() -> ViewInfo {
    ViewInfo { zoom: 2.0, screen: Some(screen()), ..Default::default() }
}

/// The centre of the widget's `plane` face in `view`.
fn face(s: &Session, view: ViewInfo, corner: WidgetCorner, plane: Plane) -> Point {
    let d = &s.doc().unwrap().doc;
    let (faces, (c, _)) = grid(s).widget_at(d, 1.0 / view.zoom, WidgetPlace { screen: view.screen.as_ref(), corner });
    match faces.into_iter().find(|f| f.0 == plane) {
        Some((_, q)) => Point::new((q[0].x + q[1].x + q[2].x + q[3].x) / 4.0, (q[0].y + q[1].y + q[2].y + q[3].y) / 4.0),
        None => c,
    }
}

fn click(s: &mut Session, p: Point, view: ViewInfo) {
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, p.x, p.y), view).unwrap();
    }
}

/// The Eyedropper's press can sample the screen; one on the Plane Switching Widget, one lent to a selection tool with
/// Cmd or Ctrl, and one with another tool cannot.
#[test]
fn only_a_press_the_eyedropper_gets_samples_the_screen() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let view = windowed();
    let on_widget = face(&s, view, WidgetCorner::TopLeft, Plane::Right);
    let press = |p: Point| PointerEvent::new(PointerKind::Down, p.x, p.y);
    let art = Point::new(350.0, 225.0);
    s.select_tool("eyedropper", view).unwrap();
    assert!(s.press_samples_screen(&press(art), view));
    assert!(!s.press_samples_screen(&press(on_widget), view), "the widget takes it");
    let cmd = vectorcraft_tools::Mods { cmd: true, ..Default::default() };
    assert!(!s.press_samples_screen(&press(art).with_mods(cmd), view), "a selection tool takes it");
    s.select_tool("rectangle", view).unwrap();
    assert!(!s.press_samples_screen(&press(art), view));
}

#[test]
fn the_plane_widget_stays_on_screen_and_takes_clicks_with_any_tool() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let view = windowed();
    // In the window's top-left corner, whatever part of the document shows.
    let p = face(&s, view, WidgetCorner::TopLeft, Plane::Right);
    assert!(p.x > 100.0 && p.x < 100.0 + 40.0 && p.y > 50.0 && p.y < 50.0 + 40.0, "{p:?}");
    // The Selection tool's click on it picks the plane and selects nothing.
    s.select_tool("selection", view).unwrap();
    let n = undo_len(&s);
    click(&mut s, p, view);
    assert_eq!(grid(&s).plane, Plane::Right);
    assert!(s.doc().unwrap().selection.is_empty());
    assert_eq!(undo_len(&s), n);
    // A hidden grid takes no clicks; choosing a perspective tool shows it.
    run(&mut s, "perspective.grid.show", json!({"visible": false}));
    let q = face(&s, view, WidgetCorner::TopLeft, Plane::Ground);
    click(&mut s, q, view);
    assert_eq!(grid(&s).plane, Plane::Right);
    s.select_tool("perspectiveSelection", view).unwrap();
    click(&mut s, q, view);
    assert_eq!(grid(&s).plane, Plane::Ground);
    // Perspective Grid Options move it to another corner or hide it.
    assert_eq!(
        run(&mut s, "perspective.widget.options", json!({"position": "bottomRight"})),
        json!({"show": true, "position": "bottomRight", "anchorPoint": true, "gridlineIntersection": true})
    );
    let r = face(&s, view, WidgetCorner::BottomRight, Plane::Left);
    assert!(r.x > 100.0 + 450.0 && r.y > 50.0 + 300.0, "{r:?}");
    click(&mut s, r, view);
    assert_eq!(grid(&s).plane, Plane::Left);
    run(&mut s, "perspective.widget.options", json!({"show": false}));
    let hidden = face(&s, view, WidgetCorner::BottomRight, Plane::Right);
    click(&mut s, hidden, view);
    assert_eq!(grid(&s).plane, Plane::Left, "a hidden widget takes no clicks");
    assert!(s.execute("perspective.widget.options", &json!({"position": "middle"})).is_err());
    assert!(s.execute("perspective.widget.options", &json!({"show": "yes"})).is_err());
}

/// A press on the widget, which the tool does not see, ends a drag whose release never came, and
/// keeps it as one undo step. The press picks its plane, and a tool Cmd lent the drag from is back.
#[test]
fn a_press_on_the_plane_widget_ends_a_drag_whose_release_never_came() {
    for (tool, cmd) in [("selection", false), ("pen", true), ("ellipse", false)] {
        let mut s = session();
        run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
        run(&mut s, "shape.rectangle", json!({"x": 300, "y": 200, "width": 60, "height": 60}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        let view = windowed();
        s.select_tool(tool, view).unwrap();
        let (before, steps) = (s.doc().unwrap().doc.layers.clone(), undo_len(&s));
        for (kind, x) in [(PointerKind::Down, 320.0), (PointerKind::Drag, 340.0), (PointerKind::Drag, 360.0)] {
            s.pointer(&PointerEvent::new(kind, x, x - 100.0).with_mods(Mods { cmd, ..Mods::default() }), view).unwrap();
        }
        assert!(s.in_interaction(), "{tool}: the drag is open");
        let p = face(&s, view, WidgetCorner::TopLeft, Plane::Right);
        click(&mut s, p, view);
        assert_eq!(grid(&s).plane, Plane::Right, "{tool}");
        assert!(!s.in_interaction() && !s.tool_busy(), "{tool}: the drag is over");
        assert_eq!((undo_len(&s), s.tool_id()), (steps + 1, tool), "{tool}");
        assert_ne!(s.doc().unwrap().doc.layers, before, "{tool}: the drag is kept");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc.layers, before, "{tool}: one Undo takes it back");
    }
}

/// A press on the widget whose release never came does not take the drag and the release of the
/// next press.
#[test]
fn a_drag_after_a_widget_press_without_its_release_draws() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let view = windowed();
    s.select_tool("pen", view).unwrap();
    let p = face(&s, view, WidgetCorner::TopLeft, Plane::Right);
    s.pointer(&PointerEvent::new(PointerKind::Down, p.x, p.y), view).unwrap();
    s.select_tool("ellipse", view).unwrap();
    let steps = undo_len(&s);
    for (kind, x) in [(PointerKind::Down, 320.0), (PointerKind::Drag, 340.0), (PointerKind::Drag, 360.0), (PointerKind::Up, 360.0)] {
        s.pointer(&PointerEvent::new(kind, x, x - 100.0), view).unwrap();
    }
    assert_eq!(undo_len(&s), steps + 1, "the ellipse is drawn");
}

/// Typing begun after a press whose release never came is no drag: a click on the widget leaves it
/// open, with its text.
#[test]
fn a_press_on_the_plane_widget_keeps_typing_after_a_lost_release() {
    let mut s = session();
    s.prefs.placeholder_text = false;
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    run(&mut s, "text.create", json!({"x": 300, "y": 220, "text": "XYZ", "size": 20}));
    let view = windowed();
    s.select_tool("type", view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 301.0, 215.0), view).unwrap();
    s.tool_text("abc", view).unwrap();
    let (typed, steps) = (s.doc().unwrap().doc.layers.clone(), undo_len(&s));
    let p = face(&s, view, WidgetCorner::TopLeft, Plane::Right);
    click(&mut s, p, view);
    s.select_tool("selection", view).unwrap();
    assert_eq!(grid(&s).plane, Plane::Right);
    assert_eq!((s.doc().unwrap().doc.layers.clone(), undo_len(&s)), (typed, steps + 1));
}

#[test]
fn the_hide_grid_button_beside_the_plane_widget_hides_the_grid() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    for zoom in [0.5, 2.0] {
        let view = ViewInfo {
            zoom,
            screen: Some(ScreenFrame { right: craft_geom::Vec2::new(1.0 / zoom, 0.0), down: craft_geom::Vec2::new(0.0, 1.0 / zoom), ..screen() }),
            ..Default::default()
        };
        for corner in WidgetCorner::ALL {
            run(&mut s, "perspective.widget.options", json!({"position": corner.id()}));
            for tool in ["perspectiveGrid", "perspectiveSelection"] {
                s.select_tool(tool, view).unwrap();
                assert!(grid(&s).visible, "{tool}: choosing it shows the grid");
                run(&mut s, "perspective.plane.set", json!({"plane": "right"}));
                let d = &s.doc().unwrap().doc;
                let place = WidgetPlace { screen: view.screen.as_ref(), corner };
                let q = grid(&s).hide_button_at(d, 1.0 / view.zoom, place).unwrap();
                let x = Point::new((q[0].x + q[2].x) / 2.0, (q[0].y + q[2].y) / 2.0);
                let dot = face(&s, view, corner, Plane::None);
                let what = format!("{zoom} {corner:?} {tool}");
                // The dot only clears the active plane.
                let n = undo_len(&s);
                click(&mut s, dot, view);
                assert_eq!(grid(&s).plane, Plane::None, "{what}");
                assert!(grid(&s).visible, "{what}");
                // The Hide Grid button hides the grid, with no undo step, and selects nothing.
                click(&mut s, x, view);
                assert!(!grid(&s).visible, "{what}");
                assert_eq!(undo_len(&s), n, "{what}");
                assert!(s.doc().unwrap().selection.is_empty(), "{what}");
                assert!(!s.overlays(view).iter().any(|o| matches!(o, Overlay::GridLine { .. })), "{what}: no grid lines drawn");
                run(&mut s, "perspective.grid.show", json!({"visible": true}));
            }
        }
    }
    // A hidden widget has no Hide Grid button.
    run(&mut s, "perspective.widget.options", json!({"show": false, "position": "topLeft"}));
    let view = windowed();
    let q = grid(&s)
        .hide_button_at(&s.doc().unwrap().doc, 1.0 / view.zoom, WidgetPlace { screen: view.screen.as_ref(), corner: WidgetCorner::TopLeft })
        .unwrap();
    s.select_tool("selection", view).unwrap();
    click(&mut s, Point::new((q[0].x + q[2].x) / 2.0, (q[0].y + q[2].y) / 2.0), view);
    assert!(grid(&s).visible);
}

#[test]
fn direct_selection_leaves_a_mesh_point_under_the_plane_widget_unmarked() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let view = windowed();
    let panned = ViewInfo { screen: Some(ScreenFrame { origin: Point::new(0.0, 50.0), ..screen() }), ..view };
    let p = face(&s, view, WidgetCorner::TopLeft, Plane::Right);
    let rect = run(&mut s, "shape.rectangle", json!({"x": p.x, "y": p.y, "width": 100, "height": 80}));
    run(&mut s, "object.mesh.create", json!({"ids": [rect["id"]], "rows": 1, "cols": 1}));
    s.select_tool("directSelection", view).unwrap();
    let marked = |s: &mut Session, view| {
        s.overlays(view).iter().any(|o| {
            let Overlay::Path { path, .. } = o else { return false };
            // The widget's face outline shares this center, so look for the curved ring.
            near(path.bounding_box().center().distance(p), 0.0) && path.elements().iter().any(|el| matches!(el, craft_geom::PathEl::CurveTo(..)))
        })
    };

    s.pointer(&PointerEvent::new(PointerKind::Move, p.x, p.y), view).unwrap();
    assert!(!marked(&mut s, view), "the visible widget takes priority over the mesh point");
    assert!(!marked(&mut s, panned), "panning under the resting pointer keeps the point unmarked");
    run(&mut s, "perspective.widget.options", json!({"show": false}));
    assert!(marked(&mut s, view), "hiding the widget lets the resting pointer mark the mesh point");
    assert!(!marked(&mut s, panned), "panning clears a visible mark");
    s.pointer(&PointerEvent::new(PointerKind::Move, p.x, p.y), panned).unwrap();
    assert!(marked(&mut s, panned), "a move over the point in the panned view marks it again");
    s.pointer(&PointerEvent::new(PointerKind::Move, p.x, p.y), view).unwrap();
    run(&mut s, "perspective.widget.options", json!({"show": true}));
    assert!(!marked(&mut s, view), "showing the widget hides the mark under the resting pointer");
    run(&mut s, "perspective.grid.show", json!({"visible": false}));
    assert!(marked(&mut s, view), "hiding the grid also hides the widget and lets the point be marked");
    run(&mut s, "perspective.grid.show", json!({"visible": true}));
    assert!(!marked(&mut s, view), "showing the grid brings back the widget and hides the mark");

    click(&mut s, p, view);
    assert_eq!(grid(&s).plane, Plane::Right);
}

#[test]
fn digit_keys_pick_the_plane_while_the_grid_shows() {
    let mut s = session();
    let view = ViewInfo::default();
    assert!(!s.tool_claims_key(ToolKey::Digit(2), view), "no grid shown: the digit is free");
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    for (n, plane) in [(1, Plane::Left), (2, Plane::Ground), (3, Plane::Right), (4, Plane::None)] {
        assert!(s.tool_claims_key(ToolKey::Digit(n), view));
        s.tool_key(ToolKey::Digit(n), Mods::default(), view).unwrap();
        assert_eq!(grid(&s).plane, plane, "key {n}");
    }
    assert!(!s.tool_claims_key(ToolKey::Digit(5), view));
}

#[test]
fn ground_level_points_move_the_whole_grid() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let g = grid(&s);
    let o = Point::new(g.origin[0], g.origin[1]);
    // The left ground-level point sits 24 px from the origin along the left wall's ground line.
    let towards = g.to_page(Plane::Left, Point::new(g.cell, 0.0)).unwrap();
    let gl = o + (towards - o).normalize() * 24.0;
    drag(&mut s, "perspectiveGrid", gl, gl + craft_geom::Vec2::new(30.0, -20.0));
    let n = grid(&s);
    let moved = [n.origin[0] - o.x, n.origin[1] - o.y, n.horizon - g.horizon, n.vp_left - g.vp_left, n.vp_right - g.vp_right];
    for (got, want) in moved.into_iter().zip([30.0, -20.0, -20.0, 30.0, 30.0]) {
        assert!(near(got, want), "{moved:?}");
    }
    assert_eq!((n.cell, n.viewing_angle()), (g.cell, g.viewing_angle()), "the same grid, elsewhere");
    // Shift keeps it on one axis.
    s.execute("edit.undo", &json!({})).unwrap();
    gesture_mods(&mut s, gl, gl + craft_geom::Vec2::new(30.0, -8.0), Mods { shift: true, ..Default::default() });
    let n = grid(&s);
    assert!(near(n.origin[0], o.x + 30.0) && n.origin[1] == o.y && n.horizon == g.horizon);
}

/// A Perspective Grid tool drag with modifiers held.
fn gesture_mods(s: &mut Session, from: Point, to: Point, mods: Mods) {
    let v = ViewInfo::default();
    s.select_tool("perspectiveGrid", v).unwrap();
    for (k, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        s.pointer(&PointerEvent::new(k, p.x, p.y).with_mods(mods), v).unwrap();
    }
}

#[test]
fn extents_cell_size_and_vanishing_points_follow_their_widgets() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let g = grid(&s);
    // The right extent alone.
    let er = g.to_page(Plane::Right, Point::new(g.extent, 0.0)).unwrap();
    let to = g.to_page(Plane::Right, Point::new(g.extent * 0.5, 0.0)).unwrap();
    drag(&mut s, "perspectiveGrid", er, to);
    let n = grid(&s);
    assert!((n.right_extent() - g.extent * 0.5).abs() < 1e-6 && n.extent == g.extent, "{:?} {}", n.extent_right, n.extent);
    assert_eq!(n.domain(Plane::Right).width(), n.right_extent());
    // Alt drags both; Shift goes by whole cells.
    let el = g.to_page(Plane::Left, Point::new(g.extent, 0.0)).unwrap();
    let to = g.to_page(Plane::Left, Point::new(5.3 * g.cell, 0.0)).unwrap();
    gesture_mods(&mut s, el, to, Mods { alt: true, shift: true, ..Default::default() });
    let n = grid(&s);
    assert!((n.extent - 5.0 * g.cell).abs() < 1e-6 && n.extent_right == Some(n.extent));
    // The cell widget: a cell up the line where the planes meet (more cells when they're small).
    let c = g.to_page(Plane::Left, Point::new(0.0, g.cell)).unwrap();
    drag(&mut s, "perspectiveGrid", c, g.to_page(Plane::Left, Point::new(0.0, 40.0)).unwrap());
    assert!((grid(&s).cell - 40.0).abs() < 1e-6, "{}", grid(&s).cell);
    // Shift-dragging a vanishing point keeps the horizon.
    gesture_mods(
        &mut s,
        Point::new(g.vp_right, g.horizon),
        Point::new(g.vp_right + 20.0, g.horizon + 30.0),
        Mods { shift: true, ..Default::default() },
    );
    assert_eq!((grid(&s).vp_right, grid(&s).horizon), (g.vp_right + 20.0, g.horizon));
}

#[test]
fn widget_options_and_the_right_extent_are_saved() {
    let mut s = session();
    run(&mut s, "perspective.widget.options", json!({"position": "Top Right"}));
    let back: Prefs = serde_json::from_value(serde_json::to_value(&s.prefs).unwrap()).unwrap();
    assert_eq!(back.perspective_widget.position, WidgetCorner::TopRight);
    run(&mut s, "perspective.grid.set", json!({"extentRight": 123}));
    let doc = s.doc().unwrap().doc.clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(PerspectiveGrid::from_doc(&back).unwrap().extent_right, Some(123.0));
    assert!(s.execute("perspective.grid.set", &json!({"extentRight": -1})).is_err());
}

#[test]
fn perspective_grid_options_are_a_preference_group() {
    let mut s = session();
    run(&mut s, "prefs.set", json!({"key": "perspectiveWidget", "value": {"position": "bottomLeft"}}));
    assert_eq!(s.prefs.perspective_widget.position, WidgetCorner::BottomLeft);
    assert!(s.prefs.perspective_widget.show, "a partial object keeps the rest");
    assert!(s.execute("prefs.set", &json!({"key": "perspectiveWidget", "value": {"position": "nowhere"}})).is_err());
    run(&mut s, "prefs.reset", json!({}));
    assert_eq!(s.prefs.perspective_widget, Default::default());
}
