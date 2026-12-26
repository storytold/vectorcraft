//! `opacity` on `paint.setFill` and `paint.setStroke`: the opacity of the fill or stroke item the
//! paint goes to, and `fillOpacity` and `strokeOpacity` on `paint.proxies`.

use serde_json::json;
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::tooling::ViewInfo;
use crate::*;

include!("support/paintopacity.rs");

/// An opacity for characters selected while the Type tool is typing is refused before the typing
/// session ends: the session goes on, and no undo step is recorded.
#[test]
fn an_opacity_for_characters_leaves_the_typing_session_running() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 50.0, 250.0), v).unwrap();
    }
    s.tool_text("Hello", v).unwrap();
    s.set_tool_option("select", &json!({"start": 0, "end": 2}));
    assert!(crate::cmd::typing_in_progress(&s));
    let undo = undo_labels(&s).len();
    let e = s.execute("paint.setFill", &json!({"opacity": 40})).unwrap_err();
    assert!(e.to_string().contains("type characters have no opacity of their own"), "{e}");
    assert!(crate::cmd::typing_in_progress(&s), "the typing session goes on");
    assert_eq!(undo_labels(&s).len(), undo, "no undo step");
}

/// A replayed frame edit naming a row the selected frame lacks is refused before the typing session
/// ends. One naming a row the frame has keeps the typing as its own step.
#[test]
fn a_replayed_frame_edit_without_its_row_leaves_the_typing_session_running() {
    let mut s = session();
    let v = ViewInfo::default();
    let r = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Frame", "area": {"width": 180, "height": 60}})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#f00040"})).unwrap();
    s.select_tool("type", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 20.0, 18.0), v).unwrap();
    }
    s.tool_text("Hello", v).unwrap();
    assert!(crate::cmd::typing_in_progress(&s));
    assert_eq!(s.doc().unwrap().selection.objects, [id], "the typing is in the frame");
    let undo = undo_labels(&s).len();
    for (command, params) in [
        ("transparency.set", json!({"recordedTypePath": true, "item": 7, "opacity": 40})),
        ("appearance.setItem", json!({"recordedTypePath": true, "index": 7, "opacity": 40})),
        ("paint.setFill", json!({"recordedTypePath": true, "item": 7, "color": "#00ff00"})),
    ] {
        let e = s.replay(command, &params).unwrap_err();
        assert!(e.to_string().ends_with(if command == "paint.setFill" { "item 7" } else { "index 7" }), "{command}: {e}");
        assert!(crate::cmd::typing_in_progress(&s), "{command}: the typing session goes on");
        assert_eq!(undo_labels(&s).len(), undo, "{command}: no undo step");
    }
    s.replay("transparency.set", &json!({"recordedTypePath": true, "item": 0, "opacity": 40})).unwrap();
    assert!(!crate::cmd::typing_in_progress(&s), "the edit ends the typing session");
    assert_eq!(undo_labels(&s)[undo..], ["Typing", "Appearance"]);
    let NodeKind::Text(t) = &node(&s, id).kind else { panic!("type") };
    assert_eq!(t.type_path_paint.as_ref().unwrap().fill().unwrap().opacity, 0.4);
    assert!(t.plain_text().contains("Hello"));
}
