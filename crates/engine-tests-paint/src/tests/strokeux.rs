//! Stroke panel reach: `stroke.set` on groups, what the panel shows for a selection (mixed values,
//! Align Stroke), Units > Stroke, and the stroke options `document.inspect` reports.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind, Unit};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40}))["id"].as_u64().unwrap())
}

fn select(s: &mut Session, ids: &[NodeId]) {
    run(s, "select.set", json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }));
}

/// A stroke option of the wrong type is refused, named, before anything changes: the options beside it, the
/// weight for new art and the undo history stay as they were.
#[test]
fn stroke_options_of_the_wrong_type_are_refused_before_any_change() {
    let mut s = session();
    let r = rect(&mut s, 10.0);
    run(&mut s, "stroke.set", json!({"weight": 3, "profile": "taperEnd"}));
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len(), s.paint.stroke_width);
    let before = state(&s);
    for (cmd, p, message) in [
        ("stroke.set", json!({"weight": "7", "cap": "round"}), "`weight` must be a number"),
        ("stroke.set", json!({"weight": 7, "cap": false}), "`cap` must be a string"),
        ("stroke.set", json!({"weight": 7, "join": 1}), "`join` must be a string"),
        ("stroke.set", json!({"weight": 7, "align": null}), "`align` must be a string"),
        ("stroke.set", json!({"weight": 7, "miterLimit": [4]}), "`miterLimit` must be a number"),
        ("stroke.set", json!({"weight": 7, "dash": [4, 2], "dashOffset": "1"}), "`dashOffset` must be a number"),
        ("stroke.set", json!({"weight": 7, "dash": [4, 2], "alignDashes": 1}), "`alignDashes` must be true or false"),
        ("stroke.set", json!({"weight": 7, "arrowAlign": true}), "`arrowAlign` must be a string"),
        ("stroke.set", json!({"weight": 7, "profile": 2}), "`profile` must be a string"),
        ("stroke.setAdvanced", json!({"arrowScale": [50, 50], "flipProfile": 42}), "`flipProfile` must be a string"),
        ("stroke.setAdvanced", json!({"arrowScale": [50, 50], "swapArrows": "yes"}), "`swapArrows` must be true or false"),
    ] {
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains(message), "{cmd} {p}: {e}");
        assert_eq!(state(&s), before, "{cmd} {p}");
    }
    // A saved step keeps a null as an option left out.
    s.replay("stroke.set", &json!({"weight": 7, "cap": null})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(r).unwrap().appearance.stroke_width(), 7.0);
}

#[test]
fn stroke_set_on_a_group_skips_images_and_symbol_instances() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 10.0), rect(&mut s, 60.0), rect(&mut s, 110.0));
    select(&mut s, &[b]);
    let image = NodeId(run(&mut s, "object.rasterize", json!({}))["id"].as_u64().unwrap());
    select(&mut s, &[c]);
    let instance = NodeId(run(&mut s, "symbol.new", json!({"name": "Box"}))["id"].as_u64().unwrap());
    select(&mut s, &[a, image, instance]);
    run(&mut s, "object.group", json!({}));
    run(&mut s, "stroke.set", json!({"weight": 5}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.node(a).unwrap().appearance.stroke_width(), 5.0);
    for id in [image, instance] {
        let n = d.node(id).unwrap();
        assert!(matches!(n.kind, NodeKind::Image(_) | NodeKind::SymbolInstance { .. }));
        assert!(n.appearance.stroke().is_none(), "{:?} gains no stroke", n.kind_label());
    }
}

#[test]
fn mixed_values_and_align_stroke_follow_the_selection() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 60.0));
    run(&mut s, "stroke.set", json!({"ids": [b.0], "weight": 3, "join": "round"}));
    select(&mut s, &[a, b]);
    let m = s.active().unwrap().stroke_mixed();
    assert!(m.weight && m.join && !m.cap && !m.miter_limit && !m.align && !m.dash && m.can_align, "{m:?}");
    // An open path in the selection can't take an inside or outside stroke; type can (its
    // characters' stroke goes around the glyphs).
    let line = NodeId(run(&mut s, "shape.line", json!({"x1": 10, "y1": 100, "x2": 90, "y2": 100}))["id"].as_u64().unwrap());
    select(&mut s, &[a, line]);
    assert!(!s.active().unwrap().stroke_mixed().can_align);
    let text = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 200, "text": "Hi"}))["id"].as_u64().unwrap());
    select(&mut s, &[text]);
    assert!(s.active().unwrap().stroke_mixed().can_align);
    select(&mut s, &[text, line]);
    assert!(!s.active().unwrap().stroke_mixed().can_align);
    // Grouped closed paths can.
    select(&mut s, &[a, b]);
    run(&mut s, "object.group", json!({}));
    let m = s.active().unwrap().stroke_mixed();
    assert!(m.can_align && m.weight);
    assert_eq!(s.shown_stroke().map(|st| st.width), Some(1.0), "a group shows its first painted object's stroke");
}

/// A `null` end of `arrowScale` leaves each stroke its own scale there, and new art's. Two of them are refused, as is a
/// wrong value beside one, before anything changes.
#[test]
fn a_null_arrow_scale_keeps_each_strokes_own() {
    let mut s = session();
    let lines = [20, 60].map(|y| NodeId(run(&mut s, "shape.line", json!({"x1": 10, "y1": y, "x2": 90, "y2": y}))["id"].as_u64().unwrap()));
    for (id, start) in lines.into_iter().zip([50, 80]) {
        run(&mut s, "stroke.setAdvanced", json!({"ids": [id.0], "arrowScale": [start, 200]}));
    }
    select(&mut s, &lines);
    let scales = |s: &Session| lines.map(|id| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().arrow_scale);
    let differs = |s: &Session| s.active().unwrap().stroke_mixed().arrow_scale;
    assert_eq!((scales(&s), differs(&s)), ([(50.0, 200.0), (80.0, 200.0)], (true, false)));
    run(&mut s, "stroke.setAdvanced", json!({"arrowScale": [null, 300]}));
    assert_eq!((scales(&s), differs(&s)), ([(50.0, 300.0), (80.0, 300.0)], (true, false)));
    run(&mut s, "stroke.setAdvanced", json!({"arrowScale": [120, null]}));
    assert_eq!((scales(&s), differs(&s)), ([(120.0, 300.0); 2], (false, false)));

    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let count = steps(&s);
    for ends in [json!([null, null]), json!([null, 0]), json!([1001, null]), json!(["50", null]), json!([null])] {
        s.execute("stroke.setAdvanced", &json!({ "arrowScale": ends })).unwrap_err();
        assert_eq!((scales(&s), steps(&s)), ([(120.0, 300.0); 2], count), "{ends}");
    }

    select(&mut s, &[]);
    for ends in [json!([70, 90]), json!([60, null])] {
        run(&mut s, "stroke.setAdvanced", json!({ "arrowScale": ends }));
    }
    assert_eq!(s.new_art_stroke().arrow_scale, (60.0, 90.0));
}

/// The head at each end, the alignment of the heads and the width profile are compared on their own. A stroke with the
/// width points of Uniform has the same profile as a stroke without one.
#[test]
fn heads_their_alignment_and_the_width_profile_are_compared() {
    let mut s = session();
    let lines = [20, 60].map(|y| NodeId(run(&mut s, "shape.line", json!({"x1": 10, "y1": y, "x2": 90, "y2": y}))["id"].as_u64().unwrap()));
    select(&mut s, &lines);
    let differs = |s: &Session| {
        let mixed = s.active().unwrap().stroke_mixed();
        [mixed.start_arrow, mixed.end_arrow, mixed.arrow_align, mixed.profile]
    };
    assert_eq!(differs(&s), [false; 4], "two new lines");
    for (place, (key, value)) in
        [("startArrow", "Barbed"), ("endArrow", "Barbed"), ("arrowAlign", "tip"), ("profile", "lens")].into_iter().enumerate()
    {
        run(&mut s, "stroke.set", json!({"ids": [lines[1].0], key: value}));
        let mut only = [false; 4];
        only[place] = true;
        assert_eq!(differs(&s), only, "{key} of the second line");
        run(&mut s, "stroke.set", json!({ key: value }));
        assert_eq!(differs(&s), [false; 4], "{key} of both lines");
    }

    run(&mut s, "stroke.set", json!({"profile": "uniform"}));
    run(&mut s, "stroke.widthProfile.set", json!({"ids": [lines[1].0], "points": [[0, 1, 1], [1, 1, 1]]}));
    let stored = lines.map(|id| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().profile.is_some());
    assert_eq!((stored, differs(&s)), ([false, true], [false; 4]), "the width points of Uniform");
}

/// There is a width profile to flip while any selected stroke has one, whichever was selected first. The width points of
/// Uniform do not count, and neither does a profile on a stroke with a scatter or bristle brush.
#[test]
fn a_flip_needs_a_stroke_with_a_width_profile_that_its_brush_takes() {
    let mut s = session();
    let [plain, other] = [20, 60].map(|y| NodeId(run(&mut s, "shape.line", json!({"x1": 10, "y1": y, "x2": 90, "y2": y}))["id"].as_u64().unwrap()));
    let can_flip = |s: &mut Session| {
        [[plain, other], [other, plain]].map(|ids| {
            select(s, &ids);
            s.can_flip_profile().unwrap()
        })
    };
    assert_eq!(can_flip(&mut s), [false; 2], "two new lines");
    run(&mut s, "stroke.widthProfile.set", json!({"ids": [other.0], "points": [[0, 1, 1], [1, 1, 1]]}));
    assert_eq!(can_flip(&mut s), [false; 2], "the width points of Uniform");
    run(&mut s, "stroke.set", json!({"ids": [other.0], "profile": "taperStart"}));
    assert_eq!(can_flip(&mut s), [true; 2], "a profile");
    for (brush, takes) in [("Bristle Round", false), ("Confetti", false), ("10 pt. Oval", true), ("Charcoal", true), ("Stitches", true)] {
        run(&mut s, "brush.apply", json!({"ids": [other.0], "name": brush}));
        assert_eq!(can_flip(&mut s), [takes; 2], "a profile under {brush}");
    }

    let row = s.doc().unwrap().doc.node(plain).unwrap().appearance.items.iter().position(|item| !item.is_fill()).unwrap();
    run(&mut s, "appearance.removeItem", json!({"ids": [plain.0], "index": row}));
    assert_eq!(can_flip(&mut s), [true; 2], "the other line has no stroke");
    select(&mut s, &[]);
    assert_eq!(s.can_flip_profile(), None, "nothing selected");
}

/// The rows that a flip edits are the ones that count: the active stroke row in place of the top one, a group's own
/// stroke in place of its members', and the active stroke row of an empty layer.
#[test]
fn a_flip_looks_for_a_profile_on_the_rows_it_edits() {
    let mut s = session();
    let [a, b] = [rect(&mut s, 10.0), rect(&mut s, 100.0)];
    run(&mut s, "appearance.addStroke", json!({"ids": [b.0]}));
    run(&mut s, "stroke.set", json!({"ids": [b.0], "item": 1, "profile": "taperStart"}));
    run(&mut s, "stroke.set", json!({"ids": [b.0], "item": 2, "profile": "uniform"}));
    select(&mut s, &[b]);
    for (row, expected) in [(json!(null), false), (json!(1), true), (json!(2), false)] {
        run(&mut s, "appearance.setActiveItem", json!({ "index": row }));
        assert_eq!(s.can_flip_profile(), Some(expected), "active row {row}");
    }

    run(&mut s, "appearance.setActiveItem", json!({"index": null}));
    run(&mut s, "stroke.set", json!({"ids": [b.0], "item": 2, "profile": "taperStart"}));
    let group = NodeId(run(&mut s, "object.group", json!({"ids": [a.0, b.0]}))["id"].as_u64().unwrap());
    select(&mut s, &[group]);
    assert_eq!(s.can_flip_profile(), Some(true), "a group without a stroke of its own");
    run(&mut s, "appearance.addStroke", json!({"ids": [group.0]}));
    select(&mut s, &[group]);
    run(&mut s, "appearance.setActiveItem", json!({"index": null}));
    assert_eq!(s.can_flip_profile(), Some(false), "the group's own stroke has no profile");

    let layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "appearance.addStroke", json!({"ids": [layer]}));
    run(&mut s, "stroke.set", json!({"ids": [layer], "item": 0, "profile": "taperStart"}));
    run(&mut s, "layer.target", json!({"id": layer}));
    for (row, expected) in [(json!(null), None), (json!(0), Some(true))] {
        run(&mut s, "appearance.setActiveItem", json!({ "index": row }));
        assert_eq!(s.can_flip_profile(), expected, "active row {row} of an empty layer");
    }
}

#[test]
fn stroke_unit_follows_the_preference() {
    let mut s = session();
    assert_eq!(s.stroke_unit(), Unit::Points);
    s.prefs.units_stroke = "millimeters".into();
    assert_eq!(s.stroke_unit(), Unit::Millimeters);
    assert_eq!(s.stroke_unit().format(1.0), "0.3528 mm");
}

#[test]
fn inspect_reports_stroke_options() {
    let mut s = session();
    let line = run(&mut s, "shape.line", json!({"x1": 10, "y1": 100, "x2": 90, "y2": 100}))["id"].as_u64().unwrap();
    run(
        &mut s,
        "stroke.set",
        json!({"ids": [line], "cap": "round", "join": "bevel", "miterLimit": 4, "dash": [6, 3], "alignDashes": true, "endArrow": "Triangle", "arrowAlign": "tip", "profile": "lens"}),
    );
    let doc = run(&mut s, "document.inspect", json!({}));
    let o = &doc["layers"][0]["children"][0]["strokeOptions"];
    assert_eq!(o["cap"], "round");
    assert_eq!(o["join"], "bevel");
    assert_eq!(o["miterLimit"], 4.0);
    assert_eq!(o["align"], "center");
    assert_eq!(o["dash"], json!([6.0, 3.0]));
    assert_eq!(o["alignDashes"], true);
    assert_eq!((o["startArrow"].clone(), o["endArrow"].clone(), o["arrowAlign"].clone()), (Value::Null, json!("Triangle"), json!("tip")));
    assert_eq!(o["profile"], "lens");
    // The options read back into stroke.set unchanged.
    let mut q = o.as_object().unwrap().clone();
    q.insert("ids".into(), json!([line]));
    let before = s.doc().unwrap().doc.node(NodeId(line)).unwrap().appearance.clone();
    run(&mut s, "stroke.set", Value::Object(q));
    assert_eq!(s.doc().unwrap().doc.node(NodeId(line)).unwrap().appearance, before);
    // Type reports its characters' stroke.
    run(&mut s, "text.create", json!({"x": 10, "y": 200, "text": "Hi"}));
    run(&mut s, "stroke.set", json!({"join": "round"}));
    let doc = run(&mut s, "document.inspect", json!({}));
    let text = doc["layers"][0]["children"].as_array().unwrap().iter().find(|c| c["kind"] == "Text" || c.get("text").is_some()).unwrap().clone();
    assert_eq!(text["strokeOptions"]["join"], "round", "{text}");
}

/// Stroke Weight Up and Down (Cmd/Ctrl+Alt+. and ,) step each selected stroke from its own
/// weight, a quarter point at a time below 1 pt and whole points above, in one undo step each.
#[test]
fn stroke_weight_up_and_down_step_each_selected_stroke() {
    let mut s = session();
    let (a, b, bare) = (rect(&mut s, 10.0), rect(&mut s, 60.0), rect(&mut s, 110.0));
    select(&mut s, &[a]);
    run(&mut s, "stroke.set", json!({"weight": 0.6}));
    select(&mut s, &[b]);
    run(&mut s, "stroke.set", json!({"weight": 3}));
    select(&mut s, &[bare]);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let has_stroke = |s: &Session| {
        s.doc().unwrap().doc.node(bare).unwrap().appearance.stroke().is_some_and(|st| !matches!(st.paint, vectorcraft_color::Paint::None))
    };
    let bare_before = has_stroke(&s);
    let w = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_width();
    select(&mut s, &[a, b, bare]);
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!((w(&s, a), w(&s, b)), (0.75, 4.0));
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!((w(&s, a), w(&s, b)), (1.0, 5.0));
    assert_eq!(has_stroke(&s), bare_before, "an object without a stroke takes none");
    for _ in 0..6 {
        run(&mut s, "stroke.weightDown", json!({}));
    }
    // 1 → 0.75 → 0.5 → 0.25, where it stays; 5 → 4 → 3 → 2 → 1 → 0.75 → 0.5.
    assert_eq!((w(&s, a), w(&s, b)), (0.25, 0.5));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((w(&s, a), w(&s, b)), (0.25, 0.75), "one undo step per press");
}

/// The weight for new art follows a step of the selection: the weight the stepped strokes share, also on type and on a
/// type path. Strokes that differ, strokes without paint and a refused step leave it as it was.
#[test]
fn a_weight_step_of_the_selection_sets_up_new_art() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 60.0));
    select(&mut s, &[a, b]);
    run(&mut s, "stroke.set", json!({"weight": 3}));
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!(s.paint.stroke_width, 4.0, "both are 4 pt");
    assert!(s.execute("stroke.weightUp", &json!({"target": "bogus"})).is_err());
    assert_eq!(s.paint.stroke_width, 4.0, "a refused step");

    run(&mut s, "stroke.set", json!({"ids": [a.0], "weight": 9}));
    run(&mut s, "stroke.set", json!({"defaultsOnly": true, "weight": 2}));
    select(&mut s, &[a, b]);
    let before = s.paint.stroke_width;
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!(s.paint.stroke_width, before, "10 pt and 5 pt share no weight");

    select(&mut s, &[b]);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let before = s.paint.stroke_width;
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!(s.paint.stroke_width, before, "a stroke without paint");

    let text = run(&mut s, "text.create", json!({"x": 20, "y": 100, "size": 12, "area": {"width": 120, "height": 60}, "text": "Area"}));
    let text = NodeId(text["id"].as_u64().unwrap());
    select(&mut s, &[text]);
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
    run(&mut s, "stroke.set", json!({"weight": 5}));
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!(s.paint.stroke_width, 6.0, "the characters' stroke");
    run(&mut s, "select.typePath", json!({"ids": [text.0]}));
    run(&mut s, "stroke.set", json!({"weight": 7}));
    run(&mut s, "stroke.weightDown", json!({}));
    assert_eq!(s.paint.stroke_width, 6.0, "the type path's stroke");
    run(&mut s, "stroke.weightDown", json!({}));
    assert_eq!(s.paint.stroke_width, 5.0);
}

/// #1661: with the Paintbrush, `[` and `]` step the weight of the stroke just drawn while it is selected, as one undo
/// step each, and else the weight of the next one. The next stroke is as wide as the last step left the weight. A press
/// while a stroke is being drawn changes nothing.
#[test]
fn paintbrush_brackets_step_the_selected_stroke_and_the_next_one() {
    let mut s = session();
    run(&mut s, "stroke.set", json!({"weight": 3}));
    let v = ViewInfo::default();
    s.select_tool("paintbrush", v).unwrap();
    let press = |s: &mut Session, key: ToolKey| {
        s.tool_key(key, Mods::default(), v).unwrap();
    };
    let begin = |s: &mut Session, y: f64| {
        for (kind, x) in [(PointerKind::Down, 20.0), (PointerKind::Drag, 60.0), (PointerKind::Drag, 100.0)] {
            s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
        }
    };
    let end = |s: &mut Session, y: f64| {
        s.pointer(&PointerEvent::new(PointerKind::Up, 140.0, y), v).unwrap();
        s.doc().unwrap().selection.objects[0]
    };
    let width = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_width();
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();

    press(&mut s, ToolKey::BracketRight);
    assert_eq!((s.paint.stroke_width, steps(&s)), (4.0, 0), "nothing selected: the next stroke's weight, no undo step");
    begin(&mut s, 40.0);
    let first = end(&mut s, 40.0);
    assert_eq!(width(&s, first), 4.0);

    let n = steps(&s);
    press(&mut s, ToolKey::BracketRight);
    assert_eq!((width(&s, first), steps(&s)), (5.0, n + 1), "the stroke just drawn");
    begin(&mut s, 120.0);
    press(&mut s, ToolKey::BracketRight);
    let second = end(&mut s, 120.0);
    assert_eq!((width(&s, first), width(&s, second)), (5.0, 5.0), "the next stroke, with `]` pressed while it was drawn");
    assert_eq!(steps(&s), n + 2, "the stroke is the only other undo step");

    press(&mut s, ToolKey::BracketLeft);
    assert_eq!((width(&s, first), width(&s, second)), (5.0, 4.0));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((width(&s, second), s.paint.stroke_width), (5.0, 5.0), "one press, one undo step, the next stroke's weight with it");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!((width(&s, second), s.paint.stroke_width), (4.0, 4.0));
    // A weight chosen for new art alone since stays through undo.
    run(&mut s, "stroke.set", json!({"weight": 8, "defaultsOnly": true}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((width(&s, second), s.paint.stroke_width), (5.0, 8.0));
}

/// With only objects without a painted stroke selected, the Paintbrush's `]` steps the next stroke's weight and leaves
/// them as they are, without an undo step. A group with one stroked object in it steps that stroke.
#[test]
fn paintbrush_brackets_step_the_next_stroke_beside_art_without_one() {
    let mut s = session();
    let (bare, lined) = (rect(&mut s, 10.0), rect(&mut s, 60.0));
    select(&mut s, &[bare]);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "stroke.set", json!({"weight": 3, "defaultsOnly": true}));
    let v = ViewInfo::default();
    s.select_tool("paintbrush", v).unwrap();
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    s.tool_key(ToolKey::BracketRight, Mods::default(), v).unwrap();
    assert_eq!(s.paint.stroke_width, 4.0);
    assert_eq!((s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len()), before);

    let group = NodeId(run(&mut s, "object.group", json!({"ids": [bare.0, lined.0]}))["id"].as_u64().unwrap());
    select(&mut s, &[group]);
    let width = |s: &Session| s.doc().unwrap().doc.node(lined).unwrap().appearance.stroke_width();
    let was = width(&s);
    s.tool_key(ToolKey::BracketRight, Mods::default(), v).unwrap();
    assert!(width(&s) > was, "{was} to {}", width(&s));
}

/// `orNewArt` goes by the strokes the step is aimed at: a compound path's own stroke for a member selected in it, and
/// a type path's own stroke, not its characters'.
#[test]
fn a_weight_step_or_new_art_goes_by_the_strokes_it_targets() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 60.0));
    select(&mut s, &[a, b]);
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "stroke.set", json!({"ids": [compound.0], "weight": 3}));
    let member = s.doc().unwrap().doc.node(compound).unwrap().children().unwrap()[0].id;
    select(&mut s, &[member]);
    run(&mut s, "stroke.weightUp", json!({"orNewArt": true}));
    assert_eq!(s.doc().unwrap().doc.node(compound).unwrap().appearance.stroke_width(), 4.0);

    let text = run(&mut s, "text.create", json!({"x": 20, "y": 100, "size": 12, "area": {"width": 120, "height": 60}, "text": "Area"}));
    let text = text["id"].as_u64().unwrap();
    select(&mut s, &[NodeId(text)]);
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
    run(&mut s, "select.typePath", json!({"ids": [text]}));
    run(&mut s, "stroke.set", json!({"weight": 8, "defaultsOnly": true}));
    let before = s.doc().unwrap().doc.clone();
    run(&mut s, "stroke.weightUp", json!({"orNewArt": true}));
    assert_eq!(s.paint.stroke_width, 9.0, "the type path has no painted stroke");
    assert_eq!(s.doc().unwrap().doc, before);
    assert!(s.execute("stroke.weightUp", &json!({"orNewArt": "yes"})).is_err());
}

/// Undo and Redo of a step put back the weight new art had, also when the selected strokes differ again.
#[test]
fn undoing_a_weight_step_puts_back_the_weight_of_new_art() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 60.0));
    run(&mut s, "stroke.set", json!({"ids": [a.0], "weight": 3}));
    run(&mut s, "stroke.set", json!({"ids": [b.0], "weight": 3.5}));
    select(&mut s, &[a, b]);
    run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!(s.paint.stroke_width, 4.0);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.stroke_width, 1.0);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.paint.stroke_width, 4.0);
    run(&mut s, "edit.undo", json!({}));

    // Replayed as a step of its own after the scope it ran in was taken back.
    let scope = s.begin_undo_scope().unwrap();
    run(&mut s, "stroke.weightUp", json!({}));
    assert!(s.replay_paint_scope(scope, &[("stroke.weightUp".into(), json!({}))], |_, _, _| true));
    assert_eq!(s.paint.stroke_width, 4.0);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.stroke_width, 1.0);

    s.begin_interaction("Weight").unwrap();
    s.preview("stroke.weightUp", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(s.paint.stroke_width, 1.0, "a canceled preview");
}

/// A 3 pt stroke selected, with new art 1 pt wide.
fn three_point_stroke() -> (Session, NodeId) {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "stroke.set", json!({"ids": [a.0], "weight": 3}));
    select(&mut s, &[a]);
    run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
    assert_eq!(s.paint.stroke_width, 1.0);
    (s, a)
}

/// A committed preview of a weight step gives new art the stepped weight, once however often it was previewed, and
/// undo and redo turn it back. Until the commit new art keeps its weight, and a weight chosen since the preview stays.
#[test]
fn a_committed_preview_of_a_weight_step_sets_up_new_art() {
    let (mut s, a) = three_point_stroke();
    let width = |s: &Session| s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width();
    s.begin_interaction("Weight").unwrap();
    s.preview("stroke.weightUp", &json!({})).unwrap();
    s.preview("stroke.weightUp", &json!({})).unwrap();
    assert_eq!((width(&s), s.paint.stroke_width), (4.0, 1.0), "previewed");
    s.commit_interaction().unwrap();
    assert_eq!((width(&s), s.paint.stroke_width), (4.0, 4.0), "committed");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((width(&s), s.paint.stroke_width), (3.0, 1.0));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!((width(&s), s.paint.stroke_width), (4.0, 4.0));

    s.begin_interaction("Weight").unwrap();
    s.preview("stroke.weightUp", &json!({})).unwrap();
    s.paint.stroke_width = 8.0;
    s.commit_interaction().unwrap();
    assert_eq!((width(&s), s.paint.stroke_width), (5.0, 8.0));

    // Also a weight that new art had before the step: chosen by a later step of the same preview, or from outside the
    // dialog that previews.
    let choose = json!({"weight": 1, "defaultsOnly": true});
    for (command, params) in [("stroke.set", choose.clone()), ("paint.default", json!({"defaultsOnly": true}))] {
        let (mut s, _) = three_point_stroke();
        let steps = json!([{"command": "stroke.weightUp", "params": {}}, {"command": command, "params": params}]);
        s.begin_interaction("Weight").unwrap();
        s.preview("command.batch", &json!({"commands": steps})).unwrap();
        s.commit_interaction().unwrap();
        assert_eq!(s.paint.stroke_width, 1.0, "{command} in the preview");
    }
    let (mut s, _) = three_point_stroke();
    s.begin_interaction("Weight").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("stroke.weightUp", &json!({})).unwrap();
    run(&mut s, "stroke.set", choose);
    s.commit_interaction().unwrap();
    assert_eq!(s.paint.stroke_width, 1.0, "chosen outside the dialog");
}

/// A command from outside a dialog that edits the document drops the dialog's preview of a weight step: new art keeps
/// its weight when the dialog commits before it previews again.
#[test]
fn a_weight_step_dropped_with_a_dialog_preview_leaves_new_art() {
    let batch = json!({"commands": [{"command": "stroke.weightUp", "params": {}}]});
    for (command, params) in [("stroke.weightUp", json!({})), ("command.batch", batch)] {
        let (mut s, a) = three_point_stroke();
        s.begin_interaction("Weight").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
        s.preview(command, &params).unwrap();
        let shown = s.paint.stroke_width;
        assert!(s.execute("stroke.weightUp", &json!({"target": "bogus"})).is_err());
        assert_eq!(s.paint.stroke_width, shown, "{command}: a refused command leaves the preview on show");
        let made = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20}));
        s.commit_interaction().unwrap();
        let width = |id: u64| s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke_width();
        assert_eq!((width(a.0), width(made["id"].as_u64().unwrap())), (3.0, 1.0), "{command}");
        assert_eq!(s.paint.stroke_width, 1.0, "{command}");
    }
}

/// The same with a stroke at its lightest, which the step leaves as it is while new art takes its weight.
#[test]
fn a_dropped_preview_of_a_step_on_the_lightest_stroke_leaves_new_art() {
    let (mut s, a) = three_point_stroke();
    run(&mut s, "stroke.set", json!({"ids": [a.0], "weight": 0.25}));
    run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
    s.begin_interaction("Weight").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("command.batch", &json!({"commands": [{"command": "stroke.weightDown", "params": {}}]})).unwrap();
    assert_eq!(s.paint.stroke_width, 0.25, "previewed");
    let made = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20}));
    s.commit_interaction().unwrap();
    let width = |id: u64| s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke_width();
    assert_eq!((width(a.0), width(made["id"].as_u64().unwrap())), (0.25, 1.0));
    assert_eq!(s.paint.stroke_width, 1.0);
}

/// In the preview of a batch, an object drawn after a weight step takes the stepped weight, as it does when the batch
/// runs directly. Another preview starts from the weight new art had, a cancel puts it back, and a commit keeps the
/// stepped one.
#[test]
fn a_previewed_batch_draws_with_the_weight_it_stepped() {
    let batch = json!({"commands": [
        {"command": "stroke.weightUp", "params": {}},
        {"command": "shape.rectangle", "params": {"x": 100, "y": 10, "width": 20, "height": 20}},
    ]});
    let drawn = |s: &Session| {
        let st = s.doc().unwrap();
        st.doc.node(st.selection.objects[0]).unwrap().appearance.stroke_width()
    };
    let (mut s, _) = three_point_stroke();
    run(&mut s, "command.batch", batch.clone());
    assert_eq!((drawn(&s), s.paint.stroke_width), (4.0, 4.0), "run directly");

    for commits in [false, true] {
        let (mut s, _) = three_point_stroke();
        s.begin_interaction("Weight").unwrap();
        for _ in 0..2 {
            s.preview("command.batch", &batch).unwrap();
            assert_eq!(drawn(&s), 4.0, "previewed");
        }
        if commits {
            s.commit_interaction().unwrap();
            assert_eq!((drawn(&s), s.paint.stroke_width), (4.0, 4.0), "committed");
            run(&mut s, "edit.undo", json!({}));
        } else {
            s.cancel_interaction().unwrap();
        }
        assert_eq!(s.paint.stroke_width, 1.0, "taken back, commits: {commits}");
    }
}

/// A preview that replaces the preview of a weight step, or fails after it, leaves new art its weight on commit.
#[test]
fn a_replaced_preview_of_a_weight_step_leaves_new_art() {
    let (mut s, a) = three_point_stroke();
    for (command, params, fails) in [("object.move", json!({"dx": 5, "dy": 0}), false), ("stroke.weightUp", json!({"target": "bogus"}), true)] {
        s.begin_interaction("Weight").unwrap();
        s.preview("stroke.weightUp", &json!({})).unwrap();
        assert_eq!(s.preview(command, &params).is_err(), fails, "{command}");
        s.commit_interaction().unwrap();
        assert_eq!(s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width(), 3.0, "{command}");
        assert_eq!(s.paint.stroke_width, 1.0, "{command}");
    }
}

/// A weight step in a `command.batch`, or run while a panel's interaction is open, keeps the weight new art had: undo
/// of the batch and a cancel of the interaction put it back.
#[test]
fn a_weight_step_inside_a_larger_step_turns_new_art_back() {
    let (mut s, a) = three_point_stroke();
    let up = json!({"command": "stroke.weightUp", "params": {}});
    // A step that sets only the object's stroke leaves new art and what it keeps alone.
    let object = json!({"command": "stroke.set", "params": {"ids": [a.0], "weight": 8, "objectOnly": true}});
    run(&mut s, "command.batch", json!({"commands": [up, up, object]}));
    assert_eq!(s.paint.stroke_width, 5.0);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.stroke_width, 1.0, "the batch undone");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.paint.stroke_width, 5.0, "the batch redone");
    run(&mut s, "edit.undo", json!({}));

    s.begin_interaction("Weight").unwrap();
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!(s.paint.stroke_width, 4.0);
    s.cancel_interaction().unwrap();
    assert_eq!(s.paint.stroke_width, 1.0, "the interaction canceled");
}

/// With New Art Has Basic Appearance off, Undo of a weight step gives new art the weight it had, not the selection's,
/// and it keeps it once nothing is selected. When new art has taken another selection's look since, it takes the
/// restored selection's.
#[test]
fn undoing_a_weight_step_without_basic_appearance_keeps_the_weight_put_back() {
    let (mut s, _) = three_point_stroke();
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!(s.paint.stroke_width, 4.0);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.stroke_width, 1.0, "undone");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.paint.stroke_width, 4.0, "redone");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.none", json!({}));
    assert_eq!(s.new_art().stroke().map(|st| st.width), Some(1.0), "the next object drawn");

    // The second one is as wide as new art was before the step.
    for other in [7.0, 1.0] {
        let (mut s, a) = three_point_stroke();
        let b = rect(&mut s, 60.0);
        run(&mut s, "stroke.set", json!({"ids": [b.0], "weight": other}));
        run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
        select(&mut s, &[a]);
        run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
        run(&mut s, "stroke.weightUp", json!({}));
        select(&mut s, &[b]);
        assert_eq!(s.paint.stroke_width, other);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.paint.stroke_width, 3.0, "the selection the undo restored, after {other} pt");
    }
}

/// A weight chosen after a step stays through Undo, and Redo gives new art the weight of the stepped stroke. With New
/// Art Has Basic Appearance off, new art has the weight of the selected object's stroke after each.
#[test]
fn undo_and_redo_of_a_weight_step_follow_the_selection_without_basic_appearance() {
    for (basic, undone, redone) in [(true, 9.0, 4.0), (false, 3.0, 7.0)] {
        let (mut s, _) = three_point_stroke();
        run(&mut s, "appearance.setNewArtBasic", json!({"on": basic}));
        run(&mut s, "stroke.weightUp", json!({}));
        run(&mut s, "stroke.set", json!({"weight": 9, "defaultsOnly": true}));
        assert_eq!(s.paint.stroke_width, 9.0, "chosen, basic: {basic}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.paint.stroke_width, undone, "undone, basic: {basic}");

        // The stepped stroke is not the selected one.
        let (mut s, a) = three_point_stroke();
        let b = rect(&mut s, 60.0);
        run(&mut s, "stroke.set", json!({"ids": [b.0], "weight": 7}));
        run(&mut s, "appearance.setNewArtBasic", json!({"on": basic}));
        select(&mut s, &[b]);
        run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
        run(&mut s, "stroke.weightUp", json!({"ids": [a.0]}));
        assert_eq!(s.paint.stroke_width, redone, "stepped, basic: {basic}");
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width(), 4.0, "basic: {basic}");
        assert_eq!(s.paint.stroke_width, redone, "redone, basic: {basic}");
    }
}

/// After a step of strokes that end up with different weights new art keeps its weight, also through Undo. With New Art
/// Has Basic Appearance off it has the weight of the first selected object's stroke after each.
#[test]
fn a_step_of_strokes_of_different_weights_gives_new_art_no_shared_weight() {
    for (basic, stepped, undone) in [(true, 1.0, 1.0), (false, 4.0, 3.0)] {
        let (mut s, a) = three_point_stroke();
        let b = rect(&mut s, 60.0);
        run(&mut s, "stroke.set", json!({"ids": [b.0], "weight": 7}));
        run(&mut s, "appearance.setNewArtBasic", json!({"on": basic}));
        select(&mut s, &[a, b]);
        run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
        assert_eq!(s.paint.stroke_width, 1.0, "setup, basic: {basic}");
        run(&mut s, "stroke.weightUp", json!({}));
        assert_eq!(s.paint.stroke_width, stepped, "stepped, basic: {basic}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.paint.stroke_width, undone, "undone, basic: {basic}");
    }
}

/// With New Art Has Basic Appearance off, a selected dot gives new art no look, so Undo of an undo group with a step of
/// its weight leaves new art the stepped weight.
#[test]
fn undoing_a_group_with_a_weight_step_of_a_dot_leaves_the_weight_of_new_art() {
    let mut s = session();
    let dot = run(&mut s, "path.freehand", json!({"points": [[120, 80]], "style": "brush", "dot": true}));
    let dot = NodeId(dot["id"].as_u64().unwrap());
    run(&mut s, "stroke.set", json!({"ids": [dot.0], "weight": 3}));
    select(&mut s, &[dot]);
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    run(&mut s, "stroke.weightUp", json!({}));
    run(&mut s, "edit.undoGroup.end", json!({}));
    assert_eq!(s.paint.stroke_width, 4.0, "stepped");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.node(dot).unwrap().appearance.stroke_width(), 3.0);
    assert_eq!(s.paint.stroke_width, 4.0, "undone");
}

/// With New Art Has Basic Appearance off, a weight that Undo puts back lasts as long as one set with `defaultsOnly`:
/// through an interaction canceled without a preview, until the next command or preview gives new art the selection's
/// look again. With nothing selected after that command, or when it changes only new art, new art keeps the weight.
#[test]
fn a_weight_put_back_by_undo_lasts_as_long_as_one_set_for_new_art() {
    for (next, weight, undone) in [("select", 3.0), ("preview", 3.0), ("none", 1.0), ("fill", 1.0)]
        .into_iter()
        .flat_map(|(next, weight)| [(next, weight, false), (next, weight, true)])
    {
        let (mut s, a) = three_point_stroke();
        run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
        run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
        if undone {
            run(&mut s, "stroke.weightUp", json!({}));
            run(&mut s, "edit.undo", json!({}));
        }
        assert_eq!(s.paint.stroke_width, 1.0, "undone: {undone}");
        s.begin_interaction("Weight").unwrap();
        s.cancel_interaction().unwrap();
        assert_eq!(s.paint.stroke_width, 1.0, "canceled, undone: {undone}");
        match next {
            "select" => select(&mut s, &[a]),
            "none" => {
                run(&mut s, "select.none", json!({}));
            }
            "fill" => {
                run(&mut s, "paint.setFill", json!({"none": true, "defaultsOnly": true}));
            }
            _ => {
                s.begin_interaction("Move").unwrap();
                s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
                s.cancel_interaction().unwrap();
            }
        }
        assert_eq!(s.paint.stroke_width, weight, "{next}, undone: {undone}");
    }
}

/// A weight step that changes no stroke records no undo step: Undo reverts the edit before it and leaves new art the
/// stepped weight.
#[test]
fn a_weight_step_for_new_art_alone_is_not_an_undo_step() {
    let (mut s, a) = three_point_stroke();
    run(&mut s, "select.none", json!({}));
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "stroke.weightUp", json!({"orNewArt": true}));
    assert_eq!((s.doc().unwrap().history.undo.len(), s.paint.stroke_width), (steps, 2.0), "stepped");
    run(&mut s, "edit.undo", json!({}));
    assert_ne!(s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width(), 3.0, "the edit before it is undone");
    assert_eq!(s.paint.stroke_width, 2.0, "undone");
}

/// An undo group that changes the document color mode records all the paints of new art, so Undo puts back the weight
/// from before the group and Redo the stepped one.
#[test]
fn undoing_a_group_with_a_color_mode_change_puts_back_the_weight_of_new_art() {
    for basic in [true, false] {
        let (mut s, _) = three_point_stroke();
        run(&mut s, "appearance.setNewArtBasic", json!({"on": basic}));
        run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
        let mode = if s.doc().unwrap().doc.color_mode == vectorcraft_doc::ColorMode::Cmyk { "rgb" } else { "cmyk" };
        run(&mut s, "edit.undoGroup.begin", json!({}));
        run(&mut s, "file.documentColorMode", json!({ "mode": mode }));
        run(&mut s, "stroke.weightUp", json!({}));
        run(&mut s, "edit.undoGroup.end", json!({}));
        assert_eq!(s.paint.stroke_width, 4.0, "stepped, basic: {basic}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.paint.stroke_width, 1.0, "undone, basic: {basic}");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.paint.stroke_width, 4.0, "redone, basic: {basic}");
    }
}

/// An undo group does not record the weight of new art: undoing one leaves it, or, with New Art Has Basic Appearance
/// off, gives new art the weight of the restored selection.
#[test]
fn undoing_a_group_with_a_weight_step_does_not_put_back_the_weight_of_new_art() {
    for (basic, weight) in [(true, 4.0), (false, 3.0)] {
        let (mut s, a) = three_point_stroke();
        run(&mut s, "appearance.setNewArtBasic", json!({"on": basic}));
        run(&mut s, "stroke.set", json!({"weight": 1, "defaultsOnly": true}));
        run(&mut s, "edit.undoGroup.begin", json!({}));
        run(&mut s, "stroke.weightUp", json!({}));
        run(&mut s, "edit.undoGroup.end", json!({}));
        assert_eq!(s.paint.stroke_width, 4.0, "stepped, basic: {basic}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width(), 3.0, "basic: {basic}");
        assert_eq!(s.paint.stroke_width, weight, "undone, basic: {basic}");
    }
}

/// With New Art Has Basic Appearance off, a step for new art beside a selected object whose stroke has no paint stays.
#[test]
fn a_weight_step_for_new_art_stays_without_basic_appearance() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    let before = s.paint.stroke_width;
    run(&mut s, "stroke.weightUp", json!({"orNewArt": true}));
    let once = s.paint.stroke_width;
    run(&mut s, "stroke.weightUp", json!({"orNewArt": true}));
    assert!(before < once && once < s.paint.stroke_width, "{before}, {once}, {}", s.paint.stroke_width);
}

/// With nothing selected the next object drawn takes the stepped weight.
#[test]
fn stroke_weight_up_with_nothing_selected_sets_up_new_art() {
    let mut s = session();
    run(&mut s, "select.none", json!({}));
    run(&mut s, "stroke.set", json!({"weight": 2}));
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!(s.paint.stroke_width, 3.0);
    let r = rect(&mut s, 10.0);
    assert_eq!(s.doc().unwrap().doc.node(r).unwrap().appearance.stroke_width(), 3.0);
    assert_eq!(crate::cmd::find_command("stroke.weightUp").unwrap().shortcut, Some("Cmd+Alt+."));
    assert_eq!(crate::cmd::find_command("stroke.weightDown").unwrap().shortcut, Some("Cmd+Alt+,"));
}
