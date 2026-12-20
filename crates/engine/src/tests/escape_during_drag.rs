//! Escape while the button is held cancels the drag: its release edits nothing.

use serde_json::json;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey, catalog};

use crate::*;

fn send(s: &mut Session, kind: PointerKind, x: f64, y: f64) {
    s.pointer(&PointerEvent::new(kind, x, y), ViewInfo::default()).unwrap();
}

/// Two overlapping rectangles with 10 pt strokes, both selected.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let mut rect = |x: i32| s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
    let pair = [rect(80), rect(120)];
    s.execute("select.set", &json!({"ids": pair})).unwrap();
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    s
}

/// The undo and redo steps' labels, and the art.
type State = (Vec<String>, Vec<String>, Vec<std::sync::Arc<vectorcraft_doc::Node>>);

fn state(s: &Session) -> State {
    let st = s.doc().unwrap();
    let labels = |steps: &[HistoryEntry]| steps.iter().map(|e| e.label.clone()).collect();
    (labels(&st.history.undo), labels(&st.history.redo), st.doc.layers.clone())
}

/// A drag with `tool` from (`x`, `y`), with Escape pressed before its release when `escape` is
/// set → whether an interaction was still open after Escape, and whether the drag edited.
fn drag(tool: &str, x: f64, y: f64, escape: bool) -> (bool, bool) {
    let v = ViewInfo::default();
    let mut s = session();
    s.select_tool(tool, v).unwrap();
    send(&mut s, PointerKind::Move, x, y);
    s.tool_poll(v, true).unwrap();
    let before = state(&s);
    send(&mut s, PointerKind::Down, x, y);
    send(&mut s, PointerKind::Drag, x + 20.0, y - 10.0);
    send(&mut s, PointerKind::Drag, x + 70.0, y - 25.0);
    if escape {
        s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    }
    let open = escape && s.in_interaction();
    send(&mut s, PointerKind::Drag, x + 75.0, y - 25.0);
    send(&mut s, PointerKind::Up, x + 75.0, y - 25.0);
    s.tool_poll(v, true).unwrap();
    (open, state(&s) != before)
}

/// The tools whose press edits: Escape keeps the anchor, pin or mesh line the press added, and
/// ends only what the drag does with it.
const EDITS_ON_PRESS: [&str; 8] = ["pen", "smartPen", "quickPen", "curvature", "addAnchor", "scissors", "puppetWarp", "mesh"];

/// Every drag that edits the document on these rectangles, from outside them, on an outline or
/// inside one, edits nothing when Escape comes before its release.
#[test]
fn escape_cancels_any_tools_drag() {
    let (mut edits, mut kept) = (vec![], vec![]);
    for tool in catalog::all_tools().filter(|t| !EDITS_ON_PRESS.contains(&t.id)) {
        for (x, y) in [(60.0, 110.0), (100.0, 100.0), (100.0, 120.0)] {
            if !drag(tool.id, x, y, false).1 {
                continue;
            }
            edits.push(tool.id);
            if drag(tool.id, x, y, true) != (false, false) {
                kept.push((tool.id, x, y));
            }
        }
    }
    for tool in ["width", "type", "areaType", "rectangle", "blobBrush", "selection"] {
        assert!(edits.contains(&tool), "{tool}: the drag edits without Escape");
    }
    assert!(kept.is_empty(), "these drags went on: {kept:?}");
}
