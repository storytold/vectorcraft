//! Edit → Edit Colors: Adjust Color Balance modes and the live preview.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::Node;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::tooling::ViewInfo;
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// A selected rectangle filled with `fill`.
fn rect(s: &mut Session, fill: Value) -> NodeId {
    let id = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": fill})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    id
}

fn fill_of(s: &Session, id: NodeId) -> Color {
    s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().color().unwrap()
}

#[test]
fn adjust_balance_modes() {
    let mut s = session();
    let a = rect(&mut s, json!({"c": 20, "m": 40, "y": 0, "k": 10}));
    // CMYK channels on a CMYK colour stay CMYK.
    s.execute("edit.colors.adjustBalance", &json!({"mode": "cmyk", "c": 10, "k": -10})).unwrap();
    let Color::Cmyk { c, m, k, .. } = fill_of(&s, a) else { panic!("kept CMYK") };
    assert!((c - 0.3).abs() < 1e-5 && (m - 0.4).abs() < 1e-5 && k.abs() < 1e-5, "{c} {m} {k}");
    // RGB channels keep the colour's model unless Convert is on.
    s.execute("edit.colors.adjustBalance", &json!({"mode": "rgb", "r": 10})).unwrap();
    assert!(matches!(fill_of(&s, a), Color::Cmyk { .. }));
    s.execute("edit.colors.adjustBalance", &json!({"mode": "rgb", "convert": true})).unwrap();
    assert!(matches!(fill_of(&s, a), Color::Rgb { .. }), "converted to RGB");
    // Gray with Convert makes a grey of the colour darkened by the shift.
    let b = rect(&mut s, json!("#808080"));
    s.execute("edit.colors.adjustBalance", &json!({"mode": "gray", "gray": 20, "convert": true})).unwrap();
    let Color::Gray { k } = fill_of(&s, b) else { panic!("converted to grey") };
    assert!((k - 0.698).abs() < 0.01, "{k}");
    // Mode follows the channels given when it is left out.
    s.execute("edit.colors.adjustBalance", &json!({"gray": -20})).unwrap();
    assert!(matches!(fill_of(&s, b), Color::Gray { .. }));
    assert!(s.execute("edit.colors.adjustBalance", &json!({"mode": "lab"})).is_err());
}

#[test]
fn balance_previews_and_commits_one_step() {
    let mut s = session();
    let a = rect(&mut s, json!("#808080"));
    let undo = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Adjust Colors").unwrap();
    for r in [10, 30, 20] {
        s.preview("edit.colors.adjustBalance", &json!({"mode": "rgb", "r": r})).unwrap();
    }
    assert_eq!(fill_of(&s, a).to_hex(), "#b38080", "each preview starts from the original");
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fill_of(&s, a).to_hex(), "#808080");
}

/// An `objectOnly` paint during an open interaction keeps the remembered colors: the paint it would
/// leave waiting for the commit is not added to Recent Colors when the interaction commits.
#[test]
fn object_only_paint_in_an_interaction_keeps_recent_colors() {
    let mut s = session();
    let a = rect(&mut s, json!("#808080"));
    s.recent_colors.clear();
    let recent = (s.recent_colors.clone(), s.last_solid);
    s.begin_interaction("Adjust Colors").unwrap();
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#ff0000", "objectOnly": true})).unwrap();
    assert_eq!(fill_of(&s, a).to_hex(), "#ff0000");
    s.commit_interaction().unwrap();
    assert_eq!((s.recent_colors.clone(), s.last_solid), recent, "the recent colors are as they were");
}

/// Saturate needs its intensity: a call without one, or with one that is not a number, is an error
/// that changes nothing and records no undo step. A number outside −100..100 counts as its nearest end.
#[test]
fn saturate_needs_a_number_intensity() {
    let mut s = session();
    let a = rect(&mut s, json!("#cc6666"));
    let undo = s.doc().unwrap().history.undo.len();
    for p in [json!({}), json!({"intensity": null})] {
        let e = s.execute("edit.colors.saturate", &p).unwrap_err().to_string();
        assert!(e.contains("missing number `intensity`"), "{p}: {e}");
    }
    let e = s.execute("edit.colors.saturate", &json!({"intensity": "40"})).unwrap_err().to_string();
    assert!(e.contains("`intensity` must be a number, not \"40\""), "{e}");
    assert_eq!(fill_of(&s, a).to_hex(), "#cc6666");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    s.execute("edit.colors.saturate", &json!({"intensity": 100})).unwrap();
    let full = fill_of(&s, a).to_hex();
    assert_ne!(full, "#cc6666");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.execute("edit.colors.saturate", &json!({"intensity": 250})).is_err());
    assert_eq!(fill_of(&s, a).to_hex(), "#cc6666");
    s.replay("edit.colors.saturate", &json!({"intensity": 250})).unwrap();
    assert_eq!(fill_of(&s, a).to_hex(), full, "250 in a saved step counts as 100");
}

/// Saturate at 0 leaves every color as it was: a swatch-linked fill keeps its exact color and its link.
#[test]
fn saturate_keeps_a_color_it_does_not_change() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Sky", "color": "#3a7bd5", "global": true})).unwrap();
    let a = rect(&mut s, json!("#3a7bd5"));
    s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": "Sky"})).unwrap();
    let b = rect(&mut s, json!({"c": 20, "m": 40, "y": 0, "k": 10}));
    let paint = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().clone();
    let (sky, cmyk) = (paint(&s, a), paint(&s, b));
    let v = s.execute("edit.colors.saturate", &json!({"ids": [a.0, b.0], "intensity": 0})).unwrap();
    assert_eq!(v["changed"], 0);
    assert_eq!(paint(&s, a), sky);
    assert_eq!(paint(&s, b), cmyk);
}

/// An Edit Colors pass, a Blend or Recolor Artwork that changes nothing records no undo step, and the
/// step that redo would bring back stays; one that changes a color still records one.
#[test]
fn edit_colors_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    let gray = rect(&mut s, json!("#808080"));
    let a = rect(&mut s, json!("#ff0000"));
    let b = rect(&mut s, json!("#808080"));
    let c = rect(&mut s, json!("#0000ff"));
    s.execute("select.set", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
    s.execute("edit.colors.blendFrontToBack", &json!({})).unwrap();
    // A step for redo to bring back.
    s.execute("edit.colors.invert", &json!({"ids": [a.0]})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let history = |s: &Session| {
        let h = &s.doc().unwrap().history;
        (h.undo.len(), h.redo.len())
    };
    let before = history(&s);
    assert_eq!(before.1, 1, "one step to redo");
    let doc = s.doc().unwrap().doc.clone();
    let cases = [
        ("edit.colors.invert", json!({"fill": false, "stroke": false})),
        ("edit.colors.saturate", json!({"intensity": 0})),
        ("edit.colors.toRGB", json!({})),
        ("edit.colors.adjustBalance", json!({"mode": "rgb", "r": 0})),
        ("edit.colors.blendFrontToBack", json!({})),
        ("recolor.apply", json!({"map": {"#ff0000": "#ff0000"}})),
        // The complement of a gray is the same gray.
        ("paint.complement", json!({"ids": [gray.0], "stroke": false})),
        ("addon.color.filter", json!({"effect": "addon.color.invert", "fill": false, "stroke": false})),
    ];
    for (id, p) in cases {
        let v = s.execute(id, &p).unwrap();
        assert_eq!(v["changed"], 0, "{id}");
        assert_eq!(history(&s), before, "{id}: no undo step, and redo is kept");
        assert_eq!(s.doc().unwrap().doc, doc, "{id}: the document is unchanged");
    }
    s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!(history(&s), (before.0 + 1, 0), "a pass that changes colors is one undo step");
}

/// Adjust Color Balance refuses a channel that is not a number, which it would otherwise read as 0.
#[test]
fn adjust_balance_refuses_a_channel_that_is_not_a_number() {
    let mut s = session();
    let a = rect(&mut s, json!("#808080"));
    let undo = s.doc().unwrap().history.undo.len();
    for p in [
        json!({"mode": "rgb", "r": "40"}),
        json!({"c": "10"}),
        json!({"gray": true}),
        json!({"tint": "5"}),
        json!({"mode": "rgb", "r": 20, "g": null}),
    ] {
        let e = s.execute("edit.colors.adjustBalance", &p).unwrap_err().to_string();
        assert!(e.contains("must be a number"), "{p}: {e}");
    }
    assert_eq!(fill_of(&s, a).to_hex(), "#808080");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    // A channel left out is not changed.
    s.execute("edit.colors.adjustBalance", &json!({"mode": "rgb", "r": 20})).unwrap();
    assert_eq!(fill_of(&s, a).to_hex(), "#b38080");
}

/// The Edit Colors commands refuse a scope switch, `convert` or `mode` of the wrong type, which they
/// would otherwise replace with the default: `{"fill": "false"}` recolored the fills.
#[test]
fn edit_colors_refuse_a_param_of_the_wrong_type() {
    let mut s = session();
    let a = rect(&mut s, json!("#ff0000"));
    let undo = s.doc().unwrap().history.undo.len();
    let cases = [
        ("edit.colors.invert", json!({"fill": "false"}), "`fill` must be true or false"),
        ("edit.colors.toCMY", json!({"includeImages": 1}), "`includeImages` must be true or false"),
        ("edit.colors.toCMYK", json!({"stroke": 0}), "`stroke` must be true or false"),
        ("edit.colors.toGrayscale", json!({"fill": "false"}), "`fill` must be true or false"),
        ("edit.colors.toRGB", json!({"includeImages": "no"}), "`includeImages` must be true or false"),
        ("edit.colors.saturate", json!({"intensity": 50, "includePatterns": 1}), "`includePatterns` must be true or false"),
        ("edit.colors.adjustBalance", json!({"r": 20, "fill": "false"}), "`fill` must be true or false"),
        ("edit.colors.adjustBalance", json!({"tint": 20, "convert": "true"}), "`convert` must be true or false"),
        ("edit.colors.adjustBalance", json!({"tint": 20, "fill": "false"}), "`fill` must be true or false"),
        ("edit.colors.adjustBalance", json!({"mode": 1, "r": 20}), "`mode` must be a string"),
        ("edit.colors.invert", json!({"fill": null}), "`fill` must be true or false"),
    ];
    for (id, p, want) in cases {
        let e = s.execute(id, &p).unwrap_err().to_string();
        assert!(e.contains(want), "{id} {p}: {e}");
    }
    assert_eq!(fill_of(&s, a).to_hex(), "#ff0000");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    // A switch left out takes its default.
    s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!(fill_of(&s, a).to_hex(), "#00ffff");
}

// ---------- meshes, images and patterns ----------

fn mesh_colors(s: &Session, id: NodeId) -> Vec<Color> {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Mesh(m) => m.points.iter().map(|p| p.color).collect(),
        _ => panic!("not a mesh"),
    }
}

/// A selected 1×1 gradient mesh: red, with one green corner.
fn mesh(s: &mut Session) -> NodeId {
    let a = rect(s, json!("#ff0000"));
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": 0, "color": "#00ff00"})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    a
}

#[test]
fn edit_colors_reach_mesh_points() {
    let mut s = session();
    let m = mesh(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("edit.colors.toGrayscale", &json!({})).unwrap();
    let pts = mesh_colors(&s, m);
    assert!(pts.iter().all(|c| matches!(c, Color::Gray { .. })), "a grey mesh: {pts:?}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    s.execute("edit.colors.invert", &json!({"fill": false})).unwrap();
    assert_eq!(mesh_colors(&s, m), pts, "a mesh's points are fill colours");
}

/// Clicking a gradient mesh's point with the Mesh tool or Direct Selection picks it: a solid fill
/// colour then recolours that point alone (#1050).
#[test]
fn a_clicked_mesh_point_takes_the_fill_colour() {
    let mut s = session();
    let m = mesh(&mut s);
    let before = mesh_colors(&s, m);
    let v = ViewInfo::default();
    let click = |s: &mut Session, i: usize| {
        let NodeKind::Mesh(g) = &s.doc().unwrap().doc.node(m).unwrap().kind else { panic!("not a mesh") };
        let q = g.points[i].p;
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, q.x, q.y), v).unwrap();
        }
    };
    // The Mesh tool selects the mesh whose point it clicks.
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("mesh", v).unwrap();
    click(&mut s, 1);
    assert_eq!(s.doc().unwrap().selection.objects, [m]);
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    let after = mesh_colors(&s, m);
    assert_eq!(after[1].to_hex(), "#0000ff", "the clicked point takes the colour");
    assert_eq!((after[0], after[2], after[3]), (before[0], before[2], before[3]), "the other points keep theirs");
    s.select_tool("directSelection", v).unwrap();
    click(&mut s, 2);
    s.execute("paint.setFill", &json!({"color": "#ffff00"})).unwrap();
    let after = mesh_colors(&s, m);
    assert_eq!((after[1].to_hex(), after[2].to_hex()), ("#0000ff".to_string(), "#ffff00".to_string()));
    assert_eq!((after[0], after[3]), (before[0], before[3]));
}

fn mesh_opacities(s: &Session, id: NodeId) -> Vec<f32> {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Mesh(m) => m.points.iter().map(|p| p.opacity).collect(),
        _ => panic!("not a mesh"),
    }
}

/// The Transparency panel's opacity on a clicked mesh point fades that point alone, not the whole
/// object (#4206).
#[test]
fn a_clicked_mesh_point_takes_the_opacity() {
    let mut s = session();
    let m = rect(&mut s, json!("#ff0000"));
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    let v = ViewInfo::default();
    let click = |s: &mut Session, i: usize| {
        let NodeKind::Mesh(g) = &s.doc().unwrap().doc.node(m).unwrap().kind else { panic!("not a mesh") };
        let q = g.points[i].p;
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, q.x, q.y), v).unwrap();
        }
    };
    let object_opacity = |s: &Session| s.doc().unwrap().doc.node(m).unwrap().opacity;
    for (tool, point) in [("mesh", 4), ("directSelection", 4)] {
        s.select_tool(tool, v).unwrap();
        click(&mut s, point);
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("transparency.set", &json!({"opacity": 30})).unwrap();
        let o = mesh_opacities(&s, m);
        assert!((o[4] - 0.3).abs() < 1e-6, "{tool}: the clicked point fades: {o:?}");
        assert!(o.iter().enumerate().all(|(i, a)| i == 4 || *a == 1.0), "{tool}: the other points stay opaque: {o:?}");
        assert_eq!(object_opacity(&s), 1.0, "{tool}: the object stays opaque");
        assert_eq!(s.transparency_info().opacity, Some(30.0), "{tool}: the panel shows the point's opacity");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(mesh_opacities(&s, m).iter().all(|a| *a == 1.0));
    }
    // With no point focused the object takes the opacity.
    s.select_tool("selection", v).unwrap();
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 30})).unwrap();
    assert!((object_opacity(&s) - 0.3).abs() < 1e-6);
    assert!(mesh_opacities(&s, m).iter().all(|a| *a == 1.0));
}

/// Mesh points picked together (Shift-clicks with the Mesh tool, a Direct Selection marquee) all
/// take a solid fill colour and the Transparency panel's opacity, and only they do; the panel
/// shows their opacity, blank when it differs; a drag of one moves them all as one undo step
/// (#4207, #4208, #4170).
#[test]
fn picked_mesh_points_take_the_fill_opacity_and_drag_together() {
    let mut s = session();
    let m = rect(&mut s, json!("#ff0000"));
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    let v = ViewInfo::default();
    let point = |s: &Session, i: usize| {
        let NodeKind::Mesh(g) = &s.doc().unwrap().doc.node(m).unwrap().kind else { panic!("not a mesh") };
        g.points[i].p
    };
    let pointer = |s: &mut Session, kind: PointerKind, q: craft_geom::Point, shift: bool| {
        let mut ev = PointerEvent::new(kind, q.x, q.y);
        ev.mods.shift = shift;
        s.pointer(&ev, v).unwrap();
    };
    let click = |s: &mut Session, i: usize, shift: bool| {
        let q = point(s, i);
        pointer(s, PointerKind::Down, q, shift);
        pointer(s, PointerKind::Up, q, shift);
    };
    let check = |s: &Session, picked: &[usize], hex: &str, opacity: f32, what: &str| {
        let (c, o) = (mesh_colors(s, m), mesh_opacities(s, m));
        for i in 0..c.len() {
            let on = picked.contains(&i);
            assert_eq!(c[i].to_hex() == hex, on, "{what}: point {i} colour {c:?}");
            assert_eq!((o[i] - opacity).abs() < 1e-6, on, "{what}: point {i} opacity {o:?}");
        }
        assert_eq!(s.doc().unwrap().doc.node(m).unwrap().opacity, 1.0, "{what}: the object stays opaque");
    };
    // The Mesh tool: a click, then Shift-clicks add points (and a second one takes one away).
    s.select_tool("mesh", v).unwrap();
    click(&mut s, 1, false);
    for i in [4, 8, 8] {
        click(&mut s, i, true);
    }
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("transparency.set", &json!({"opacity": 40})).unwrap();
    check(&s, &[1, 4], "#0000ff", 0.4, "mesh tool");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step for both points");
    assert_eq!(s.transparency_info().opacity, Some(40.0), "the panel shows the points' opacity");
    s.execute("object.mesh.setPointColor", &json!({"id": m.0, "index": 4, "opacity": 0.9})).unwrap();
    assert_eq!(s.transparency_info().opacity, None, "mixed: blank");
    // Direct Selection: a marquee over the top-left patch picks its four points.
    s.select_tool("directSelection", v).unwrap();
    let corner = point(&s, 0);
    pointer(&mut s, PointerKind::Down, corner - craft_geom::Vec2::new(8.0, 8.0), false);
    let far = point(&s, 4) + craft_geom::Vec2::new(5.0, 5.0);
    pointer(&mut s, PointerKind::Drag, far, false);
    pointer(&mut s, PointerKind::Up, far, false);
    assert_eq!(s.doc().unwrap().selection.objects, [m], "the marquee selects the mesh");
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 20})).unwrap();
    check(&s, &[0, 1, 3, 4], "#00ff00", 0.2, "marquee");
    // A drag of one picked point moves all four by the same offset, in one step.
    let before: Vec<_> = (0..9).map(|i| point(&s, i)).collect();
    let undo = s.doc().unwrap().history.undo.len();
    let d = craft_geom::Vec2::new(4.0, 6.0);
    pointer(&mut s, PointerKind::Down, before[4], false);
    pointer(&mut s, PointerKind::Drag, before[4] + d, false);
    pointer(&mut s, PointerKind::Up, before[4] + d, false);
    for (i, was) in before.iter().enumerate() {
        let want = if [0, 1, 3, 4].contains(&i) { *was + d } else { *was };
        assert!(point(&s, i).distance(want) < 1e-9, "point {i}: {:?} ≠ {want:?}", point(&s, i));
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((0..9).map(|i| point(&s, i)).collect::<Vec<_>>(), before);
}

/// Sample Color into a gradient stop refuses a list of mesh points, which have no stops, and changes nothing. An
/// empty list names none.
#[test]
fn a_sampled_gradient_stop_takes_no_mesh_points() {
    let mut s = session();
    let m = rect(&mut s, json!("#ff0000"));
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    let id = rect(&mut s, json!("#00ff00"));
    s.execute("paint.setFill", &json!({"ids": [id.0], "gradient": {"kind": "linear"}})).unwrap();
    let state = |s: &Session| (s.doc().unwrap().doc.node(id).cloned(), mesh_colors(s, m), s.doc().unwrap().history.undo.len());
    let before = state(&s);
    let sample = |points| json!({"color": "#0000ff", "stroke": false, "ids": [id.0], "stop": 0, "meshPoints": points});
    let refused = s.execute("paint.sampleColor", &sample(json!([{"id": m.0, "points": [1]}]))).unwrap_err().to_string();
    assert!(refused.contains("meshPoints"), "{refused}");
    assert_eq!(state(&s), before);
    s.execute("paint.sampleColor", &sample(json!([]))).unwrap();
    let (now, colors, steps) = state(&s);
    assert_ne!(now, before.0);
    assert_eq!((colors, steps), (before.1, before.2 + 1));
}

/// The journal's step for a color or an opacity on mesh points names them, so it changes the same
/// points when nothing is picked. One for a whole mesh changes the whole mesh when points are
/// picked, and one played on another object changes that object whole.
#[test]
fn a_journaled_paint_of_mesh_points_changes_the_same_points() {
    let mut s = session();
    let m = rect(&mut s, json!("#ff0000"));
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    let pick = json!([{"id": m.0, "index": 1}, {"id": m.0, "index": 4}]);
    let state = |s: &Session| (mesh_colors(s, m), mesh_opacities(s, m), s.doc().unwrap().doc.node(m).unwrap().opacity);
    let plain = state(&s);
    s.execute("paint.setFill", &json!({"color": "#0000ff", "defaultsOnly": true})).unwrap();
    let steps = [
        ("paint.setFill", json!({"color": "#0000ff", "opacity": 40})),
        ("paint.lastColor", json!({"stroke": false})),
        ("paint.sampleColor", json!({"color": "#0000ff", "stroke": false})),
        ("transparency.set", json!({"opacity": 40})),
    ];
    for (command, params) in &steps {
        for (points, listed) in [(&pick, json!([{"id": m.0, "points": [1, 4]}])), (&json!([]), json!([]))] {
            let at = format!("{command} {params} on {points}");
            s.select_tool("mesh", ViewInfo::default()).unwrap();
            s.set_tool_option("meshPoints", points);
            s.execute(command, params).unwrap();
            let changed = state(&s);
            let (recorded, step) = s.journal.last().unwrap().clone();
            assert_eq!((recorded.as_str(), &step["meshPoints"]), (*command, &listed), "{at}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(state(&s), plain, "{at}: undone");
            // The other points are picked now.
            s.set_tool_option("meshPoints", &json!([{"id": m.0, "index": 8}]));
            s.replay(&recorded, &step).unwrap();
            assert_eq!(state(&s), changed, "{at}: played");
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
    let path = rect(&mut s, json!("#ff0000"));
    let step = json!({"color": "#0000ff", "meshPoints": [{"id": m.0, "points": [1]}]});
    s.replay("paint.setFill", &step).unwrap();
    assert_eq!((fill_of(&s, path).to_hex().as_str(), state(&s)), ("#0000ff", plain.clone()));
    // A played step leaves out a listed object that is no mesh or has no such point, as in another document, and
    // changes the picked points when none is left.
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    s.set_tool_option("meshPoints", &json!([{"id": m.0, "index": 8}]));
    for listed in [json!({"id": path.0, "points": [1]}), json!({"id": m.0, "points": [1, 30]})] {
        s.replay("paint.setFill", &json!({"ids": [path.0, m.0], "color": "#00ff00", "meshPoints": [listed]})).unwrap();
        let green: Vec<usize> = mesh_colors(&s, m).iter().enumerate().filter(|(_, c)| c.to_hex() == "#00ff00").map(|(i, _)| i).collect();
        assert_eq!(green, [8], "{listed}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // An opacity goes to the listed points that are left, and to none of the objects.
    let listed = json!([{"id": m.0, "points": [1]}, {"id": path.0, "points": [1]}]);
    s.replay("transparency.set", &json!({"ids": [m.0, path.0], "opacity": 40, "meshPoints": listed})).unwrap();
    let (_, opacities, opacity) = state(&s);
    let faded: Vec<usize> = (0..opacities.len()).filter(|i| opacities[*i] != plain.1[*i]).collect();
    assert_eq!((faded, opacity), (vec![1], plain.2));
    assert!((opacities[1] - 0.4).abs() < 1e-6, "{}", opacities[1]);
    assert_eq!(s.doc().unwrap().doc.node(path).unwrap().opacity, 1.0);
    s.execute("edit.undo", &json!({})).unwrap();
    // Outside a played step, the list names points of the targets.
    for (command, params) in [
        ("paint.setFill", json!({"ids": [path.0], "color": "#0000ff", "meshPoints": [{"id": m.0, "points": [1]}]})),
        ("paint.setFill", json!({"ids": [m.0], "color": "#0000ff", "meshPoints": [{"id": m.0, "points": [9]}]})),
        ("paint.setFill", json!({"ids": [m.0], "none": true, "meshPoints": [{"id": m.0, "points": [1]}]})),
        ("transparency.set", json!({"ids": [m.0, path.0], "opacity": 40, "meshPoints": [{"id": m.0, "points": [1]}]})),
        ("transparency.set", json!({"ids": [m.0], "blend": "multiply", "meshPoints": [{"id": m.0, "points": [1]}]})),
    ] {
        assert!(matches!(s.execute(command, &params), Err(EngineError::BadParams { .. })), "{command} {params}");
    }
    assert_eq!(state(&s), plain);
}

/// The journal's step for a library color or a library swatch on mesh points names them, so it colors the same points
/// when others are picked, and a step for a whole mesh fills the whole mesh. Both commands take a list of points too.
#[test]
fn a_journaled_library_color_on_mesh_points_colors_the_same_points() {
    let mut s = session();
    let lib = s.execute("library.create", &json!({})).unwrap()["id"].clone();
    s.execute("swatch.new", &json!({"name": "Brand", "color": "#00ff00", "spot": true})).unwrap();
    let mut item = |params: Value| s.execute("library.add", &params).unwrap()["name"].clone();
    let plain_color = item(json!({"library": lib, "kind": "fillColor", "color": "#0000ff"}));
    let spot_color = item(json!({"library": lib, "kind": "fillColor", "color": "#00ff00", "swatch": "Brand"}));
    let m = rect(&mut s, json!("#ff0000"));
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    let state = |s: &Session| (mesh_colors(s, m), mesh_opacities(s, m), s.doc().unwrap().doc.node(m).unwrap().appearance.fill_paint());
    let plain = state(&s);
    let colored = |now: &[Color]| (0..now.len()).filter(|i| now[*i] != plain.0[*i]).collect::<Vec<_>>();
    let steps = [
        ("library.use", json!({"library": lib, "kind": "fillColor", "item": plain_color})),
        ("library.use", json!({"library": lib, "kind": "fillColor", "item": spot_color})),
        ("swatch.library.add", json!({"library": "web-safe-216", "names": ["#FF6600"], "apply": "fill"})),
    ];
    let pick = json!([{"id": m.0, "index": 1}, {"id": m.0, "index": 4}]);
    for (command, params) in &steps {
        for (points, listed, takes) in [(&pick, json!([{"id": m.0, "points": [1, 4]}]), vec![1, 4]), (&json!([]), json!([]), vec![])] {
            let at = format!("{command} {params} on {points}");
            s.select_tool("mesh", ViewInfo::default()).unwrap();
            s.set_tool_option("meshPoints", points);
            s.execute(command, params).unwrap();
            let changed = state(&s);
            assert_eq!(colored(&changed.0), takes, "{at}");
            assert_eq!(changed.2 == plain.2, !takes.is_empty(), "{at}: the fill of the mesh object");
            let (recorded, step) = s.journal.last().unwrap().clone();
            assert_eq!((recorded.as_str(), &step["meshPoints"]), (*command, &listed), "{at}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(state(&s), plain, "{at}: undone");
            // The other points are picked now.
            s.set_tool_option("meshPoints", &json!([{"id": m.0, "index": 8}]));
            s.replay(&recorded, &step).unwrap();
            assert_eq!(state(&s), changed, "{at}: played");
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let mut listed = params.clone();
        listed["meshPoints"] = json!([{"id": m.0, "points": [2]}]);
        s.execute(command, &listed).unwrap();
        assert_eq!(colored(&state(&s).0), [2], "{command} {listed}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // A list that the command can't use is refused before a swatch comes into the document.
    let before = s.doc().unwrap().history.undo.len();
    let points = json!([{"id": m.0, "points": [1]}]);
    let placed = json!({"path": "missing.svg", "name": "Mark"});
    for (command, params) in [
        ("library.use", json!({"kind": "graphic", "place": "linked", "recorded": placed, "meshPoints": points})),
        ("library.use", json!({"library": lib, "kind": "fillColor", "item": plain_color, "meshPoints": [{"id": m.0, "index": 1, "anchors": [2]}]})),
        ("library.use", json!({"library": lib, "kind": "fillColor", "item": plain_color, "to": "stroke", "meshPoints": points})),
        ("library.use", json!({"library": lib, "kind": "fillColor", "item": plain_color, "meshPoints": [{"id": m.0, "points": [9]}]})),
        ("swatch.library.add", json!({"library": "web-safe-216", "names": ["#FF6600"], "meshPoints": points})),
        ("swatch.library.add", json!({"library": "metallic-gradients", "names": ["Gold"], "apply": "fill", "meshPoints": points})),
        ("swatch.library.add", json!({"library": "web-safe-216", "names": ["#FF6600"], "apply": "fill", "meshPoints": [{"id": m.0, "points": [9]}]})),
    ] {
        let refused = s.execute(command, &params);
        assert!(matches!(&refused, Err(EngineError::BadParams { cmd, .. }) if cmd == command), "{command} {params}: {refused:?}");
    }
    let st = s.doc().unwrap();
    assert_eq!((state(&s), st.history.undo.len()), (plain.clone(), before));
    assert!(st.doc.swatch("#FF6600").is_none() && st.doc.swatch("Gold").is_none());
}

#[test]
fn blend_moves_a_mesh_to_the_blended_colour() {
    let mut s = session();
    let left = rect(&mut s, json!("#000000"));
    let m = mesh(&mut s);
    s.execute("object.transform", &json!({"ids": [m.0], "matrix": [1, 0, 0, 1, 100, 0]})).unwrap();
    let right = rect(&mut s, json!("#ffffff"));
    s.execute("object.transform", &json!({"ids": [right.0], "matrix": [1, 0, 0, 1, 200, 0]})).unwrap();
    s.execute("select.set", &json!({"ids": [left.0, m.0, right.0]})).unwrap();
    let before = mesh_colors(&s, m);
    s.execute("edit.colors.blendHorizontally", &json!({})).unwrap();
    let after = mesh_colors(&s, m);
    let mean = |cs: &[Color]| cs.iter().map(|c| c.to_rgb().iter().sum::<f32>() / 3.0).sum::<f32>() / cs.len() as f32;
    assert!((mean(&after) - 0.5).abs() < 0.03, "{}", mean(&after));
    assert_ne!(after[0], after[1], "the shading is kept");
    assert_ne!(before, after);
}

/// `f` with ProPhoto RGB as the working RGB space.
fn in_prophoto<R>(f: impl FnOnce() -> R) -> R {
    use vectorcraft_color::cms;
    let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), f)
}

/// `c` shows as the display color `want`, to one color level.
fn shows(c: Color, want: [f32; 3], what: &str) {
    let got = c.to_rgb();
    assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1.0 / 255.0), "{what}: {c:?} shows {got:?}, not {want:?}");
}

/// Under a working RGB space other than sRGB, Convert to RGB keeps what a color shows, and
/// Saturate and Adjust Colors show the change they make to the color shown.
#[test]
fn edit_colors_change_what_a_color_shows_under_a_wide_working_space() {
    in_prophoto(|| {
        let mut s = session();
        let a = rect(&mut s, json!("#000000"));
        for c in [Color::cmyk(0.2, 0.5, 0.3, 0.1), Color::gray(0.4), Color::lab(60.0, 30.0, 20.0), Color::rgb(0.5, 0.3, 0.4)] {
            let shown = c.to_rgb();
            let [h, sat, v] = c.to_hsb();
            let [r, g, b] = shown;
            let mut run = |cmd: &str, p: Value| {
                s.edit("Fill", |d, _| {
                    d.node_mut(a).unwrap().appearance.set_fill(Paint::solid(c));
                    Ok(())
                })
                .unwrap();
                s.execute(cmd, &p).unwrap();
                fill_of(&s, a)
            };
            let rgb = run("edit.colors.toRGB", json!({}));
            assert!(matches!(rgb, Color::Rgb { .. }));
            shows(rgb, shown, "Convert to RGB");
            let warmer = [r + 0.1, g, b - 0.1];
            shows(run("edit.colors.adjustBalance", json!({"r": 10, "b": -10, "convert": true})), warmer, "Adjust Colors, converting to RGB");
            // Adjust Colors keeps a profile-free CMYK or Gray, which shows through its own profile, and
            // `a_cmyk_color_saturates_and_inverts_through_the_document_profile` checks Saturate's inks.
            if matches!(c, Color::Rgb { .. } | Color::Lab { .. }) {
                shows(run("edit.colors.adjustBalance", json!({"r": 10, "b": -10})), warmer, "Adjust Colors");
                shows(run("edit.colors.saturate", json!({"intensity": -50})), vectorcraft_color::hsb_to_rgb([h, sat * 0.5, v]), "Saturate");
            }
        }
    });
}

/// Saturate and Invert Colors separate a changed CMYK color through the CMYK profile, also a spot
/// swatch's, which a changed color no longer links to. Black ink alone has no saturation to change
/// and inverts to black ink alone.
#[test]
fn a_cmyk_color_saturates_and_inverts_through_the_document_profile() {
    use vectorcraft_color::cms;
    let settings = cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() };
    let profiles = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
    cms::with_active(profiles.clone(), || {
        let mut s = session();
        let ink = Color::cmyk(0.2, 0.5, 0.3, 0.1);
        let numbers = json!({"c": 20, "m": 50, "y": 30, "k": 10});
        s.execute("swatch.new", &json!({"name": "Spot Ink", "color": numbers, "spot": true})).unwrap();
        let plain = rect(&mut s, numbers);
        let spot = rect(&mut s, json!("#000000"));
        s.execute("paint.setFill", &json!({"ids": [spot.0], "swatch": "Spot Ink"})).unwrap();
        let black = rect(&mut s, json!({"c": 0, "m": 0, "y": 0, "k": 75}));
        s.execute("select.set", &json!({"ids": [plain.0, spot.0, black.0]})).unwrap();
        let paint = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().clone();
        let separated = |shown: [f32; 3]| {
            let [c, m, y, k] = profiles.srgb_to_cmyk(shown, cms::Intent::RelativeColorimetric);
            Paint::solid(Color::cmyk(c, m, y, k))
        };
        let [h, sat, v] = ink.to_hsb();
        let faded = separated(vectorcraft_color::hsb_to_rgb([h, sat * 0.5, v]));
        let own = paint(&s, black);
        s.execute("edit.colors.saturate", &json!({"intensity": -50})).unwrap();
        assert_eq!([paint(&s, plain), paint(&s, spot)], [faded.clone(), faded], "Saturate");
        assert_eq!(paint(&s, black), own, "Saturate leaves black ink alone as it is");
        s.execute("edit.undo", &json!({})).unwrap();
        let inverse = separated(ink.to_rgb().map(|v| 1.0 - v));
        s.execute("edit.colors.invert", &json!({})).unwrap();
        assert_eq!([paint(&s, plain), paint(&s, spot)], [inverse.clone(), inverse], "Invert Colors");
        assert_eq!(fill_of(&s, black), Color::cmyk(0.0, 0.0, 0.0, 0.25), "black ink alone inverts as a gray's ink does");
        // A trace of cyan beside full black, as in scanned text, stays about black ink alone.
        let text = rect(&mut s, json!({"c": 1, "m": 0, "y": 0, "k": 100}));
        s.execute("edit.colors.saturate", &json!({"intensity": 50})).unwrap();
        let [c, m, y, k] = fill_of(&s, text).to_cmyk();
        assert!(c.max(m).max(y) < 0.15 && k > 0.85, "{c} {m} {y} {k}");
    });
}

/// Adjust Colors moves the red, green and blue a CMYK color shows and stores the inks of the new
/// look through the CMYK profile. Black ink alone stays that when all three move alike.
#[test]
fn adjust_colors_in_rgb_separates_a_cmyk_color_through_the_profile() {
    use vectorcraft_color::cms;
    let settings = cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() };
    let profiles = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
    cms::with_active(profiles.clone(), || {
        let mut s = session();
        let plain = rect(&mut s, json!({"c": 20, "m": 50, "y": 30, "k": 10}));
        let [r, g, b] = fill_of(&s, plain).to_rgb();
        s.execute("edit.colors.adjustBalance", &json!({"r": 10, "b": -10})).unwrap();
        let [c, m, y, k] = profiles.srgb_to_cmyk([r + 0.1, g, b - 0.1], cms::Intent::RelativeColorimetric);
        assert_eq!(fill_of(&s, plain), Color::cmyk(c, m, y, k));
        let black = rect(&mut s, json!({"c": 0, "m": 0, "y": 0, "k": 60}));
        s.execute("edit.colors.adjustBalance", &json!({"r": 10, "g": 10, "b": 10})).unwrap();
        let lighter = fill_of(&s, black);
        assert!(lighter.black_ink().is_some_and(|k| k > 0.3 && k < 0.57), "{lighter:?}");
    });
}

/// A selected row of three rectangles filled with `colors`, left to right, in a CMYK document.
fn cmyk_row(colors: [Color; 3]) -> (Session, [NodeId; 3]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200, "colorMode": "cmyk"})).unwrap();
    let ids = [0.0, 100.0, 200.0].map(|x| {
        let id = rect(&mut s, json!("#000000"));
        s.execute("object.transform", &json!({"ids": [id.0], "matrix": [1, 0, 0, 1, x, 0]})).unwrap();
        id
    });
    s.edit("Fills", |d, _| {
        for (id, color) in ids.into_iter().zip(colors) {
            d.node_mut(id).unwrap().appearance.set_fill(Paint::solid(color));
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
    (s, ids)
}

/// In a CMYK document, a Blend between ends of different color models mixes the inks the color
/// settings give both. Between black ink alone and an RGB white it stays black ink alone.
#[test]
fn a_blend_of_mixed_color_models_mixes_the_inks_of_the_color_settings() {
    let (cyan, blue) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::rgb8(51, 102, 153));
    let (mut s, [_, middle, _]) = cmyk_row([cyan, Color::WHITE, blue]);
    s.execute("edit.colors.blendHorizontally", &json!({})).unwrap();
    let Color::Cmyk { c, m, y, k } = fill_of(&s, middle) else { panic!("not CMYK") };
    for ((got, from), to) in [c, m, y, k].into_iter().zip(cyan.inks()).zip(blue.inks()) {
        assert!((got - (from + to) / 2.0).abs() < 1e-4, "{got}, not halfway from {from} to {to}");
    }

    let (mut s, [_, middle, _]) = cmyk_row([Color::cmyk(0.0, 0.0, 0.0, 1.0), cyan, Color::WHITE]);
    s.execute("edit.colors.blendHorizontally", &json!({})).unwrap();
    let [c, m, y, k] = fill_of(&s, middle).to_cmyk();
    assert!(c.max(m).max(y) < 0.01 && (k - 0.5).abs() < 0.01, "{c} {m} {y} {k}");
}

/// Blend separates the moved points of a CMYK gradient mesh through the CMYK profile.
#[test]
fn blend_separates_the_points_of_a_cmyk_mesh() {
    use vectorcraft_color::cms;
    let mut s = session();
    let left = rect(&mut s, json!("#404040"));
    let m = mesh(&mut s);
    s.execute("object.transform", &json!({"ids": [m.0], "matrix": [1, 0, 0, 1, 100, 0]})).unwrap();
    let right = rect(&mut s, json!("#c0c0c0"));
    s.execute("object.transform", &json!({"ids": [right.0], "matrix": [1, 0, 0, 1, 200, 0]})).unwrap();
    let points = [Color::cmyk(0.4, 0.3, 0.1, 0.0), Color::cmyk(0.2, 0.4, 0.1, 0.0), Color::cmyk(0.3, 0.3, 0.3, 0.0), Color::cmyk(0.2, 0.3, 0.4, 0.1)];
    s.edit("Points", |d, _| {
        let NodeKind::Mesh(mesh) = &mut d.node_mut(m).unwrap().kind else { panic!("not a mesh") };
        for (p, c) in mesh.points.iter_mut().zip(points) {
            p.color = c;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [left.0, m.0, right.0]})).unwrap();
    let before = points.map(|c| c.to_rgb());
    let mean = [0, 1, 2].map(|i| before.iter().map(|c| c[i]).sum::<f32>() / 4.0);
    s.execute("edit.colors.blendHorizontally", &json!({})).unwrap();
    let after = mesh_colors(&s, m);
    assert_eq!(after.len(), before.len());
    for (got, was) in after.into_iter().zip(before) {
        // Halfway from 0x40 to 0xc0.
        let shown = [0, 1, 2].map(|i| (was[i] + 128.0 / 255.0 - mean[i]).clamp(0.0, 1.0));
        let want = cms::active().srgb_to_cmyk(shown, cms::Intent::RelativeColorimetric);
        let Color::Cmyk { c, m, y, k } = got else { panic!("not CMYK: {got:?}") };
        for (a, b) in [c, m, y, k].into_iter().zip(want) {
            assert!((a - b).abs() < 0.01, "{got:?}, not {want:?}");
        }
    }
}

/// Convert to Grayscale, a gradient stop's grayscale mode and the Color panel's conversion give a
/// color the same gray: the one of its L*.
#[test]
fn every_conversion_to_gray_gives_the_same_ink() {
    // sRGB red has L* 54.3, a gray of 49.1% ink.
    let red_ink = |c: Color, what: &str| {
        let Color::Gray { k } = c else { panic!("{what}: not Gray: {c:?}") };
        assert!((k - 0.491).abs() < 0.002, "{what}: {k}");
    };
    let mut s = session();
    let a = rect(&mut s, json!("#ff0000"));
    let panel = s.execute("color.convert", &json!({"color": "#ff0000", "to": "gray"})).unwrap();
    s.execute("edit.colors.toGrayscale", &json!({"stroke": false})).unwrap();
    red_ink(fill_of(&s, a), "Convert to Grayscale");
    let b = rect(&mut s, json!("#0000ff"));
    s.execute("paint.editGradient", &json!({"ids": [b.0], "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#ffffff"}]})).unwrap();
    s.execute("paint.editGradient", &json!({"ids": [b.0], "stop": {"index": 0, "colorMode": "grayscale"}})).unwrap();
    let Paint::Gradient(g) = s.doc().unwrap().doc.node(b).unwrap().appearance.fill_paint() else { panic!("a gradient") };
    red_ink(g.gradient.stops[0].color, "a stop's grayscale mode");
    let k = panel["values"][0].as_f64().unwrap();
    assert!((k - 0.491).abs() < 0.002, "color.convert: {panel}");
    let image = image_of(&mut s, [[255, 0, 0, 255]; 4]);
    s.execute("edit.colors.toGrayscale", &json!({})).unwrap();
    // 50.9% of 255.
    assert_eq!(pixels(&s, image)[0], [130, 130, 130, 255], "an image's pixels");
}

/// Under a working RGB space other than sRGB, Blend moves a mesh's shown average to the blended
/// color, its points' shown colors by the same amount.
#[test]
fn blend_moves_a_mesh_by_what_it_shows_under_a_wide_working_space() {
    in_prophoto(|| {
        let mut s = session();
        let left = rect(&mut s, json!("#404040"));
        let m = mesh(&mut s);
        s.execute("object.transform", &json!({"ids": [m.0], "matrix": [1, 0, 0, 1, 100, 0]})).unwrap();
        let right = rect(&mut s, json!("#808080"));
        s.execute("object.transform", &json!({"ids": [right.0], "matrix": [1, 0, 0, 1, 200, 0]})).unwrap();
        let points = [Color::rgb(0.5, 0.4, 0.4), Color::rgb(0.4, 0.5, 0.4), Color::rgb(0.4, 0.4, 0.5), Color::rgb(0.45, 0.45, 0.4)];
        s.edit("Points", |d, _| {
            let NodeKind::Mesh(mesh) = &mut d.node_mut(m).unwrap().kind else { panic!("not a mesh") };
            for (p, c) in mesh.points.iter_mut().zip(points) {
                p.color = c;
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [left.0, m.0, right.0]})).unwrap();
        let blended = vectorcraft_doc::live::lerp_color(&fill_of(&s, left), &fill_of(&s, right), 0.5).to_rgb();
        let before = points.map(|c| c.to_rgb());
        let mean = [0, 1, 2].map(|i| before.iter().map(|c| c[i]).sum::<f32>() / 4.0);
        s.execute("edit.colors.blendHorizontally", &json!({})).unwrap();
        let after = mesh_colors(&s, m);
        assert_eq!(after.len(), before.len());
        for (c, was) in after.into_iter().zip(before) {
            shows(c, [0, 1, 2].map(|i| was[i] + blended[i] - mean[i]), "a point");
        }
    });
}

/// Convert to Grayscale reads an untagged image's pixels as the display colors they are, so the
/// grays stay the same under a working RGB space other than sRGB.
#[test]
fn image_grays_do_not_depend_on_the_working_space() {
    let grays = || {
        let mut s = session();
        let id = image_of(&mut s, [[200, 100, 50, 255], [20, 180, 90, 255], [60, 60, 200, 255], [128, 128, 128, 255]]);
        s.execute("edit.colors.toGrayscale", &json!({})).unwrap();
        pixels(&s, id)
    };
    let (want, got) = (grays(), in_prophoto(grays));
    assert_eq!((got.len(), want.len()), (4, 4));
    for (g, w) in got.iter().zip(&want) {
        assert!((0..4).all(|i| g[i].abs_diff(w[i]) <= 1), "{got:?}, not {want:?}");
    }
}

/// A 2×2 RGBA image as a PNG.
fn png(px: [[u8; 4]; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_raw(2, 2, px.concat()).unwrap();
    let mut out = Vec::new();
    {
        let __dyn: image::DynamicImage = img.into();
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
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

fn pixels(s: &Session, id: NodeId) -> Vec<[u8; 4]> {
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("not an image") };
    craft_image_codecs::decode(&d.images[&im.key].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8()
        .pixels()
        .map(|p| p.0)
        .collect()
}

/// A selected embedded 2×2 image.
fn image_node(s: &mut Session) -> NodeId {
    image_of(s, [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 128]])
}

/// A selected embedded 2×2 image of the pixels `px`.
fn image_of(s: &mut Session, px: [[u8; 4]; 4]) -> NodeId {
    place_blob(s, vectorcraft_doc::ImageBlob::png(png(px)))
}

/// A selected embedded 2×2 CMYK image of the inks `inks` (C, M, Y and K bytes per pixel).
fn cmyk_image_of(s: &mut Session, inks: [[u8; 4]; 4]) -> NodeId {
    let inks = vectorcraft_doc::cmyk::Inks::new(2, 2, inks.concat()).unwrap();
    place_blob(s, vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap())
}

/// A selected embedded 2×2 image of `blob`.
fn place_blob(s: &mut Session, blob: vectorcraft_doc::ImageBlob) -> NodeId {
    s.edit("Place", |d, sel| {
        d.images.insert("pic".into(), blob);
        let id = d.alloc_id();
        let im = vectorcraft_doc::ImageObject {
            key: "pic".into(),
            width: 2,
            height: 2,
            xf: Default::default(),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

#[test]
fn invert_recolours_an_embedded_image() {
    let mut s = session();
    let id = image_node(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!(r["changed"], 1);
    assert_eq!(pixels(&s, id), [[0, 255, 255, 255], [255, 0, 255, 255], [255, 255, 0, 255], [0, 0, 0, 128]], "inverted, alpha kept");
    let d = &s.doc().unwrap().doc;
    assert!(d.images.contains_key("pic"), "the original image stays for undo and other objects");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pixels(&s, id)[0], [255, 0, 0, 255]);
    // Without images, nothing changes.
    let r = s.execute("edit.colors.invert", &json!({"includeImages": false})).unwrap();
    assert_eq!(r["changed"], 0);
    // Recolor maps exact pixel colours.
    s.execute("recolor.apply", &json!({"map": {"#ff0000": "#000000"}})).unwrap();
    assert_eq!(pixels(&s, id)[..2], [[0, 0, 0, 255], [0, 255, 0, 255]]);
}

/// The key of image object `id`'s blob.
fn image_key(s: &Session, id: NodeId) -> String {
    let NodeKind::Image(im) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("not an image") };
    im.key.clone()
}

/// Convert to Grayscale stores an image with one color channel, alpha kept (#5632).
#[test]
fn convert_to_grayscale_stores_an_image_as_grayscale() {
    let mut s = session();
    let id = image_node(&mut s);
    let r = s.execute("edit.colors.toGrayscale", &json!({})).unwrap();
    assert_eq!(r["changed"], 1);
    let key = image_key(&s, id);
    let source = s.doc().unwrap().doc.images[&key].gray_source();
    assert!(source.is_some_and(|g| g.alpha && !g.one_bit), "a grayscale file with alpha: {source:?}");
    let gray = |hex: &str| Color::from_hex(hex).unwrap().in_model(vectorcraft_color::cms::Model::Gray).to_rgba8(1.0)[0];
    let (r_, g_, b_, w) = (gray("#ff0000"), gray("#00ff00"), gray("#0000ff"), gray("#ffffff"));
    assert_eq!(pixels(&s, id), [[r_, r_, r_, 255], [g_, g_, g_, 255], [b_, b_, b_, 255], [w, w, w, 128]]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pixels(&s, id)[0], [255, 0, 0, 255], "one undo step restores the color image");
    s.execute("edit.redo", &json!({})).unwrap();
    // An image that is already grayscale has nothing to convert.
    let again = s.execute("edit.colors.toGrayscale", &json!({})).unwrap();
    assert_eq!(again["changed"], 0);
    assert_eq!(image_key(&s, id), key);
}

/// An RGB image whose pixels are all neutral still becomes a one-channel image (#5632).
#[test]
fn convert_to_grayscale_stores_a_neutral_rgb_image_as_grayscale() {
    let mut s = session();
    let id = image_of(&mut s, [[255, 255, 255, 255], [0, 0, 0, 255], [255, 255, 255, 255], [0, 0, 0, 255]]);
    let r = s.execute("edit.colors.toGrayscale", &json!({})).unwrap();
    assert_eq!(r["changed"], 1);
    let source = s.doc().unwrap().doc.images[&image_key(&s, id)].gray_source();
    assert!(source.is_some_and(|g| !g.alpha), "an opaque image has no alpha channel: {source:?}");
}

/// Select All leaves a hidden neutral RGB image out of Convert to Grayscale, which would change it.
#[test]
fn a_hidden_neutral_rgb_image_counts_as_not_converted() {
    let mut s = session();
    let hidden = image_of(&mut s, [[255, 255, 255, 255], [0, 0, 0, 255], [255, 255, 255, 255], [0, 0, 0, 255]]);
    s.execute("layer.setProps", &json!({"ids": [hidden.0], "visible": false})).unwrap();
    rect(&mut s, json!("#ff0000"));
    s.execute("select.all", &json!({})).unwrap();
    let r = s.execute("edit.colors.toGrayscale", &json!({})).unwrap();
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 1}), "{r}");
}

/// Adjust Colors converting to gray stores an image with one channel; without Convert it keeps
/// the image's RGB (#5632).
#[test]
fn adjust_colors_converting_to_gray_stores_an_image_as_grayscale() {
    let source = |convert: bool| {
        let mut s = session();
        let id = image_node(&mut s);
        s.execute("edit.colors.adjustBalance", &json!({"mode": "gray", "gray": 10, "convert": convert})).unwrap();
        s.doc().unwrap().doc.images[&image_key(&s, id)].gray_source()
    };
    assert!(source(true).is_some(), "converted to gray");
    assert!(source(false).is_none(), "the colors keep their model");
}

/// The inks of image object `id`, `None` when it is not a CMYK image.
fn inks_of(s: &Session, id: NodeId) -> Option<Vec<u8>> {
    s.doc().unwrap().doc.images[&image_key(s, id)].cmyk().map(|i| i.data)
}

/// `c`'s ink bytes, 0 to 255 per ink.
fn ink_bytes(c: Color) -> [u8; 4] {
    c.to_cmyk().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// A color of ink bytes `px`.
fn ink_color(px: [u8; 4]) -> Color {
    let [c, m, y, k] = px.map(|v| f32::from(v) / 255.0);
    Color::cmyk(c, m, y, k)
}

/// Convert to CMYK stores an opaque RGB image as a CMYK image of the converted colors in one undo
/// step, and has nothing more to convert after that.
#[test]
fn convert_to_cmyk_stores_an_opaque_rgb_image_as_cmyk() {
    let mut s = session();
    let px = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255]];
    let id = image_of(&mut s, px);
    let r = s.execute("edit.colors.toCMYK", &json!({})).unwrap();
    assert_eq!(r["changed"], 1);
    let want: Vec<u8> = px.iter().flat_map(|p| ink_bytes(Color::rgb8(p[0], p[1], p[2]).separated())).collect();
    assert_eq!(inks_of(&s, id), Some(want), "the converted inks");
    let again = s.execute("edit.colors.toCMYK", &json!({})).unwrap();
    assert_eq!(again["changed"], 0, "a CMYK image has nothing to convert");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(inks_of(&s, id), None, "one undo step restores the RGB image");
}

/// The warning about one image that a conversion to CMYK leaves as it is.
const KEPT_IMAGE: &str = "1 image that can't be stored as CMYK, such as one with transparent pixels, was left unchanged";

/// Convert to CMYK, and Adjust Colors converting to CMYK with no ink moved, leave an image with
/// transparent pixels as it is and say so, however often they run, and convert the other art.
#[test]
fn convert_to_cmyk_leaves_an_image_with_transparency_as_it_is() {
    let px = [[0, 255, 0, 255], [0, 0, 0, 0], [120, 60, 200, 255], [255, 255, 255, 128]];
    for (cmd, p) in [
        ("edit.colors.toCMYK", json!({"stroke": false})),
        ("edit.colors.adjustBalance", json!({"mode": "cmyk", "c": 0, "convert": true, "stroke": false})),
    ] {
        let mut s = session();
        let id = image_of(&mut s, px);
        let steps = s.doc().unwrap().history.undo.len();
        for run in ["first", "second"] {
            let r = s.execute(cmd, &p).unwrap();
            assert_eq!(r["changed"], 0, "{cmd}, {run} run");
            assert_eq!(r["warning"], KEPT_IMAGE, "{cmd}, {run} run");
            assert_eq!(r["warningDetails"], json!([KEPT_IMAGE]), "{cmd}, {run} run");
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{cmd}: no undo step");
        assert_eq!(pixels(&s, id), px, "{cmd}: the same pixels");

        let r = rect(&mut s, json!("#00ff00"));
        s.execute("select.all", &json!({})).unwrap();
        assert_eq!(s.execute(cmd, &p).unwrap()["changed"], 1, "{cmd}: the rectangle alone");
        assert!(matches!(fill_of(&s, r), Color::Cmyk { .. }), "{cmd}");
        assert_eq!(pixels(&s, id), px, "{cmd}: the same pixels beside it");
    }
}

/// An adjustment that moves an ink still changes an image with transparent pixels, which shows the
/// new inks in RGB and keeps its alpha.
#[test]
fn adjust_colors_converting_to_cmyk_recolors_an_image_with_transparency() {
    let mut s = session();
    let id = image_node(&mut s);
    let r = s.execute("edit.colors.adjustBalance", &json!({"mode": "cmyk", "k": 50, "convert": true})).unwrap();
    assert_eq!(r["changed"], 1);
    assert!(r.get("warning").is_none(), "no image was left unchanged: {r}");
    assert_eq!(inks_of(&s, id), None, "still RGB");
    let px = pixels(&s, id);
    let [c, m, y, k] = Color::rgb8(255, 0, 0).inks();
    assert_eq!(px[0], Color::cmyk(c, m, y, k + 0.5).to_rgba8(1.0), "red with half black more");
    assert_eq!(px[3][3], 128, "alpha kept");
}

/// Convert to CMYK, and Adjust Colors converting to CMYK with no ink moved, give an RGB color the
/// inks Document Color Mode gives it, and leave the numbers of a CMYK color alone.
#[test]
fn conversions_to_cmyk_separate_as_document_color_mode_does() {
    let ink = json!({"c": 12, "m": 34, "y": 56, "k": 7});
    for hex in ["#53aadf", "#000000", "#cc2200"] {
        let rgb = Color::from_hex(hex).unwrap();
        let converted = |cmd: &str, p: Value| {
            let mut s = session();
            let own = rect(&mut s, ink.clone());
            let id = rect(&mut s, json!(hex));
            s.execute("select.all", &json!({})).unwrap();
            let before = fill_of(&s, own);
            s.execute(cmd, &p).unwrap();
            assert_eq!(fill_of(&s, own), before, "{cmd}: the CMYK color keeps its numbers");
            fill_of(&s, id)
        };
        let mode = converted("file.documentColorMode", json!({"mode": "cmyk"}));
        assert_ne!(mode, rgb.in_model(vectorcraft_color::cms::Model::Cmyk), "{hex}: the profile-free formula gives other inks");
        assert_eq!(converted("edit.colors.toCMYK", json!({})), mode, "{hex}: Convert to CMYK");
        assert_eq!(converted("edit.colors.adjustBalance", json!({"mode": "cmyk", "convert": true})), mode, "{hex}: Adjust Colors");
    }
}

/// Convert to CMYK separates a Lab color and puts a gray on black ink alone. Document Color Mode
/// leaves both as they are.
#[test]
fn convert_to_cmyk_converts_the_lab_and_gray_colors_document_color_mode_leaves() {
    let gray = Color::gray(0.4);
    for (c, inks) in [(Color::lab(60.0, 30.0, 20.0), Color::lab(60.0, 30.0, 20.0).separated()), (gray, Color::cmyk(0.0, 0.0, 0.0, 0.4))] {
        let converted = |cmd: &str, p: Value| {
            let mut s = session();
            let id = rect(&mut s, json!("#000000"));
            s.edit("Fill", |d, _| {
                d.node_mut(id).unwrap().appearance.set_fill(Paint::solid(c));
                Ok(())
            })
            .unwrap();
            s.execute(cmd, &p).unwrap();
            fill_of(&s, id)
        };
        assert_eq!(converted("edit.colors.toCMYK", json!({})), inks, "{c:?}: Convert to CMYK");
        assert_eq!(converted("file.documentColorMode", json!({"mode": "cmyk"})), c, "{c:?}: Document Color Mode");
    }
}

/// Without Convert, an RGB color goes toward black or white as the look of its inks does, so a color
/// beside one none of whose inks move stays beside it and full black and no ink reach the ends, also
/// for a color no inks print.
#[test]
fn adjust_colors_without_convert_follows_the_look_of_the_inks() {
    let adjusted = |rgb: [u8; 3], p: Value| {
        let mut s = session();
        let id = rect(&mut s, json!(Color::rgb8(rgb[0], rgb[1], rgb[2]).to_hex()));
        s.execute("edit.colors.adjustBalance", &p).unwrap();
        let fill = fill_of(&s, id);
        assert!(matches!(fill, Color::Rgb { .. }), "{fill:?}");
        fill.to_rgba8(1.0)
    };
    for rgb in [[0, 255, 0], [2, 255, 0], [0, 253, 2]] {
        let got = adjusted(rgb, json!({"mode": "cmyk", "c": -1}));
        assert!((0..3).all(|i| got[i].abs_diff(rgb[i]) < 12), "{rgb:?} becomes {got:?}");
        let dark = adjusted(rgb, json!({"mode": "cmyk", "k": 100}));
        assert!(dark[0].max(dark[1]).max(dark[2]) < 64, "{rgb:?} becomes {dark:?} under full black");
        let light = adjusted(rgb, json!({"mode": "cmyk", "c": -100, "m": -100, "y": -100, "k": -100}));
        assert!(light[0].min(light[1]).min(light[2]) > 250, "{rgb:?} becomes {light:?} without ink");
    }
}

/// Adjust Colors moves the inks the color settings give an RGB color. A color and an image none of
/// whose inks move keep their numbers, also a color no inks print, and record no undo step.
#[test]
fn adjust_colors_moves_the_inks_of_the_color_settings() {
    let mut s = session();
    let id = rect(&mut s, json!("#53aadf"));
    let [c, m, y, k] = Color::rgb8(83, 170, 223).inks();
    s.execute("edit.colors.adjustBalance", &json!({"mode": "cmyk", "y": 20, "convert": true})).unwrap();
    assert_eq!(fill_of(&s, id), Color::cmyk(c, m, (y + 0.2).min(1.0), k));

    let gray = rect(&mut s, json!({"gray": 50}));
    s.execute("edit.colors.adjustBalance", &json!({"mode": "cmyk", "k": 20})).unwrap();
    assert_eq!(fill_of(&s, gray), Color::gray(0.7), "a gray is black ink");

    let green = rect(&mut s, json!("#00ff00"));
    image_of(&mut s, [[0, 255, 0, 255], [255, 0, 0, 255], [83, 170, 223, 255], [255, 255, 255, 255]]);
    s.execute("select.all", &json!({})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    let r = s.execute("edit.colors.adjustBalance", &json!({"mode": "cmyk", "c": 0})).unwrap();
    assert_eq!(r["changed"], 0, "{r}");
    assert_eq!(fill_of(&s, green), Color::rgb8(0, 255, 0));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "no undo step");
}

/// Convert to CMYK does not count a locked image it would leave as it is among the objects left out.
#[test]
fn convert_to_cmyk_does_not_count_a_locked_image_with_transparency() {
    let mut s = session();
    let id = image_node(&mut s);
    s.execute("layer.setProps", &json!({"ids": [id.0], "locked": true})).unwrap();
    rect(&mut s, json!("#ff0000"));
    s.execute("select.all", &json!({})).unwrap();
    let r = s.execute("edit.colors.toCMYK", &json!({"stroke": false})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 0}), "{r}");
    assert!(r.get("warning").is_none(), "the image isn't one the command recolors: {r}");
}

/// The warning counts every object whose image is left as it is, also when two share the image, and
/// follows the one about objects left out. `warningDetails` lists the two on their own.
#[test]
fn convert_to_cmyk_warns_of_each_image_it_leaves() {
    let mut s = session();
    image_node(&mut s);
    s.execute("edit.duplicate", &json!({})).unwrap();
    let hidden = rect(&mut s, json!("#ff0000"));
    s.execute("layer.setProps", &json!({"ids": [hidden.0], "visible": false})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let r = s.execute("edit.colors.toCMYK", &json!({})).unwrap();
    let details = [
        "Recolor completed; 1 hidden object was left unchanged",
        "2 images that can't be stored as CMYK, such as ones with transparent pixels, were left unchanged",
    ];
    assert_eq!(r["warningDetails"], json!(details), "{r}");
    assert_eq!(r["warning"], details.join(". "), "{r}");
    let r = s.execute("edit.colors.toCMYK", &json!({"includeImages": false})).unwrap();
    assert_eq!(r["warning"], details[0], "images out of scope aren't counted: {r}");
}

const CMYK_PX: [[u8; 4]; 4] = [[255, 0, 0, 0], [0, 128, 0, 0], [0, 0, 64, 32], [10, 20, 30, 40]];

/// The inks of `c`, which must be a CMYK color with no black.
fn no_black(c: Color) -> [f32; 3] {
    let Color::Cmyk { c, m, y, k } = c else { panic!("not CMYK: {c:?}") };
    assert_eq!(k, 0.0, "black in {c} {m} {y} {k}");
    [c, m, y]
}

/// How far apart `a` and `b` print in the working CMYK space (ΔE 2000).
fn print_difference(a: Color, b: Color) -> f32 {
    let cms = vectorcraft_color::cms::active();
    let intent = cms.settings().intent;
    vectorcraft_color::cms::delta_e2000(cms.cmyk_to_lab(cms.to_cmyk(&a, intent)), cms.cmyk_to_lab(cms.to_cmyk(&b, intent)))
}

/// Convert to CMY takes the black out of pure black, rich black, grays and colors, fills and strokes,
/// and keeps the look of those three inks can print. Objects outside the selection stay. It is one
/// undo step, and converting again adds none.
#[test]
fn convert_to_cmy_takes_the_black_out_of_the_selection() {
    let mut s = session();
    let label = rect(&mut s, json!({"c": 0, "m": 0, "y": 0, "k": 100}));
    let black = rect(&mut s, json!({"c": 0, "m": 0, "y": 0, "k": 100}));
    let rich = rect(&mut s, json!({"c": 60, "m": 40, "y": 40, "k": 100}));
    let gray = rect(&mut s, json!({"gray": 40}));
    let brown = rect(&mut s, json!({"c": 30, "m": 50, "y": 60, "k": 20}));
    let rgb = rect(&mut s, json!("#7a6a58"));
    let all = [black, rich, gray, brown, rgb];
    s.execute("select.set", &json!({"ids": all.map(|id| id.0)})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("edit.colors.toCMY", &json!({})).unwrap();
    for id in all {
        no_black(fill_of(&s, id));
        no_black(s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().paint.color().unwrap());
    }
    for id in [black, rich] {
        let inks = no_black(fill_of(&s, id));
        assert!(inks.iter().all(|&v| v > 0.85), "black needs nearly all of each ink: {inks:?}");
    }
    for id in [gray, brown, rgb] {
        let was = before.node(id).unwrap().appearance.fill_paint().color().unwrap();
        let off = print_difference(was, fill_of(&s, id));
        assert!(off < 2.0, "{was:?} keeps its look: ΔE {off}");
    }
    assert_eq!(s.doc().unwrap().doc.node(label), before.node(label), "an object outside the selection stays");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let r = s.execute("edit.colors.toCMY", &json!({})).unwrap();
    assert_eq!(r["changed"], 0, "nothing left to convert");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "no undo step when nothing changes");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Convert to CMY reaches gradient stops, type, mesh points and the tiles of pattern fills.
#[test]
fn convert_to_cmy_reaches_gradients_type_meshes_and_patterns() {
    let mut s = session();
    let a = rect(&mut s, json!("#ff0000"));
    let stops = json!([{"offset": 0, "color": {"c": 0, "m": 100, "y": 0, "k": 0}}, {"offset": 1, "color": {"c": 0, "m": 0, "y": 0, "k": 80}}]);
    s.execute("paint.setFill", &json!({"ids": [a.0], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
    s.execute("edit.colors.toCMY", &json!({"ids": [a.0]})).unwrap();
    let Paint::Gradient(g) = s.doc().unwrap().doc.node(a).unwrap().appearance.fill_paint().clone() else { panic!("a gradient") };
    let colors: Vec<[f32; 3]> = g.gradient.stops.iter().map(|st| no_black(st.color)).collect();
    assert_eq!(colors[0], [0.0, 1.0, 0.0], "a stop without black keeps its inks");
    assert!(colors[1].iter().all(|&v| v > 0.3), "gray from three inks: {colors:?}");

    let t = id_of(&s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Map"})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [t.0], "color": "#000000"})).unwrap();
    s.execute("edit.colors.toCMY", &json!({"ids": [t.0]})).unwrap();
    let NodeKind::Text(text) = &s.doc().unwrap().doc.node(t).unwrap().kind else { panic!("type") };
    for run in &text.runs {
        no_black(run.style.fill.color().unwrap());
    }

    let m = mesh(&mut s);
    s.execute("object.mesh.setPointColor", &json!({"id": m.0, "index": 1, "color": "#202020"})).unwrap();
    s.execute("edit.colors.toCMY", &json!({"ids": [m.0]})).unwrap();
    for c in mesh_colors(&s, m) {
        no_black(c);
    }

    let r = pattern_fill(&mut s);
    s.execute("edit.colors.adjustBalance", &json!({"mode": "cmyk", "k": 40, "convert": true})).unwrap();
    s.execute("edit.colors.toCMY", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    no_black(d.pattern(&fill_pattern(&s, r)).unwrap().art[0].appearance.fill_paint().color().unwrap());
}

/// Convert to CMY keeps a spot link whose color has no black, unlinks one whose color has black and
/// one that prints black beside its ink, and leaves [Registration] on every plate.
#[test]
fn convert_to_cmy_unlinks_only_the_swatches_that_print_black() {
    let mut s = session();
    let ink = |k: f64| json!({"c": 10, "m": 80, "y": 0, "k": k});
    s.execute("swatch.new", &json!({"name": "Bright", "color": ink(0.0), "spot": true, "global": true})).unwrap();
    s.execute("swatch.new", &json!({"name": "Deep", "color": ink(30.0), "spot": true, "global": true})).unwrap();
    let ids = ["Bright", "Deep", "[Registration]"].map(|name| {
        let id = rect(&mut s, json!("#ffffff"));
        s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [id.0], "swatch": name})).unwrap();
        id
    });
    let fill = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().clone();
    let before = ids.map(|id| fill(&s, id));
    let deep = s.doc().unwrap().doc.swatch("Deep").cloned();
    let r = s.execute("edit.colors.toCMY", &json!({"ids": ids.map(|id| id.0)})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!((fill(&s, ids[0]), fill(&s, ids[2])), (before[0].clone(), before[2].clone()));
    let Paint::Solid { color, swatch, .. } = fill(&s, ids[1]) else { panic!("a solid fill") };
    no_black(color);
    assert_eq!(swatch, None, "a process color now");
    assert_eq!(s.doc().unwrap().doc.swatch("Deep").cloned(), deep, "the swatch stays");

    // A stop whose color shows no black, with black printed beside its spot ink.
    let mut g = vectorcraft_color::Gradient::default();
    for (stop, k) in g.stops.iter_mut().zip([0.0, 0.5]) {
        (stop.color, stop.swatch, stop.plates) = (Color::cmyk(0.1, 0.8, 0.0, 0.0), Some("Bright".into()), Some([0.0, 0.0, 0.0, k]));
    }
    s.edit("Fill", |d, _| {
        d.node_mut(ids[0]).unwrap().appearance.set_fill(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(g))));
        Ok(())
    })
    .unwrap();
    s.execute("edit.colors.toCMY", &json!({"ids": [ids[0].0]})).unwrap();
    let Paint::Gradient(g) = fill(&s, ids[0]) else { panic!("a gradient") };
    let links: Vec<_> = g.gradient.stops.iter().map(|st| (st.swatch.as_deref(), st.plates)).collect();
    assert_eq!(links, [(Some("Bright"), Some([0.0; 4])), (None, None)]);

    // [Registration] keeps its stop, plates included.
    let mut g = vectorcraft_color::Gradient::default();
    let stop = &mut g.stops[1];
    (stop.color, stop.swatch, stop.plates) = (Color::cmyk(1.0, 1.0, 1.0, 1.0), Some("[Registration]".into()), Some([0.0, 0.0, 0.0, 0.5]));
    let registration = stop.clone();
    s.edit("Fill", |d, _| {
        d.node_mut(ids[0]).unwrap().appearance.set_fill(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(g))));
        Ok(())
    })
    .unwrap();
    s.execute("edit.colors.toCMY", &json!({"ids": [ids[0].0]})).unwrap();
    let Paint::Gradient(g) = fill(&s, ids[0]) else { panic!("a gradient") };
    assert_eq!(g.gradient.stops[1], registration);
}

/// Convert to CMY stores an opaque RGB image and a CMYK image as CMYK images with no black, keeping
/// the inks of the pixels that have none.
#[test]
fn convert_to_cmy_takes_the_black_out_of_images() {
    let mut s = session();
    let rgb = image_of(&mut s, [[0, 0, 0, 255], [120, 110, 90, 255], [255, 0, 0, 255], [255, 255, 255, 255]]);
    let r = s.execute("edit.colors.toCMY", &json!({})).unwrap();
    assert_eq!(r["changed"], 1);
    assert!(r.get("warning").is_none(), "{r}");
    let inks = inks_of(&s, rgb).expect("a CMYK image");
    assert!(inks.chunks(4).all(|p| p[3] == 0), "no black: {inks:?}");
    assert!(inks[..3].iter().all(|&v| v > 216), "black from the three inks: {inks:?}");
    assert_eq!(inks[12..], [0, 0, 0, 0], "white has no ink");

    let mut s = session();
    let cmyk = cmyk_image_of(&mut s, CMYK_PX);
    s.execute("edit.colors.toCMY", &json!({})).unwrap();
    let inks = inks_of(&s, cmyk).expect("still CMYK");
    assert!(inks.chunks(4).all(|p| p[3] == 0), "no black: {inks:?}");
    assert_eq!(inks[..8], CMYK_PX[..2].concat(), "pixels without black keep their inks");
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(s.execute("edit.colors.toCMY", &json!({})).unwrap()["changed"], 0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "nothing left to convert");
}

/// Convert to CMY leaves an image with transparent pixels as it is and says so.
#[test]
fn convert_to_cmy_reports_an_image_it_can_not_store_as_cmyk() {
    let mut s = session();
    let id = image_node(&mut s);
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("edit.colors.toCMY", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r["changed"], 0);
    assert!(r["warning"].as_str().is_some_and(|w| w.starts_with("1 image that can't be stored as CMYK")), "{r}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");

    // A CMYK image whose pixels can't be read: a TIFF whose strip offset (tag 273) is past its end.
    let mut s = session();
    let inks = vectorcraft_doc::cmyk::Inks::new(2, 2, CMYK_PX.concat()).unwrap();
    let mut tiff = vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap().bytes.to_vec();
    let ifd = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    let entries = usize::from(u16::from_le_bytes([tiff[ifd], tiff[ifd + 1]]));
    let offset = (0..entries).map(|i| ifd + 2 + i * 12).find(|&e| u16::from_le_bytes([tiff[e], tiff[e + 1]]) == 273).unwrap();
    let past = u32::try_from(tiff.len()).unwrap() + 1024;
    tiff[offset + 8..offset + 12].copy_from_slice(&past.to_le_bytes());
    let blob = vectorcraft_doc::ImageBlob::new("image/tiff", tiff);
    assert!(blob.is_cmyk() && blob.cmyk().is_none(), "a CMYK image that can't be read");
    place_blob(&mut s, blob);
    let r = s.execute("edit.colors.toCMY", &json!({})).unwrap();
    assert!(r["warning"].as_str().is_some_and(|w| w.starts_with("1 image that can't be stored as CMYK")), "{r}");
}

/// Recoloring a CMYK image without the memory for its inks is an error that leaves the document as
/// it is; with the memory, its inks are recolored.
#[test]
fn recoloring_a_cmyk_image_without_the_memory_for_its_inks_is_an_error() {
    for cmd in ["edit.colors.invert", "edit.colors.toCMY"] {
        let mut s = session();
        cmyk_image_of(&mut s, CMYK_PX);
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let mut run = |room| vectorcraft_doc::cmyk::with_image_room(room, || s.execute(cmd, &json!({})));
        // Four pixels of four inks.
        let e = run(15).unwrap_err();
        assert_eq!(e.to_string(), "the image is too large to read", "{cmd}");
        assert_eq!(run(16).unwrap()["changed"], 1, "{cmd}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{cmd}: one step, for the pass that ran");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before, "{cmd}");
    }
}

/// Convert to CMYK, which leaves the inks of a CMYK image alone, is an error too when there isn't
/// enough memory to read them, and isn't counted as an image that can't be stored as CMYK.
#[test]
fn converting_a_cmyk_image_to_cmyk_without_the_memory_for_its_inks_is_an_error() {
    let mut s = session();
    cmyk_image_of(&mut s, CMYK_PX);
    let undo = s.doc().unwrap().history.undo.len();
    let mut run = |room| vectorcraft_doc::cmyk::with_image_room(room, || s.execute("edit.colors.toCMYK", &json!({})));
    assert_eq!(run(15).unwrap_err().to_string(), "the image is too large to read");
    let r = run(16).unwrap();
    assert_eq!(r["changed"], 0, "{r}");
    assert!(r.get("warning").is_none(), "{r}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "neither run is an undo step");
}

/// The reply lists the warning about objects left out and the one about images on their own as well
/// as joined.
#[test]
fn convert_to_cmy_lists_each_warning() {
    let mut s = session();
    image_node(&mut s);
    let hidden = rect(&mut s, json!("#000000"));
    s.execute("layer.setProps", &json!({"ids": [hidden.0], "visible": false})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let r = s.execute("edit.colors.toCMY", &json!({})).unwrap();
    let [objects, images] = r["warningDetails"].as_array().unwrap().as_slice() else { panic!("two warnings: {r}") };
    assert_eq!(objects, "Recolor completed; 1 hidden object was left unchanged");
    assert!(images.as_str().is_some_and(|w| w.starts_with("1 image that can't be stored as CMYK")), "{r}");
    assert_eq!(r["warning"], format!("{}. {}", objects.as_str().unwrap(), images.as_str().unwrap()));
}

/// A 2×1 TIFF of `C`'s pixels `px` that embeds ICC profile `icc` and declares 300 × 150 ppi.
fn tagged<C: tiff::encoder::colortype::ColorType>(px: &[C::Inner], icc: &[u8]) -> vectorcraft_doc::ImageBlob
where
    [C::Inner]: tiff::encoder::TiffValue,
{
    use tiff::encoder::Rational;
    let mut file = std::io::Cursor::new(Vec::new());
    let mut encoder = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
    let mut image = encoder.new_image::<C>(2, 1).unwrap();
    image.encoder().write_tag(tiff::tags::Tag::IccProfile, icc).unwrap();
    image.resolution_unit(tiff::tags::ResolutionUnit::Inch);
    image.x_resolution(Rational { n: 300, d: 1 });
    image.y_resolution(Rational { n: 150, d: 1 });
    image.write_data(px).unwrap();
    vectorcraft_doc::ImageBlob::new("image/tiff", file.into_inner())
}

/// Recolor Artwork gives the pixels of a 32-bit CMYK image that embeds a profile the color asked
/// for, as the image shows: through its own profile, or through the document's when its own is off.
/// The profiles use different inks for the requested color. The other pixel keeps its color.
#[test]
fn recoloring_a_deep_cmyk_image_shows_the_color_asked_for() {
    use tiff::encoder::colortype::CMYK32;
    use vectorcraft_color::cms;

    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    // Two inks at 80%: cyan, then yellow.
    let ink = 0xCCCC_CCCCu32;
    let file = tagged::<CMYK32>(&[ink, 0, 0, 0, 0, 0, ink, 0], &icc);
    let asked = [150u8, 120, 100];
    let mut first_inks = [[0u8; 4]; 2];
    for (embedded, inks) in [true, false].into_iter().zip(&mut first_inks) {
        let mut s = session();
        let id = place_blob(&mut s, file.clone());
        s.edit("Use Embedded Profile", |d, _| {
            d.node_mut(id).unwrap().extras_mut().embedded_profile = embedded;
            Ok(())
        })
        .unwrap();
        // The two pixels of the image as it shows with its own profile, or without.
        let shown = |s: &Session| -> [[u8; 3]; 2] {
            let d = &s.doc().unwrap().doc;
            let blob = &d.images[&image_key(s, id)];
            let pixels = cms::with_active(crate::cmd::colormgmt::doc_cms(d), || vectorcraft_render::cmyk_rgba(blob, embedded));
            let (_, _, px) = pixels.unwrap().expect("a CMYK image");
            [[px[0], px[1], px[2]], [px[4], px[5], px[6]]]
        };
        let before = shown(&s);
        s.execute("recolor.apply", &json!({"map": {"cmyk 80 0 0 0": "#967864"}, "method": "exact", "model": "keep"})).unwrap();
        let after = shown(&s);
        let off = |px: [u8; 3]| px.iter().zip(asked).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(off(after[0]) <= 10, "own profile {embedded}: {:?}, not {asked:?}", after[0]);
        assert_eq!(after[1], before[1], "own profile {embedded}: the yellow stays");
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.node(id).unwrap().extras().embedded_profile, embedded);
        let blob = &d.images[&image_key(&s, id)];
        assert!(blob.cmyk_icc_profile().as_deref() == Some(&*icc), "own profile {embedded}: the profile it embeds");
        inks.copy_from_slice(&blob.cmyk().unwrap().data[..4]);
    }
    assert_ne!(first_inks[0], first_inks[1], "the profiles use different inks for the same color");
}

/// Convert to Grayscale and Convert to Indexed Color take a CMYK image by the colors it shows. Two
/// objects showing one image, one through the profile it embeds and one through the document's, become
/// two images.
#[test]
fn gray_and_indexed_conversions_take_a_cmyk_image_as_each_object_shows_it() {
    use tiff::encoder::colortype::CMYK8;
    use vectorcraft_color::cms::{self, Model};

    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    // Magenta, then no ink.
    let file = tagged::<CMYK8>(&[0, 255, 0, 0, 0, 0, 0, 0], &icc);
    for (command, mut params) in
        [("edit.colors.toGrayscale", json!({})), ("edit.colors.toIndexed", json!({"reduction": "adaptive", "dither": "none"}))]
    {
        let mut s = session();
        let own = place_blob(&mut s, file.clone());
        s.edit("Use Embedded Profile", |d, _| {
            d.node_mut(own).unwrap().extras_mut().embedded_profile = true;
            Ok(())
        })
        .unwrap();
        let documents = place_blob(&mut s, file.clone());
        let shown = |embedded: bool| -> [u8; 3] {
            let d = &s.doc().unwrap().doc;
            let pixels = cms::with_active(crate::cmd::colormgmt::doc_cms(d), || vectorcraft_render::cmyk_rgba(&file, embedded));
            let (_, _, px) = pixels.unwrap().expect("a CMYK image");
            [px[0], px[1], px[2]]
        };
        let shown = [shown(true), shown(false)];
        assert!(shown[0].iter().zip(shown[1]).any(|(a, b)| a.abs_diff(b) > 10), "the profiles differ: {shown:?}");
        params["ids"] = json!([own.0, documents.0]);
        let r = s.execute(command, &params).unwrap();
        assert_eq!(r["changed"], 2, "{command}: {r}");
        assert_ne!(image_key(&s, own), image_key(&s, documents), "{command}");
        for (id, shown) in [own, documents].into_iter().zip(shown) {
            let want = if command == "edit.colors.toGrayscale" {
                let gray = Color::from_display_rgb_in(shown.map(|v| f32::from(v) / 255.0), Model::Gray).to_rgba8(1.0);
                [gray[0], gray[1], gray[2]]
            } else {
                shown
            };
            let [r, g, b, a] = pixels(&s, id)[0];
            let near = [r, g, b].iter().zip(want).all(|(got, want)| got.abs_diff(want) <= 1);
            assert!(near && a == 255, "{command}: {:?}, not {want:?}", [r, g, b]);
        }
    }
}

/// The two commands refuse a CMYK image there isn't enough memory to read.
#[test]
fn gray_and_indexed_conversions_without_the_memory_for_the_inks_are_errors() {
    let mut s = session();
    let id = cmyk_image_of(&mut s, CMYK_PX);
    let key = image_key(&s, id);
    for command in ["edit.colors.toGrayscale", "edit.colors.toIndexed"] {
        let r = vectorcraft_doc::cmyk::with_image_room(15, || s.execute(command, &json!({})));
        assert_eq!(r.unwrap_err().to_string(), "the image is too large to read", "{command}");
        assert_eq!(image_key(&s, id), key, "{command}: the image stays");
    }
}

/// Six 8-bit samples a pixel: the four inks and two extra samples.
struct Cmyk6x8;

impl tiff::encoder::colortype::ColorType for Cmyk6x8 {
    type Inner = u8;
    const TIFF_VALUE: tiff::tags::PhotometricInterpretation = tiff::tags::PhotometricInterpretation::CMYK;
    const BITS_PER_SAMPLE: &'static [u16] = &[8; 6];
    const SAMPLE_FORMAT: &'static [tiff::tags::SampleFormat] = &[tiff::tags::SampleFormat::Uint; 6];
    fn horizontal_predict(row: &[u8], result: &mut Vec<u8>) {
        result.extend_from_slice(row);
    }
}

/// The commands that change an image's colors refuse a CMYK image whose inks and alpha take more
/// memory than one image may, also when its inks alone would fit.
#[test]
fn a_cmyk_image_without_room_for_its_alpha_is_an_error() {
    use vectorcraft_doc::cmyk::TooLarge;
    use vectorcraft_doc::with_max_raster_alloc;

    // Two magenta pixels, with an unnamed extra sample of 9 and an alpha of 128.
    let mut file = std::io::Cursor::new(Vec::new());
    let mut encoder = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
    let mut image = encoder.new_image::<Cmyk6x8>(2, 1).unwrap();
    image.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[0u16, 2][..]).unwrap();
    image.write_data(&[0, 200, 0, 0, 9, 128].repeat(2)).unwrap();
    let blob = vectorcraft_doc::ImageBlob::new("image/tiff", file.into_inner());
    // The six samples, the four inks and the alpha of each pixel.
    let needed = 2 * (6 + 4 + 1);
    let with_alpha = |room| with_max_raster_alloc(room, || vectorcraft_doc::cmyk::extra_samples_tiff_inks(&blob.bytes).is_ok());
    assert_eq!([with_alpha(needed), with_alpha(needed - 1)], [true, false]);
    let inks = with_max_raster_alloc(needed - 1, || blob.cmyk());
    assert_eq!(inks.map(|inks| inks.data), Some([0, 200, 0, 0].repeat(2)), "the inks alone");

    for (command, params) in
        [("edit.colors.toGrayscale", json!({})), ("edit.colors.toIndexed", json!({})), ("edit.colors.saturate", json!({"intensity": -50}))]
    {
        let mut s = session();
        let id = place_blob(&mut s, blob.clone());
        let r = with_max_raster_alloc(needed - 1, || s.execute(command, &params));
        assert_eq!(r.unwrap_err().to_string(), TooLarge::MESSAGE, "{command}");
        assert_eq!(image_key(&s, id), "pic", "{command}: the image stays");
        let r = s.execute(command, &params).unwrap();
        assert_eq!(r["changed"], 1, "{command}: {r}");
    }
}

/// Convert to Indexed Color takes a CMYK image of 32-bit or 64-bit samples by the colors it shows. The
/// new image declares the resolution its file declares.
#[test]
fn convert_to_indexed_color_takes_a_cmyk_image_of_deep_samples() {
    use tiff::encoder::colortype::{CMYK32, CMYK64};
    use vectorcraft_color::cms;

    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    // Magenta, then no ink.
    let files = [(32, tagged::<CMYK32>(&[0, u32::MAX, 0, 0, 0, 0, 0, 0], &icc)), (64, tagged::<CMYK64>(&[0, u64::MAX, 0, 0, 0, 0, 0, 0], &icc))];
    for (bits, file) in files {
        let mut s = session();
        let id = place_blob(&mut s, file.clone());
        let shown = cms::with_active(crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc), || vectorcraft_render::cmyk_rgba(&file, false));
        let (_, _, shown) = shown.unwrap().expect("a CMYK image");
        let r = s.execute("edit.colors.toIndexed", &json!({"reduction": "adaptive", "dither": "none"})).unwrap();
        assert_eq!(r["changed"], 1, "{bits} bits: {r}");
        let new = &s.doc().unwrap().doc.images[&image_key(&s, id)];
        assert!(new.indexed_png(), "{bits} bits");
        assert_eq!(vectorcraft_doc::ppi::resolution(&new.bytes), Some((300.0, 150.0)), "{bits} bits: the resolution");
        let got = pixels(&s, id).concat();
        assert_eq!(got.len(), 8, "{bits} bits");
        assert!(got.iter().zip(&shown).all(|(got, shown)| got.abs_diff(*shown) <= 1), "{bits} bits: {got:?}, not {shown:?}");
    }
}

/// Convert to CMY takes the black out of a CMYK image of 16-bit or 32-bit samples, also black too
/// faint for 8-bit inks. The image keeps its ICC profile and the resolution its file declares, and
/// one without black stays as it is.
#[test]
fn convert_to_cmy_takes_faint_black_out_of_a_deep_image() {
    use tiff::encoder::colortype::{CMYK16, CMYK32};
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::FOGRA52_CMYK).unwrap();
    let deep = |black: u16, bits: u32| {
        let px = [25700, 0, 5140, black, 0, 0, 0, 0];
        if bits == 16 { tagged::<CMYK16>(&px, &icc) } else { tagged::<CMYK32>(&px.map(|v| u32::from(v) << 16), &icc) }
    };
    for (black, bits, changed) in [(100, 16, 1), (0, 16, 0), (25700, 16, 1), (100, 32, 1), (0, 32, 0), (25700, 32, 1)] {
        let blob = deep(black, bits);
        assert_eq!(blob.has_black(), Some(black > 0), "{black}, {bits} bits");
        let mut s = session();
        let id = place_blob(&mut s, blob);
        let r = s.execute("edit.colors.toCMY", &json!({})).unwrap();
        assert_eq!(r["changed"], changed, "{black}, {bits} bits: {r}");
        assert!(r.get("warning").is_none(), "{black}, {bits} bits: {r}");
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("an image") };
        let new = &d.images[&im.key];
        assert_eq!(new.has_black(), Some(false));
        assert!(vectorcraft_doc::cmyk::tiff_icc_profile(&new.bytes).as_deref() == Some(&*icc), "{black}, {bits} bits: the profile");
        assert_eq!(vectorcraft_doc::ppi::resolution(&new.bytes), Some((300.0, 150.0)), "{black}, {bits} bits: the resolution");
        if black <= 100 {
            assert_eq!(inks_of(&s, id).unwrap(), [100, 0, 20, 0, 0, 0, 0, 0]);
        }
    }
}

/// A CMYK image shown through the profile it embeds is recolored through that profile in an RGB
/// document. A CMYK document shows it through its own profile, so there it is recolored as an image
/// without the choice.
#[test]
fn recoloring_reads_an_image_through_the_profile_the_document_shows_it_through() {
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::FOGRA52_CMYK).unwrap();
    let inks = vectorcraft_doc::cmyk::Inks::new(2, 2, [0, 200, 50, 0].repeat(4)).unwrap();
    for cmyk in [false, true] {
        let recolored = |embedded: bool| {
            let mut s = session();
            if cmyk {
                s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
            }
            let id = place_blob(&mut s, vectorcraft_doc::ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap());
            s.edit("profile", |d, _| {
                d.node_mut(id).unwrap().extras_mut().embedded_profile = embedded;
                Ok(())
            })
            .unwrap();
            assert_eq!(s.execute("edit.colors.saturate", &json!({"intensity": -50})).unwrap()["changed"], 1);
            inks_of(&s, id).unwrap()
        };
        assert_eq!(recolored(true) == recolored(false), cmyk, "CMYK document: {cmyk}");
    }
}

/// Convert to CMY and Convert to CMYK leave a 16-bit image as it is, and count it, when its alpha is
/// just below the largest and rounds to 255 at 8 bits. An opaque one becomes a CMYK image.
#[test]
fn a_faint_16_bit_transparency_keeps_an_image_as_it_is() {
    let deep = |alpha: u16| {
        let img = image::ImageBuffer::from_pixel(2, 1, image::Rgba([0, u16::MAX, 0, alpha]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba16(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        vectorcraft_doc::ImageBlob::png(png)
    };
    for command in ["edit.colors.toCMY", "edit.colors.toCMYK"] {
        for (alpha, changed) in [(65_500, 0), (u16::MAX, 1)] {
            let mut s = session();
            place_blob(&mut s, deep(alpha));
            let r = s.execute(command, &json!({})).unwrap();
            assert_eq!(r["changed"], changed, "{command}, alpha {alpha}: {r}");
            assert_eq!(r.get("warning").is_some(), changed == 0, "{command}, alpha {alpha}: {r}");
        }
    }
}

/// The warning counts every image that stayed, also two that share their pixels.
#[test]
fn convert_to_cmy_counts_each_image_it_leaves() {
    let mut s = session();
    let a = image_node(&mut s);
    let b = image_node(&mut s);
    let r = s.execute("edit.colors.toCMY", &json!({"ids": [a.0, b.0]})).unwrap();
    assert!(r["warning"].as_str().is_some_and(|w| w.starts_with("2 images that can't be stored as CMYK")), "{r}");
}

/// A color mask that hides pixels of an opaque image keeps hiding them: Convert to CMY leaves the
/// image as it is and says so, and a pass that gives CMYK colors stores it as an RGB image. With a
/// mask that hides nothing the image becomes a CMYK image.
#[test]
fn a_color_mask_keeps_hiding_pixels_when_colors_become_cmyk() {
    let white = [255, 255, 255, 255];
    let masked = |hide: &str| {
        let mut s = session();
        let id = image_of(&mut s, [[0, 0, 0, 255], white, [120, 110, 90, 255], white]);
        let mask = json!({"background": "colors", "colors": hide, "contiguous": false, "tolerance": 0, "softness": 0});
        s.execute("addon.image.colorMask", &mask).unwrap();
        (s, id)
    };
    let hides = |s: &Session, id: NodeId| {
        let d = &s.doc().unwrap().doc;
        let n = d.node(id).unwrap();
        let NodeKind::Image(im) = &n.kind else { panic!("an image") };
        d.shown_image(n, im).key != im.key
    };
    let (mut s, id) = masked("#ffffff");
    assert!(hides(&s, id), "the mask hides the white pixels");
    let before = s.doc().unwrap().doc.clone();
    let r = s.execute("edit.colors.toCMY", &json!({})).unwrap();
    assert_eq!(r["changed"], 0, "{r}");
    assert!(r["warning"].as_str().is_some_and(|w| w.starts_with("1 image that can't be stored as CMYK")), "{r}");
    assert_eq!(s.doc().unwrap().doc, before);

    let r = s.execute("edit.colors.adjustBalance", &json!({"mode": "cmyk", "c": 30, "convert": true})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(inks_of(&s, id), None, "still an RGB image");
    assert_ne!(pixels(&s, id)[2], [120, 110, 90, 255], "recolored");

    let (mut s, id) = masked("#ffffff");
    s.execute("edit.colors.toCMYK", &json!({})).unwrap();
    assert_eq!(inks_of(&s, id), None, "still an RGB image");
    assert!(hides(&s, id), "the white pixels stay hidden");

    for cmd in ["edit.colors.toCMY", "edit.colors.toCMYK"] {
        let (mut s, id) = masked("#ff0000");
        assert!(!hides(&s, id));
        let r = s.execute(cmd, &json!({})).unwrap();
        assert!(r.get("warning").is_none(), "{cmd}: {r}");
        assert!(inks_of(&s, id).is_some(), "{cmd}");
    }
}

/// Convert to CMY reaches the fill and stroke of a type path, each under its own switch.
#[test]
fn convert_to_cmy_reaches_the_paint_of_a_type_path() {
    let mut s = session();
    let area = json!({"x": 20, "y": 20, "size": 12, "area": {"width": 160, "height": 120}, "text": "Map"});
    let id = id_of(&s.execute("text.create", &area).unwrap());
    let black = || Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    s.edit("Type Path", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("type") };
        t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(black(), black(), 1.0)));
        Ok(())
    })
    .unwrap();
    let paints = |s: &Session| {
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("type") };
        let path = t.type_path_appearance().unwrap();
        (path.fill_paint().color().unwrap(), path.stroke().unwrap().paint.color().unwrap())
    };
    s.execute("edit.colors.toCMY", &json!({"ids": [id.0], "stroke": false})).unwrap();
    let (fill, stroke) = paints(&s);
    no_black(fill);
    assert_eq!(Some(stroke), black().color(), "`stroke: false` leaves the stroke");
    s.execute("edit.colors.toCMY", &json!({"ids": [id.0]})).unwrap();
    no_black(paints(&s).1);
}

/// Invert, Saturate and Adjust Colors in CMYK mode recolor a CMYK image from its inks and keep it
/// CMYK.
#[test]
fn edit_colors_keep_a_cmyk_image_cmyk() {
    let mut s = session();
    let id = cmyk_image_of(&mut s, CMYK_PX);
    s.execute("edit.colors.invert", &json!({})).unwrap();
    // An image's pixels take their inks from the table.
    let invert = |p: &[u8; 4]| vectorcraft_color::cms::with_ink_table(|| ink_bytes(ink_color(*p).invert_keep_model()));
    let want: Vec<u8> = CMYK_PX.iter().flat_map(invert).collect();
    assert_eq!(inks_of(&s, id), Some(want), "inverted inks");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.colors.adjustBalance", &json!({"c": 10})).unwrap();
    let cyan = |v: u8| ((f32::from(v) / 255.0 + 0.1).clamp(0.0, 1.0) * 255.0).round() as u8;
    let want: Vec<u8> = CMYK_PX.iter().flat_map(|p| [cyan(p[0]), p[1], p[2], p[3]]).collect();
    assert_eq!(inks_of(&s, id), Some(want), "10% more cyan, the other inks kept");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.colors.saturate", &json!({"intensity": 50})).unwrap();
    assert!(inks_of(&s, id).is_some_and(|i| i != CMYK_PX.concat()), "saturated, still CMYK");
}

/// Convert to RGB stores a CMYK image as an RGB image of the inks as shown.
#[test]
fn convert_to_rgb_stores_a_cmyk_image_as_rgb() {
    let mut s = session();
    let id = cmyk_image_of(&mut s, CMYK_PX);
    let r = s.execute("edit.colors.toRGB", &json!({})).unwrap();
    assert_eq!(r["changed"], 1);
    assert_eq!(inks_of(&s, id), None);
    let want: Vec<[u8; 4]> = CMYK_PX.iter().map(|p| ink_color(*p).to_rgba8(1.0)).collect();
    assert_eq!(pixels(&s, id), want);
}

/// Convert to Indexed Color stores an image as a palette PNG in one undo step; an image with few
/// enough colors keeps them, and converting it again changes nothing and adds no undo step.
#[test]
fn convert_to_indexed_stores_an_image_as_a_palette_png() {
    let mut s = session();
    let id = image_node(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("edit.colors.toIndexed", &json!({})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    let key = image_key(&s, id);
    assert!(s.doc().unwrap().doc.images[&key].indexed_png(), "an indexed PNG");
    assert_eq!(pixels(&s, id), [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255]], "half opaque becomes opaque");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let again = s.execute("edit.colors.toIndexed", &json!({})).unwrap();
    assert_eq!(again["changed"], 0, "{again}");
    assert_eq!(image_key(&s, id), key);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "no undo step when nothing changes");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pixels(&s, id)[3], [255, 255, 255, 128], "one undo step restores the image");
}

/// Pixels under half opacity become transparent; an indexed image converted to a palette it
/// already shows is left as it is, and one converted to a smaller palette changes.
#[test]
fn convert_to_indexed_keeps_transparency_and_reduces_an_indexed_image() {
    let mut s = session();
    let id = image_of(&mut s, [[200, 30, 90, 255], [20, 40, 220, 255], [0, 0, 0, 100], [250, 250, 250, 255]]);
    s.execute("edit.colors.toIndexed", &json!({"dither": "none"})).unwrap();
    assert_eq!(pixels(&s, id)[2][3], 0, "under half opacity: transparent");
    let r = s.execute("edit.colors.toIndexed", &json!({"reduction": "blackWhite", "dither": "none"})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    let px = pixels(&s, id);
    assert_eq!([px[0], px[1], px[3]], [[0, 0, 0, 255], [0, 0, 0, 255], [255, 255, 255, 255]]);
    assert_eq!(px[2][3], 0);
}

/// The uniform reduction takes evenly spaced levels of each channel, and the document reduction
/// the colors of the document's swatches.
#[test]
fn convert_to_indexed_uses_a_uniform_or_the_document_palette() {
    let mut s = session();
    let id = image_of(&mut s, [[200, 30, 90, 255], [20, 40, 220, 255], [120, 130, 140, 255], [250, 250, 250, 255]]);
    s.execute("edit.colors.toIndexed", &json!({"reduction": "uniform", "colors": 9, "dither": "none"})).unwrap();
    assert_eq!(pixels(&s, id), [[255, 0, 0, 255], [0, 0, 255, 255], [0, 255, 255, 255], [255, 255, 255, 255]]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.colors.toIndexed", &json!({"reduction": "document"})).unwrap();
    let swatches: Vec<[u8; 3]> = crate::cmd::swatchlib::library_colors(&s, "document")
        .unwrap()
        .iter()
        .map(|c| {
            let [r, g, b, _] = c.to_rgba8(1.0);
            [r, g, b]
        })
        .collect();
    for p in pixels(&s, id) {
        assert!(swatches.contains(&[p[0], p[1], p[2]]), "{p:?} is a swatch color");
    }
}

/// The start of a PNG of `w` × `h` RGBA pixels: its header and a first image data chunk, without
/// the rest of the pixels.
fn png_header(w: u32, h: u32) -> Vec<u8> {
    let crc = |data: &[u8]| {
        let mut c = !0u32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    };
    let chunk = |ty: &[u8; 4], data: &[u8]| {
        let body = [ty.as_slice(), data].concat();
        [(data.len() as u32).to_be_bytes().as_slice(), &body, &crc(&body).to_be_bytes()].concat()
    };
    let ihdr = [w.to_be_bytes().as_slice(), &h.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    [b"\x89PNG\r\n\x1a\n".as_slice(), &chunk(b"IHDR", &ihdr), &chunk(b"IDAT", &[0x78, 0x9c, 0x03, 0x00])].concat()
}

/// An image larger than Convert to Indexed Color converts is refused by its size, read from the
/// file's header, before any pixel is decoded; nothing changes.
#[test]
fn convert_to_indexed_refuses_an_image_too_large_to_convert() {
    let mut s = session();
    let id = image_node(&mut s);
    assert_eq!(vectorcraft_doc::ImageBlob::png(png_header(30_000, 30_000)).pixel_size(), Some((30_000, 30_000)));
    s.edit("Swap", |d, _| {
        d.images.insert("pic".into(), vectorcraft_doc::ImageBlob::png(png_header(30_000, 30_000)));
        Ok(())
    })
    .unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let e = s.execute("edit.colors.toIndexed", &json!({})).unwrap_err().to_string();
    assert!(e.contains("an image of 30000 × 30000 pixels is too large to convert"), "{e}");
    assert_eq!(image_key(&s, id), "pic");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// Convert to Indexed Color refuses parameters it can't use, and leaves the image as it is.
#[test]
fn convert_to_indexed_refuses_bad_params() {
    let mut s = session();
    let id = image_node(&mut s);
    for (p, msg) in [
        (json!({"colors": 1}), "`colors` must be a whole number from 2 to 256"),
        (json!({"colors": 257}), "`colors` must be a whole number from 2 to 256"),
        (json!({"colors": "8"}), "`colors` must be a whole number from 2 to 256"),
        (json!({"colors": 16.5}), "`colors` must be a whole number from 2 to 256"),
        (json!({"reduction": "uniform", "colors": 8}), "`colors` must be at least 9 for the uniform reduction"),
        (json!({"reduction": "document", "colors": 16}), "`colors` does not apply to the document reduction"),
        (json!({"reduction": "blackWhite", "colors": 2}), "`colors` does not apply to the blackWhite reduction"),
        (json!({"reduction": "posterize"}), "unknown reduction `posterize`"),
        (json!({"dither": "random"}), "unknown dither `random`"),
        (json!({"ditherAmount": 101}), "`ditherAmount` must be a number from 0 to 100"),
        (json!({"ditherAmount": "50"}), "`ditherAmount` must be a number from 0 to 100"),
    ] {
        let e = s.execute("edit.colors.toIndexed", &p).unwrap_err().to_string();
        assert!(e.contains(msg), "{p}: {e}");
    }
    assert_eq!(image_key(&s, id), "pic");
}

/// An embedded `w` × `h` image of the pixels `f(x, y)`, placed and selected.
fn placed(s: &mut Session, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> NodeId {
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(f(x, y)))).into();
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
    let r = s.execute("file.place", &json!({"name": "art.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    NodeId(r["ids"][0].as_u64().unwrap())
}

/// `ids` picks the images to convert; a linked image and a colorized image keep their pixels.
#[test]
fn convert_to_indexed_takes_ids_and_leaves_linked_and_colorized_images() {
    let mut s = session();
    let a = placed(&mut s, 2, 1, |x, _| [200, 30 + x as u8, 90, 255]);
    let b = placed(&mut s, 2, 1, |x, _| [20, 40, 200 + x as u8, 255]);
    let (ka, kb) = (image_key(&s, a), image_key(&s, b));
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let r = s.execute("edit.colors.toIndexed", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(image_key(&s, a), ka, "not in `ids`");
    assert_ne!(image_key(&s, b), kb);
    s.edit("Link", |d, _| {
        let NodeKind::Image(im) = &mut d.node_mut(a).unwrap().kind else { panic!("not an image") };
        im.link = Some(vectorcraft_doc::LinkInfo::new("art.png"));
        Ok(())
    })
    .unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("edit.colors.toIndexed", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(r["changed"], 0, "a linked image: {r}");
    assert_eq!(image_key(&s, a), ka);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::GrayImage::from_pixel(4, 4, image::Luma([90]))).into();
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
    let r = s.execute("file.place", &json!({"name": "gray.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    let gray = NodeId(r["ids"][0].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [gray.0], "color": "#ff0000"})).unwrap();
    assert!(s.doc().unwrap().doc.node(gray).unwrap().extras().colorize.is_some(), "the fill colorizes the image");
    let kg = image_key(&s, gray);
    let r = s.execute("edit.colors.toIndexed", &json!({"ids": [gray.0]})).unwrap();
    assert_eq!(r["changed"], 0, "a colorized image: {r}");
    assert_eq!(image_key(&s, gray), kg);
}

/// With the selection Select All makes, locked and hidden images are left out and counted in
/// `notChanged`; a left-out image too large to convert is counted without an error.
#[test]
fn convert_to_indexed_counts_left_out_images() {
    let mut s = session();
    let a = placed(&mut s, 2, 1, |x, _| [200, 30 + x as u8, 90, 255]);
    let locked = placed(&mut s, 2, 1, |x, _| [20, 40, 200 + x as u8, 255]);
    let hidden = placed(&mut s, 2, 1, |x, _| [120, 140 + x as u8, 20, 255]);
    s.edit("Huge", |d, _| {
        let NodeKind::Image(im) = &mut d.node_mut(locked).unwrap().kind else { panic!("not an image") };
        im.key = "huge".into();
        d.images.insert("huge".into(), vectorcraft_doc::ImageBlob::png(png_header(30_000, 30_000)));
        Ok(())
    })
    .unwrap();
    s.execute("object.lock", &json!({"ids": [locked.0]})).unwrap();
    s.execute("object.hide", &json!({"ids": [hidden.0]})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let kh = image_key(&s, hidden);
    let r = s.execute("edit.colors.toIndexed", &json!({})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(r["notChanged"], json!({"locked": 1, "hidden": 1}), "{r}");
    assert!(r["warning"].is_string(), "{r}");
    assert!(s.doc().unwrap().doc.images[&image_key(&s, a)].indexed_png());
    assert_eq!((image_key(&s, locked), image_key(&s, hidden)), ("huge".to_string(), kh));
}

/// The uniform reduction takes the most levels a channel whose cube leaves one entry for
/// transparency (3 for 64 colors, 6 for 256), and the document reduction takes 1 to 255 swatch
/// colors.
#[test]
fn convert_to_indexed_sizes_the_uniform_and_document_palettes() {
    let mut s = session();
    let id = image_of(&mut s, [[200, 30, 90, 255], [20, 40, 220, 255], [120, 130, 140, 255], [250, 250, 250, 255]]);
    s.execute("edit.colors.toIndexed", &json!({"reduction": "uniform", "colors": 64, "dither": "none"})).unwrap();
    assert_eq!(pixels(&s, id), [[255, 0, 127, 255], [0, 0, 255, 255], [127, 127, 127, 255], [255, 255, 255, 255]]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.colors.toIndexed", &json!({"reduction": "uniform", "dither": "none"})).unwrap();
    assert_eq!(pixels(&s, id), [[204, 51, 102, 255], [0, 51, 204, 255], [102, 153, 153, 255], [255, 255, 255, 255]]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.edit("No swatches", |d, _| {
        d.swatches.clear();
        d.swatch_groups.clear();
        Ok(())
    })
    .unwrap();
    let e = s.execute("edit.colors.toIndexed", &json!({"reduction": "document"})).unwrap_err().to_string();
    assert!(e.contains("the document has no color swatches"), "{e}");
    s.edit("Many swatches", |d, _| {
        for i in 0..256u32 {
            let paint = Paint::solid(Color::rgb8(i as u8, 7, 9));
            d.swatches.push(vectorcraft_color::swatch::Swatch { name: format!("c{i}"), paint, global: false, spot: false });
        }
        Ok(())
    })
    .unwrap();
    let e = s.execute("edit.colors.toIndexed", &json!({"reduction": "document"})).unwrap_err().to_string();
    assert!(e.contains("the document's swatches hold 256 colors; the document reduction takes at most 255"), "{e}");
    assert_eq!(image_key(&s, id), "pic");
}

/// `dither` and `ditherAmount` reach the quantizer: a gray ramp reduced to black and white is
/// dithered by each method, and at an amount of 0 it comes out as with no dither.
#[test]
fn convert_to_indexed_dithers_by_the_amount_given() {
    let ramp = |p: Value| {
        let mut s = session();
        let id = placed(&mut s, 16, 4, |x, _| [(x * 17) as u8, (x * 17) as u8, (x * 17) as u8, 255]);
        s.execute("edit.colors.toIndexed", &p).unwrap();
        pixels(&s, id)
    };
    let none = ramp(json!({"reduction": "blackWhite", "dither": "none"}));
    for d in ["diffusion", "pattern", "noise"] {
        assert_eq!(ramp(json!({"reduction": "blackWhite", "dither": d, "ditherAmount": 0})), none, "{d} at 0");
        assert_ne!(ramp(json!({"reduction": "blackWhite", "dither": d})), none, "{d} at 100");
    }
}

/// A PDF of a CMYK document writes an image Convert to Grayscale made with one channel (#5632).
#[test]
fn a_converted_image_is_written_to_pdf_as_gray_in_a_cmyk_document() {
    let mut s = session();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    image_of(&mut s, [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [10, 200, 30, 255]]);
    s.execute("edit.colors.toGrayscale", &json!({})).unwrap();
    let opts = vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() };
    let pdf = String::from_utf8_lossy(&vectorcraft_pdf::export(&s.doc().unwrap().doc, &opts).unwrap()).into_owned();
    let image = pdf.split("/Subtype/Image").nth(1).or_else(|| pdf.split("/Subtype /Image").nth(1)).expect("an image in the PDF");
    let image = &image[..image.find("stream").unwrap_or(image.len())];
    assert!(image.contains("/DeviceGray") && !image.contains("/DeviceRGB"), "one color channel: {image}");
}

/// "Dots": a red square tile; a selected rectangle filled with it.
fn pattern_fill(s: &mut Session) -> NodeId {
    rect(s, json!("#ff0000"));
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [r.0], "swatch": "Dots"})).unwrap();
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    r
}

fn tile_fill(s: &Session, pattern: &str) -> String {
    let d = &s.doc().unwrap().doc;
    d.pattern(pattern).unwrap().art[0].appearance.fill_paint().color().unwrap().to_hex()
}

fn fill_pattern(s: &Session, id: NodeId) -> String {
    match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        Paint::Pattern { pattern, .. } => pattern,
        p => panic!("not a pattern fill: {p:?}"),
    }
}

#[test]
fn recolor_writes_a_new_pattern_swatch() {
    let mut s = session();
    let r = pattern_fill(&mut s);
    let colors = s.execute("recolor.colors", &json!({})).unwrap();
    assert!(colors["colors"].as_array().unwrap().iter().any(|c| c["hex"] == "#ff0000"), "the tile's colours are listed: {colors}");
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("recolor.apply", &json!({"map": {"#ff0000": "#0000ff"}})).unwrap();
    assert_eq!(fill_pattern(&s, r), "Dots 2");
    assert_eq!(tile_fill(&s, "Dots 2"), "#0000ff");
    assert_eq!(tile_fill(&s, "Dots"), "#ff0000", "the original pattern is untouched");
    let d = &s.doc().unwrap().doc;
    assert!(d.swatch("Dots 2").is_some_and(|w| matches!(w.paint, Paint::Pattern { .. })), "a new pattern swatch");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fill_pattern(&s, r), "Dots");
    assert!(s.doc().unwrap().doc.pattern("Dots 2").is_none());
    // Edit Colors recolour pattern fills the same way; patterns can be left out.
    s.execute("edit.colors.invert", &json!({"includePatterns": false})).unwrap();
    assert_eq!(fill_pattern(&s, r), "Dots");
    s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!((fill_pattern(&s, r), tile_fill(&s, "Dots 2")), ("Dots 2".to_string(), "#00ffff".to_string()));
}

#[test]
fn edit_colors_of_everything_count_the_hidden_objects_left_out() {
    let mut s = session();
    let shown = rect(&mut s, json!("#ff0000"));
    let hidden = rect(&mut s, json!("#ff0000"));
    // A hidden object with no paint would not change.
    let unpainted = rect(&mut s, json!("#ff0000"));
    s.execute("paint.setFill", &json!({"ids": [unpainted.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [unpainted.0], "none": true})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [hidden.0, unpainted.0], "visible": false})).unwrap();
    // A locked member of a selected group is recolored with it.
    let member = rect(&mut s, json!("#ff0000"));
    let locked_member = rect(&mut s, json!("#ff0000"));
    s.execute("select.set", &json!({"ids": [member.0, locked_member.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [locked_member.0], "locked": true})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let r = s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 1}), "{r}");
    assert_eq!(r["warning"], "Recolor completed; 1 hidden object was left unchanged");
    assert_eq!((fill_of(&s, shown).to_hex(), fill_of(&s, hidden).to_hex()), ("#00ffff".to_string(), "#ff0000".to_string()));
    assert_eq!(fill_of(&s, locked_member).to_hex(), "#00ffff");
    // Objects given by `ids` are the whole scope.
    let r = s.execute("edit.colors.toGrayscale", &json!({"ids": [shown.0]})).unwrap();
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 0}), "{r}");
    assert!(r.get("warning").is_none(), "{r}");
}

#[test]
fn edit_colors_in_isolation_mode_count_the_locked_members_left_out() {
    let mut s = session();
    let a = rect(&mut s, json!("#ff0000"));
    let b = rect(&mut s, json!("#ff0000"));
    let c = rect(&mut s, json!("#ff0000"));
    s.execute("select.set", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("layer.setProps", &json!({"ids": [b.0, c.0], "locked": true})).unwrap();
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let r = s.execute("edit.colors.saturate", &json!({"intensity": -50})).unwrap();
    assert_eq!(r["notChanged"], json!({"locked": 2, "hidden": 0}), "{r}");
    assert_eq!(r["warning"], "Recolor completed; 2 locked objects were left unchanged");
}
