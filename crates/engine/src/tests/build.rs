//! Tests for Shape Builder, Live Paint and Image Trace commands and tools.

use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

include!("support/build.rs");

/// When `tool.setOption` names no tool, the option is set on the tool that was active when the
/// call arrived (the Shape Builder), even when finishing its merge replays a held Cmd press that
/// switches to the Selection tool.
#[test]
fn shape_builder_option_set_while_a_cmd_press_is_held_goes_to_the_shape_builder() {
    let v = ViewInfo::default();
    let mut s = session();
    s.select_tool("shapeBuilder", v).unwrap();
    s.set_tool_option_cmd(&json!({"key": "pickColorFrom", "value": "swatches"})).unwrap();
    square_row(&mut s);
    click_row(&mut s, v);
    s.pointer(&PointerEvent::new(PointerKind::Down, 305.0, 10.0).with_mods(Mods { cmd: true, ..Default::default() }), v).unwrap();
    assert!(s.tool_editing(), "the press is held");
    let out = s.set_tool_option_cmd(&json!({"key": "pickColorFrom", "value": "artwork"})).unwrap();
    assert_eq!(s.tool_id(), "selection", "the held press lent the selection tool");
    assert_eq!(s.lender.as_ref().map(|t| t.id()), Some("shapeBuilder"));
    assert_eq!(out["pickColorFrom"], json!("artwork"));
    assert_eq!(s.lender.as_ref().map(|t| t.options()["pickColorFrom"].clone()), Some(json!("artwork")));
    // Named while it waits, the Shape Builder is read where it waits, not made afresh from the
    // preferences.
    s.lender.as_mut().unwrap().set_option("pickColorFrom", &json!("swatches"));
    let read = s.set_tool_option_cmd(&json!({"tool": "shapeBuilder"})).unwrap();
    assert_eq!(read["pickColorFrom"], json!("swatches"), "read from the waiting tool");
    // A value set on it counts as set on the tool chosen.
    s.tool_set_since_reset = false;
    s.set_tool_option_cmd(&json!({"tool": "shapeBuilder", "key": "highlightFill", "value": false})).unwrap();
    assert!(s.tool_set_since_reset(), "the tool chosen was set");
    assert_eq!(s.lender.as_ref().map(|t| t.options()["highlightFill"].clone()), Some(json!(false)));
}

/// A merge computed for the tool Cmd lent the selection tool's drag away from is applied before
/// a command too.
#[test]
fn shape_builder_merge_of_the_lending_tool_comes_first() {
    let v = ViewInfo::default();
    let mut s = session();
    square_row(&mut s);
    click_row(&mut s, v);
    let lent = s.make_tool("selection");
    s.lender = Some(std::mem::replace(&mut s.tool, lent));
    assert!(s.tool_editing());
    let journal = s.journal.len();
    s.execute("object.move", &json!({"dx": 0, "dy": 100})).unwrap();
    assert!(!s.tool_editing());
    assert_eq!(s.journal.since(journal).first().map(|j| j.0.as_str()), Some("shapeBuilder.merge"));
    assert_eq!(s.tool_id(), "selection", "the lent tool stays active until the release");
    assert_eq!(s.lender.as_ref().map(|t| t.id()), Some("shapeBuilder"));
}

/// With Pick Color From Color Swatches, a merge fills with the fill chosen while the Shape Builder
/// is active, and the Gradient panel's eyedropper samples into a stop of that fill's gradient.
#[test]
fn shape_builder_merge_fills_with_the_chosen_fill() {
    let mut s = session();
    let (a, b) = two(&mut s);
    s.execute("swatch.new", &json!({"name": "Leaf", "color": "#00ff00"})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("shapeBuilder", v).unwrap();
    s.set_tool_option_cmd(&json!({"tool": "shapeBuilder", "values": {"pickColorFrom": "swatches"}})).unwrap();
    let (a0, b0) = (node(&s, a), node(&s, b));
    s.execute("paint.setFill", &json!({"swatch": "Leaf"})).unwrap();
    let leaf = s.paint.fill.clone();
    assert_eq!((node(&s, a), node(&s, b)), (a0, b0), "the selected paths keep their paint");
    // The tool's merge fills with the chosen swatch.
    s.pointer(&PointerEvent::new(PointerKind::Down, 25.0, 50.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 75.0, 50.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 75.0, 50.0), v).unwrap();
    assert_eq!(s.journal.last().unwrap().0, "shapeBuilder.merge");
    let d = &s.doc().unwrap().doc;
    let fills: Vec<Paint> = d.children(d.default_layer()).into_iter().flatten().map(|n| n.appearance.fill_paint()).collect();
    assert!(fills.contains(&leaf), "a merged shape filled with the swatch: {fills:?}");
    // A gradient and the Gradient panel's eyedropper sample into a stop of the gradient the tool
    // paints with, and the art keeps its paint.
    let art = |s: &Session| -> Vec<Node> {
        let d = &s.doc().unwrap().doc;
        d.children(d.default_layer()).into_iter().flatten().map(|n| Node::clone(n)).collect()
    };
    let before = art(&s);
    s.execute("paint.editGradient", &json!({"stroke": false, "kind": "linear"})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("stop", &json!("shapeBuilder"));
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 25.0, 50.0), v).unwrap();
    }
    let Paint::Gradient(g) = &s.paint.fill else { panic!("the tool's fill is not a gradient") };
    assert_eq!(Paint::solid(g.gradient.stops[1].color), leaf, "the sampled stop");
    assert_eq!(art(&s), before, "the art keeps its paint");
    // Armed again, a pick whose stop went away when the Stroke proxy came to the front (the
    // selection's stroke), also after the stop was cleared first, ends without copying an
    // appearance onto the art.
    for clear in [false, true] {
        s.select_tool("shapeBuilder", v).unwrap();
        s.fill_active = true;
        s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
        s.select_tool("eyedropper", v).unwrap();
        s.set_tool_option("stop", &json!("shapeBuilder"));
        if clear {
            s.execute("gradient.selectStop", &json!({"index": null})).unwrap();
        }
        s.fill_active = false;
        assert_eq!(s.selected_stop(), None);
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 25.0, 50.0), v).unwrap();
        }
        assert_eq!(art(&s), before, "the art keeps its paint (cleared first: {clear})");
    }
    // With the Stroke proxy in front, a stop of the selection's stroke gradient is the selection's,
    // and the pick samples into it.
    s.execute("paint.editGradient", &json!({"stroke": true, "kind": "linear"})).unwrap();
    assert_ne!(art(&s), before, "the selection takes the stroke gradient");
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("stop", &json!("shapeBuilder"));
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 25.0, 50.0), v).unwrap();
    }
    assert_eq!(s.journal.last().unwrap().0, "paint.sampleColor", "the pick samples into the selection's stop");
    // A pick armed for a stop of the tool's fill does not sample into a stop selected since on
    // the selection's stroke: it ends.
    s.select_tool("shapeBuilder", v).unwrap();
    s.fill_active = true;
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("stop", &json!("shapeBuilder"));
    s.fill_active = false;
    let stops = json!([{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#000000"}]);
    s.execute("paint.editGradient", &json!({"stroke": true, "stops": stops})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    let armed = art(&s);
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 25.0, 50.0), v).unwrap();
    }
    assert_eq!(art(&s), armed, "the selection's stroke keeps its stops");
    s.execute("gradient.selectStop", &json!({"index": null})).unwrap();
    // A pick armed for another tool is not that stop's: with no stop selected, its click copies
    // the appearance as usual.
    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("stop", &json!("selection"));
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 25.0, 50.0), v).unwrap();
    }
    assert_eq!(s.journal.last().unwrap().0, "appearance.copyFrom");
    // Choosing another tool drops the stop a pick was armed for.
    s.select_tool("shapeBuilder", v).unwrap();
    s.fill_active = true;
    s.execute("paint.editGradient", &json!({"stroke": false, "kind": "linear"})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("stop", &json!("shapeBuilder"));
    assert!(s.stop_pick.is_some(), "the pick is armed for the tool's stop");
    s.select_tool("selection", v).unwrap();
    assert!(s.stop_pick.is_none(), "another tool was chosen");
    // Armed while the Eyedropper waits for a Cmd-drag it lent the Selection tool to, the pick
    // still ends once the Stroke proxy comes to the front.
    s.select_tool("shapeBuilder", v).unwrap();
    s.fill_active = true;
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.select_tool("eyedropper", v).unwrap();
    let lent = s.make_tool("selection");
    s.lender = Some(std::mem::replace(&mut s.tool, lent));
    s.set_tool_options(Some("eyedropper"), json!({"stop": "shapeBuilder"}).as_object().unwrap());
    s.give_back_tool(v).unwrap();
    assert_eq!(s.tool_id(), "eyedropper");
    s.fill_active = false;
    let (armed, journal) = (art(&s), s.journal.len());
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 25.0, 50.0), v).unwrap();
    }
    assert_eq!(art(&s), armed, "the art keeps its paint (armed during a loan)");
    let ran: Vec<&str> = s.journal.since(journal).iter().map(|j| j.0.as_str()).collect();
    assert!(!ran.contains(&"appearance.copyFrom"), "{ran:?}");
}

#[test]
fn live_paint_fill_same_paint_is_no_op() {
    let mut s = session();
    let g = live(&mut s);
    let drag = json!({"group": g.0, "point": [25, 50], "points": [[25, 50], [125, 50]], "color": "#00ff00"});
    s.execute("livePaint.fill", &drag).unwrap();
    redo_waiting_and_saved(&mut s, g);
    // A color used since stays the newest recent color and the last color.
    let blue = Color::rgb(0.0, 0.0, 1.0);
    s.remember_paint_now(&Paint::solid(blue));
    let recent = (s.recent_colors.clone(), s.last_solid);
    let mut before = snapshot(&s);
    let click = s.execute("livePaint.fill", &json!({"group": g.0, "point": [75, 50], "color": "#00ff00"})).unwrap();
    let face = vectorcraft_tools::builder::face_at(&node(&s, g), Point::new(75.0, 50.0)).unwrap().id;
    assert_eq!(click, json!({"group": g.0, "face": face.0, "count": 1}), "the usual reply");
    assert_unchanged(&mut s, &mut before, "a click on a face with the paint");
    s.execute("livePaint.fill", &drag).unwrap();
    assert_unchanged(&mut s, &mut before, "a drag over faces with the paint");
    // Without a group, the click finds the Live Paint group among the selected objects.
    s.execute("livePaint.fill", &json!({"point": [125, 50], "color": "#00ff00"})).unwrap();
    assert_unchanged(&mut s, &mut before, "a click in the selected group");
    assert_eq!((s.recent_colors.clone(), s.last_solid), recent, "the recent colors are as they were");
    // A drag that reaches one face without the paint is one undo step and remembers the color.
    let red = Paint::solid(Color::from_hex("#ff0000").unwrap());
    for x in [25, 75] {
        s.execute("livePaint.fill", &json!({"group": g.0, "point": [x, 50], "color": "#ff0000"})).unwrap();
    }
    s.remember_paint_now(&Paint::solid(blue));
    let depth = s.doc().unwrap().history.undo.len();
    s.execute("livePaint.fill", &json!({"group": g.0, "point": [25, 50], "points": [[25, 50], [125, 50]], "color": "#ff0000"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1);
    assert_eq!(Paint::solid(s.last_solid), red);
    let gn = node(&s, g);
    for x in [25.0, 75.0, 125.0] {
        assert_eq!(vectorcraft_tools::builder::face_at(&gn, Point::new(x, 50.0)).unwrap().appearance.fill_paint(), red, "{x}");
    }
}

#[test]
fn live_paint_stroke_edge_same_paint_and_width_is_no_op() {
    let mut s = session();
    let g = live(&mut s);
    let call = json!({"group": g.0, "point": [100, 50], "color": "#ff0000", "width": 3});
    let first = s.execute("livePaint.strokeEdge", &call).unwrap();
    redo_waiting_and_saved(&mut s, g);
    s.remember_paint_now(&Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let last = s.last_solid;
    let mut before = snapshot(&s);
    assert_eq!(s.execute("livePaint.strokeEdge", &call).unwrap(), first, "the usual reply");
    assert_unchanged(&mut s, &mut before, "an edge with the paint and the width");
    assert_eq!(s.last_solid, last, "the last color is as it was");
    // Another width is an edit.
    s.execute("livePaint.strokeEdge", &json!({"group": g.0, "point": [100, 50], "color": "#ff0000", "width": 2})).unwrap();
    assert_eq!(history_state(&s).0, before.1.0 + 1);
}

/// #3098: a trace made away from the command (off the UI thread) and handed in makes the command's
/// own edit, as one undo step; Cancel stops it; once its image has changed it no longer applies.
#[test]
fn a_trace_run_hands_its_trace_to_the_command() {
    let p = json!({"params": {"ignoreWhite": true}});
    let mut direct = session();
    image_doc(&mut direct);
    let want = direct.execute("imageTrace.make", &p).unwrap();
    let mut s = session();
    let img = image_doc(&mut s);
    let run = cmd::TraceRun::prepare(&s, "imageTrace.make", &p).unwrap();
    assert_eq!((run.command(), run.params()["id"].as_u64(), run.image_size()), ("imageTrace.make", Some(img.0), (100, 100)));
    let total = std::sync::atomic::AtomicU64::new(0);
    let traced = run
        .run(&|_, t| {
            total.fetch_max(t, std::sync::atomic::Ordering::Relaxed);
            true
        })
        .unwrap();
    assert!(total.into_inner() > 0, "the layers are counted");
    assert!(run.current(&s));
    traced.hand_in(&mut s);
    let got = s.execute(run.command(), run.params()).unwrap();
    assert!(s.trace_hand_off.is_none(), "taken");
    assert_eq!(got, want);
    let g = NodeId(got["id"].as_u64().unwrap());
    assert_eq!(node(&s, g), node(&direct, g));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(node(&s, img).kind, NodeKind::Image(_)), "one undo step");

    assert!(matches!(run.run(&|_, _| false), Err(EngineError::Cancelled)));
    assert!(matches!(cmd::TraceRun::prepare(&s, "imageTrace.release", &p), Err(EngineError::Other(_))));
    // The image moved meanwhile: the run no longer applies, and the command traces it anew.
    let traced = run.run(&|_, _| true).unwrap();
    s.execute("object.move", &json!({"ids": [img.0], "dx": 10, "dy": 0})).unwrap();
    assert!(!run.current(&s));
    traced.hand_in(&mut s);
    let moved = s.execute(run.command(), run.params()).unwrap();
    assert!(s.trace_hand_off.is_none(), "dropped");
    let bb = outline(&traced_paths(&node(&s, NodeId(moved["id"].as_u64().unwrap())))[0]).0.bounds().unwrap();
    assert!((bb.center().x - 160.0).abs() < 1.5, "traced where the image is now: {bb:?}");
}

/// An image locked while its trace runs is left as it is: both trace commands refuse the trace handed
/// in and drop it. A run that names a locked image is refused before it traces.
#[test]
fn a_trace_run_leaves_an_image_locked_meanwhile() {
    for command in ["imageTrace.make", "imageTrace.makeAndExpand"] {
        let mut s = session();
        let img = image_doc(&mut s);
        let run = cmd::TraceRun::prepare(&s, command, &json!({})).unwrap();
        let traced = run.run(&|_, _| true).unwrap();
        s.execute("object.setProps", &json!({"ids": [img.0], "locked": true})).unwrap();
        let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let error = format!("object {} is hidden or locked, or on a locked artboard", img.0);
        traced.hand_in(&mut s);
        let e = s.execute(run.command(), run.params()).unwrap_err().to_string();
        assert!(e.ends_with(&error), "{command}: {e}");
        assert!(s.trace_hand_off.is_none(), "{command}: dropped");
        assert_eq!(s.doc().unwrap().doc, before, "{command}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{command}");
        let refused = cmd::TraceRun::prepare(&s, command, &json!({"id": img.0})).err().unwrap().to_string();
        assert!(refused.ends_with(&error), "{command}: {refused}");
    }
}

/// A trace made in one document applies only there: in another document with the same image,
/// object and settings, the run no longer applies, and both trace commands drop the trace handed
/// in and trace that document's own image, as one undo step.
#[test]
fn a_trace_run_applies_only_in_its_own_document() {
    let p = json!({"params": {"ignoreWhite": true}});
    for command in ["imageTrace.make", "imageTrace.makeAndExpand"] {
        let mut direct = session();
        image_doc(&mut direct);
        let want = direct.execute(command, &p).unwrap();
        let mut s = session();
        let img = image_doc(&mut s);
        let a = s.active_index().unwrap();
        let copy = (*s.doc().unwrap().doc).clone();
        let run = cmd::TraceRun::prepare(&s, command, &p).unwrap();
        let traced = run.run(&|_, _| true).unwrap();
        let b = s.add_document(copy, None);
        assert_ne!(s.documents()[a].uid, s.documents()[b].uid);
        assert!(!run.current(&s), "{command}: another document");
        assert!(s.set_active(a));
        assert!(run.current(&s), "{command}: its own document");
        assert!(s.set_active(b));
        traced.hand_in(&mut s);
        let got = s.execute(run.command(), run.params()).unwrap();
        assert!(s.trace_hand_off.is_none(), "{command}: dropped");
        assert_eq!(got, want, "{command}");
        let g = NodeId(got["id"].as_u64().unwrap());
        assert_eq!(node(&s, g), node(&direct, g), "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(matches!(node(&s, img).kind, NodeKind::Image(_)), "{command}: one undo step");
        assert!(s.set_active(a));
        assert!(matches!(node(&s, img).kind, NodeKind::Image(_)), "{command}: the first document is untouched");
    }
}

/// A trace prepared before File › Revert doesn't apply after it, even when the document keeps its
/// uid and the restored image, object and settings are the same: both trace commands drop the
/// trace handed in and trace the restored image again, as one undo step. Reverting another
/// document, or a revert that fails, leaves the run current, and a trace prepared after the revert
/// applies as usual.
#[test]
fn a_trace_run_prepared_before_a_revert_does_not_apply_after_it() {
    let p = json!({"params": {"ignoreWhite": true}});
    for command in ["imageTrace.make", "imageTrace.makeAndExpand"] {
        let mut direct = session();
        image_doc(&mut direct);
        let want = direct.execute(command, &p).unwrap();
        let mut s = session();
        let img = image_doc(&mut s);
        let a = s.active_index().unwrap();
        let copy = (*s.doc().unwrap().doc).clone();
        let run = cmd::TraceRun::prepare(&s, command, &p).unwrap();
        let traced = run.run(&|_, _| true).unwrap();
        let b = s.add_document(copy.clone(), None);
        assert!(s.replace_document(b, copy.clone()));
        assert!(s.set_active(a));
        assert!(run.current(&s) && !run.reverted(&s), "{command}: another document reverted");
        assert!(!s.replace_document(s.documents().len(), copy.clone()));
        assert!(run.current(&s) && !run.reverted(&s), "{command}: a revert that failed");
        let (uid, reverts) = (s.doc().unwrap().uid, s.doc().unwrap().reverts);
        assert!(s.replace_document(a, copy));
        assert_eq!(s.doc().unwrap().uid, uid, "{command}: the tab keeps its uid");
        assert_eq!(s.doc().unwrap().reverts, reverts + 1, "{command}");
        assert!(!run.current(&s), "{command}: reverted");
        assert!(run.reverted(&s), "{command}");
        traced.hand_in(&mut s);
        let traces = cmd::TraceRun::traces_on_this_thread();
        let got = s.execute(run.command(), run.params()).unwrap();
        assert_eq!(cmd::TraceRun::traces_on_this_thread(), traces + 1, "{command}: traced again");
        assert!(s.trace_hand_off.is_none(), "{command}: dropped");
        assert_eq!(got, want, "{command}");
        let g = NodeId(got["id"].as_u64().unwrap());
        assert_eq!(node(&s, g), node(&direct, g), "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(matches!(node(&s, img).kind, NodeKind::Image(_)), "{command}: one undo step");
        // A trace prepared after the revert is handed in and applied without tracing again.
        let after = cmd::TraceRun::prepare(&s, command, run.params()).unwrap();
        let traced = after.run(&|_, _| true).unwrap();
        assert!(after.current(&s) && !after.reverted(&s), "{command}: prepared after the revert");
        traced.hand_in(&mut s);
        let traces = cmd::TraceRun::traces_on_this_thread();
        s.execute(after.command(), after.params()).unwrap();
        assert_eq!(cmd::TraceRun::traces_on_this_thread(), traces, "{command}: the trace handed in applied");
    }
}

/// A plug-in run that calls Image Trace and then fails leaves a trace handed in for the command in
/// place, as it leaves the document.
#[test]
fn a_failed_plugin_run_keeps_a_handed_in_trace() {
    use vectorcraft_plugins::wat as tpl;
    let (id, cmd, args) = ("test.engine.calltrace", "imageTrace.make", r#"{"params":{"ignoreWhite":true}}"#);
    let mut s = session();
    s.allow_plugin_grants_from_requests();
    image_doc(&mut s);
    let p: Value = serde_json::from_str(args).unwrap();
    let run = cmd::TraceRun::prepare(&s, cmd, &p).unwrap();
    run.run(&|_, _| true).unwrap().hand_in(&mut s);
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["{cmd}"]}}"#);
    let imports = format!(
        r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "{}") (data (i32.const 0x2100) "{}")"#,
        tpl::string(cmd),
        tpl::string(args)
    );
    let first =
        format!("(drop (call $vc_call (i32.const 0x2000) (i32.const {}) (i32.const 0x2100) (i32.const {}))) unreachable", cmd.len(), args.len());
    let wasm = wat::parse_str(tpl::with_imports(&manifest, &imports, &first, "{}")).unwrap();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true})).unwrap();
    assert!(s.execute("plugin.run", &json!({"id": id, "ids": []})).is_err());
    assert!(s.trace_hand_off.is_some(), "the trace is still handed in");
    assert!(s.execute(cmd, &p).is_ok());
    assert!(s.trace_hand_off.is_none(), "taken");
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// `image_doc`'s image with its disc 20 px to the left: the same size, other pixels.
fn moved_disc_png() -> Vec<u8> {
    vectorcraft_trace::Raster::from_fn(100, 100, |x, y| {
        let (dx, dy) = (x as f64 + 0.5 - 30.0, y as f64 + 0.5 - 50.0);
        if dx * dx + dy * dy <= 900.0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }
    })
    .encode_png()
}

/// The middle of the first traced path of the Image Trace object the reply `r` names, in x.
fn traced_center_x(s: &Session, r: &Value) -> f64 {
    outline(&traced_paths(&node(s, NodeId(r["id"].as_u64().unwrap())))[0]).0.bounds().unwrap().center().x
}

/// A trace made away from its command no longer applies once the pixels under its image's key
/// change, though the object, its image record and the settings stay as they were; both commands
/// then trace the pixels there now. The same bytes in another allocation still apply.
#[test]
fn a_trace_run_needs_the_pixels_it_traced() {
    let p = json!({"params": {"ignoreWhite": true}});
    for command in ["imageTrace.make", "imageTrace.makeAndExpand"] {
        let mut s = session();
        image_doc(&mut s);
        let run = cmd::TraceRun::prepare(&s, command, &p).unwrap();
        let traced = run.run(&|_, _| true).unwrap();
        // The same bytes, allocated anew: still current.
        let same = s.doc().unwrap().doc.images["img1"].bytes.to_vec();
        set_image_data(&mut s, "img1", Some(same));
        assert!(run.current(&s), "{command}: equal bytes");
        // Other pixels under the same key: no longer current, and the hand-off is dropped.
        set_image_data(&mut s, "img1", Some(moved_disc_png()));
        assert!(!run.current(&s), "{command}: other pixels");
        traced.hand_in(&mut s);
        let r = s.execute(command, run.params()).unwrap();
        assert!(s.trace_hand_off.is_none(), "{command}: dropped");
        // The disc is now at image x 30, which the ×2 placement at 50 puts at 110.
        let x = traced_center_x(&s, &r);
        assert!((x - 110.0).abs() < 1.5, "{command}: traced the pixels there now, at {x}");
    }
}

/// Tracing an Image Trace object again follows the same rule: once the pixels of the image it
/// holds change, a run made before no longer applies, and the command traces the pixels there now.
#[test]
fn a_trace_run_of_an_image_trace_object_needs_its_pixels() {
    let p = json!({"params": {"ignoreWhite": true}});
    let mut s = session();
    image_doc(&mut s);
    let g = s.execute("imageTrace.make", &p).unwrap()["id"].as_u64().unwrap();
    let again = json!({"id": g, "params": {"ignoreWhite": true}});
    let run = cmd::TraceRun::prepare(&s, "imageTrace.make", &again).unwrap();
    assert_eq!(run.target(), NodeId(g));
    let traced = run.run(&|_, _| true).unwrap();
    assert!(run.current(&s));
    set_image_data(&mut s, "img1", Some(moved_disc_png()));
    assert!(!run.current(&s));
    traced.hand_in(&mut s);
    let r = s.execute(run.command(), run.params()).unwrap();
    assert!(s.trace_hand_off.is_none(), "dropped");
    let x = traced_center_x(&s, &r);
    assert!((x - 110.0).abs() < 1.5, "traced the pixels there now, at {x}");
}
