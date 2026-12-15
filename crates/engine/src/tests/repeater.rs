//! The Repeater (Object › Repeat › Repeater, the Repeater panel and tool), driven through
//! `Session::execute`.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeKind, RepeatKind};
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::clip::{assert_outputs_agree, id_of, opaque, render, select};
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

/// A 100 point boundary and a 10 point square, selected.
fn shapes(s: &mut Session) -> (NodeId, NodeId) {
    let boundary = rect(s, 0.0, 0.0, 100.0, 100.0);
    let square = rect(s, 0.0, 0.0, 10.0, 10.0);
    select(s, &[boundary, square]);
    (boundary, square)
}

fn info(s: &mut Session) -> Value {
    s.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0].clone()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn make_puts_the_shapes_then_the_largest_object_as_the_boundary() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let before = undo_steps(&s);
    let r = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    assert_eq!(undo_steps(&s), before + 1);
    let d = &s.doc().unwrap().doc;
    let NodeKind::Repeat(spec) = &d.node(r).unwrap().kind else { panic!("a Repeat") };
    assert!(matches!(spec.kind, RepeatKind::Repeater(_)));
    assert_eq!(spec.source.iter().map(|n| n.id).collect::<Vec<_>>(), [square, boundary]);
    let i = info(&mut s);
    assert_eq!((i["extentW"].clone(), i["spaceX"].clone(), i["clipped"].clone()), (json!(10.0), json!(2.5), json!(true)));
    assert!(i["copies"].as_u64().unwrap() > 1);
    assert_eq!(i["boundary"], json!(boundary.0));
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(r).is_none() && d.node(boundary).is_some() && d.node(square).is_some(), "one step undoes the make");
}

#[test]
fn make_chooses_the_default_boundary_from_paths_even_with_larger_grouped_art() {
    let mut s = session();
    let large = rect(&mut s, 0.0, 0.0, 80.0, 80.0);
    let boundary = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    select(&mut s, &[large]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    select(&mut s, &[group, boundary]);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let node = s.doc().unwrap().doc.node(id).unwrap();
    let NodeKind::Repeat(spec) = &node.kind else { panic!("a Repeat") };
    assert_eq!(spec.source.iter().map(|node| node.id).collect::<Vec<_>>(), [group, boundary]);
    assert_eq!(info(&mut s)["boundary"], json!(boundary.0));
}

#[test]
fn make_takes_its_options_and_a_named_boundary() {
    let mut s = session();
    let (_, square) = shapes(&mut s);
    // The smaller object named as the boundary: the larger one is repeated in it.
    s.execute("object.repeater.make", &json!({"boundary": square.0, "extentW": 20, "shiftX": 50, "flipRowsVertical": true})).unwrap();
    let i = info(&mut s);
    assert_eq!((i["extentW"].clone(), i["shiftX"].clone(), i["flipRowsVertical"].clone()), (json!(20.0), json!(50.0), json!(true)));
    assert_eq!(i["boundary"], json!(square.0));
}

#[test]
fn make_refuses_what_it_cannot_build() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let err = |s: &mut Session, p: Value| s.execute("object.repeater.make", &p).unwrap_err().to_string();
    assert!(err(&mut s, json!({"extentW": 0})).contains("extentW"));
    assert!(err(&mut s, json!({"content": 2000})).contains("content"));
    for shift in [-1001, 1001] {
        assert!(err(&mut s, json!({"shiftX": shift})).contains("shiftX"));
        assert!(err(&mut s, json!({"shiftY": shift})).contains("shiftY"));
    }
    assert!(err(&mut s, json!({"spaceX": -10})).contains("spaceX"));
    assert!(err(&mut s, json!({"angle": "45"})).contains("angle"));
    assert!(err(&mut s, json!({"clipped": 1})).contains("clipped"));
    assert!(err(&mut s, json!({"boundary": 999})).contains("not one of the objects"));
    select(&mut s, &[square]);
    assert!(err(&mut s, json!({})).contains("two or more"));
    // A group is not a boundary.
    select(&mut s, &[boundary]);
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    select(&mut s, &[group, square]);
    assert!(err(&mut s, json!({"boundary": group.0})).contains("path or compound path"));
    let mut repeats = 0;
    for l in &s.doc().unwrap().doc.layers {
        l.walk(&mut |n| repeats += usize::from(matches!(n.kind, NodeKind::Repeat(_))));
    }
    assert_eq!(repeats, 0, "nothing was made");
}

#[test]
fn options_change_the_layout_as_one_step_and_nothing_changed_is_no_step() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let copies = info(&mut s)["copies"].as_u64().unwrap();
    let before = undo_steps(&s);
    let v = s.execute("object.repeater.options", &json!({"spaceX": 22.5, "spaceY": 22.5})).unwrap();
    assert_eq!(v["changed"], 1);
    assert_eq!(undo_steps(&s), before + 1);
    assert!(info(&mut s)["copies"].as_u64().unwrap() < copies, "wider gaps, fewer copies");
    let v = s.execute("object.repeater.options", &json!({"spaceX": 22.5})).unwrap();
    assert_eq!(v["changed"], 0);
    assert_eq!(undo_steps(&s), before + 1, "no change, no step");
    // A bad value changes nothing.
    assert!(s.execute("object.repeater.options", &json!({"extentH": -1})).is_err());
    assert_eq!(info(&mut s)["extentH"], json!(10.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(info(&mut s)["copies"].as_u64().unwrap(), copies);
}

#[test]
fn options_name_only_repeaters() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    let e = s.execute("object.repeater.options", &json!({"ids": [boundary.0], "spaceX": 1})).unwrap_err().to_string();
    assert!(e.contains("not a Repeater"), "{e}");
    select(&mut s, &[boundary]);
    assert!(s.execute("object.repeater.options", &json!({"spaceX": 1})).unwrap_err().to_string().contains("select a Repeater"));
}

#[test]
fn the_other_repeat_commands_leave_a_repeater_alone() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert!(s.execute("object.repeat.options", &json!({"hSpacing": 5})).unwrap_err().to_string().contains("object.repeater.options"));
    assert!(s.execute("object.repeat.radial", &json!({})).unwrap_err().to_string().contains("release the Repeater"));
}

#[test]
fn release_gives_back_the_shapes_and_the_boundary() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let ids: Vec<u64> = s.execute("object.repeat.release", &json!({})).unwrap()["ids"].as_array().unwrap().iter().filter_map(Value::as_u64).collect();
    assert_eq!(ids, [square.0, boundary.0]);
    let d = &s.doc().unwrap().doc;
    assert!(matches!(d.node(boundary).unwrap().kind, NodeKind::Path { clipping: false, .. }), "the boundary keeps its paint");
}

#[test]
fn expand_gives_a_clip_group_of_plain_copies() {
    let mut s = session();
    shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let copies = info(&mut s)["copies"].as_u64().unwrap() as usize;
    s.execute("object.repeat.expand", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let n = d.node(r).unwrap();
    let NodeKind::Group { children, clip: true } = &n.kind else { panic!("a clip group") };
    assert_eq!(children.len(), copies + 1);
    let mut ids: Vec<NodeId> = vec![];
    n.walk(&mut |c| ids.push(c.id));
    assert!(ids.iter().all(|id| *id != NodeId(0)), "every expanded node has an id");
}

#[test]
fn the_copies_draw_clipped_on_screen_and_in_svg_and_pdf() {
    let mut s = session();
    let boundary = id_of(&s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let square = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setStroke", &json!({"ids": [square.0], "none": true})).unwrap();
    select(&mut s, &[boundary, square]);
    s.execute("object.repeater.make", &json!({"spaceX": 0, "spaceY": 0})).unwrap();
    let r = render(&s);
    assert!(opaque(&r, 50, 50), "a copy at the center");
    assert!(!opaque(&r, 2, 2), "the corner is outside the circle");
    assert_outputs_agree(&mut s, &[(50, 50), (2, 2), (98, 98), (50, 1), (15, 15)]);
}

#[test]
fn a_repeater_survives_a_save_and_reopen() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"shiftY": 25, "angle": 30, "verticalFirst": true})).unwrap();
    let before = s.doc().unwrap().doc.layers.clone();
    let bytes = vectorcraft_format::save(&s.active().unwrap().doc, false);
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "r.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    assert_eq!(o.doc().unwrap().doc.layers, before);
}

#[test]
fn the_tool_makes_a_repeater_from_a_click_on_the_boundary() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 60.0, 60.0);
    let square = rect(&mut s, 80.0, 80.0, 10.0, 10.0);
    select(&mut s, &[square]);
    s.select_tool("pen", ViewInfo::default()).unwrap();
    s.execute("object.repeater.tool", &json!({})).unwrap();
    assert_eq!(s.tool_id(), vectorcraft_tools::repeater::ID);
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 30.0, 30.0), v).unwrap();
    let back = s.pointer(&PointerEvent::new(PointerKind::Up, 30.0, 30.0), v).unwrap();
    assert_eq!(back, [UiRequest::SwitchTool("pen".into())], "back to the tool before");
    let st = s.doc().unwrap();
    let [r] = st.selection.objects.as_slice() else { panic!("the Repeater is selected") };
    let NodeKind::Repeat(spec) = &st.doc.node(*r).unwrap().kind else { panic!("a Repeat") };
    assert_eq!(spec.boundary().map(|b| b.id), Some(boundary));
}

#[test]
fn make_refuses_boundaries_without_area_without_editing() {
    use std::sync::Arc;

    use craft_geom::{PathData, Rect, shapes as geometry};

    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    for path in [PathData::default(), geometry::rectangle(Rect::new(0.0, 0.0, 0.0, 50.0)), geometry::rectangle(Rect::new(0.0, 0.0, 50.0, 0.0))] {
        let d = Arc::make_mut(&mut s.active_mut().unwrap().doc);
        let NodeKind::Path { path: stored, .. } = &mut d.node_mut(boundary).unwrap().kind else { panic!("a path") };
        *stored = path;
        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let steps = undo_steps(&s);
        assert!(s.execute("object.repeater.make", &json!({"boundary": boundary.0})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_steps(&s), steps);
    }
}

#[test]
fn a_null_boundary_is_an_error_without_an_edit_or_undo_step() {
    let mut s = session();
    shapes(&mut s);
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let steps = undo_steps(&s);
    let err = s.execute("object.repeater.make", &json!({"boundary": null})).unwrap_err().to_string();
    assert!(err.contains("boundary") && err.contains("object id"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn choosing_the_repeater_tool_twice_keeps_the_tool_to_go_back_to() {
    let mut s = session();
    let view = ViewInfo::default();
    s.select_tool("pen", view).unwrap();
    s.execute("object.repeater.tool", &json!({})).unwrap();
    s.execute("object.repeater.tool", &json!({})).unwrap();
    let back = s.tool_key(vectorcraft_tools::ToolKey::Escape, vectorcraft_tools::Mods::default(), view).unwrap();
    assert_eq!(back, [UiRequest::SwitchTool("pen".into())]);
}

#[test]
fn options_validate_every_repeater_before_editing_any() {
    let mut s = session();
    shapes(&mut s);
    let wide = id_of(&s.execute("object.repeater.make", &json!({"extentW": 30})).unwrap());
    shapes(&mut s);
    let narrow = id_of(&s.execute("object.repeater.make", &json!({"extentW": 10})).unwrap());
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &json!({"ids": [wide.0, narrow.0], "spaceX": -20})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn finite_options_whose_steps_overflow_are_refused() {
    let mut s = session();
    shapes(&mut s);
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &json!({"extentW": f64::MAX, "spaceX": f64::MAX})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &json!({"extentH": f64::MAX, "spaceY": f64::MAX})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn repeater_revision_arrange_keeps_history_at_boundary() {
    let mut s = session();
    let (boundary, art) = shapes(&mut s);
    let extra = rect(&mut s, 20.0, 20.0, 5.0, 5.0);
    // Include an explicit boundary with two source shapes.
    select(&mut s, &[art, extra, boundary]);
    s.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap();
    select(&mut s, &[art]);
    let before = undo_steps(&s);
    s.execute("object.arrange.bringForward", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[extra]);
    let redo = s.doc().unwrap().history.redo.len();
    for cmd in ["object.arrange.bringForward", "object.arrange.bringToFront"] {
        s.execute(cmd, &json!({})).unwrap();
        assert_eq!(undo_steps(&s), before);
        assert_eq!(s.doc().unwrap().history.redo.len(), redo);
    }
    select(&mut s, &[boundary, extra]);
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), before);
    select(&mut s, &[boundary]);
    s.execute("object.arrange.sendBackward", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), before);
    assert_eq!(s.doc().unwrap().history.redo.len(), redo);
}

#[test]
fn repeater_revision_expand_selects_releasable_clip() {
    for (clipped, empty) in [(false, false), (true, false), (true, true)] {
        let mut s = session();
        shapes(&mut s);
        let r = id_of(&s.execute("object.repeater.make", &json!({"clipped": clipped})).unwrap());
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(r).unwrap();
        n.opacity = 0.4;
        if empty {
            let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a Repeat node") };
            spec.source.clear();
        }
        s.execute("object.repeat.expand", &json!({})).unwrap();
        let n = s.doc().unwrap().doc.node(r).unwrap();
        assert_eq!(n.clips(), clipped && !empty);
        assert_eq!(n.opacity, 0.4);
        assert_eq!(s.doc().unwrap().selection.objects, vec![r]);
        if clipped && !empty {
            s.execute("object.clippingMask.release", &json!({})).unwrap();
            assert!(!s.doc().unwrap().doc.node(r).unwrap().clips());
        }
    }
}
