//! The docked columns while the Type tool types: the focus of its own editor does not run them, focus in the dock does.

use super::*;

/// The rect of the widget that has the keyboard focus.
fn focused_rect(h: &Harness) -> Rect {
    let focused = h.ctx.memory(|memory| memory.focused()).expect("a widget has the focus");
    h.ctx.read_response(focused).expect("the focused widget is shown").rect
}

/// A settled window with the Type tool editing type, its caret at the end of the text and left of the canvas view.
fn typing_left_of_the_view() -> (Harness, vectorcraft_doc::NodeId) {
    let mut h = settled();
    let text = h.app.run("text.create", json!({"x": 100, "y": 140, "text": "HHHH", "size": 36})).unwrap();
    let text = text["id"].as_u64().expect("text.create answers the new type's id");
    h.app.run("select.set", json!({"ids": [text]})).unwrap();
    h.app.select_tool("type");
    h.app.session.set_tool_option("textSelection", &json!({"editing": text, "anchor": 4, "caret": 4}));
    h.frames(12);
    // The view moves once the edit has the keys: the canvas brings the caret into view when the edit takes them.
    h.app.run("view.setZoom", json!({"zoom": 100, "center": [2000, 150]})).unwrap();
    h.frames(12);
    let caret = focused_rect(&h);
    assert!(caret.right() < h.canvas().left(), "the caret is left of the canvas view: {caret:?}");
    (h, vectorcraft_doc::NodeId(text))
}

/// While type is edited with the caret outside the canvas view, the docked columns replay in the frames without input,
/// and a typed character does not run the Tools column.
#[test]
fn typing_with_the_caret_outside_the_view_replays_the_docked_columns() {
    let (mut h, text) = typing_left_of_the_view();
    // The first character also publishes the states the menus have while typing.
    h.frame(vec![Event::Text("x".into())]);
    h.frames(5);
    for k in 0..10 {
        h.frame(vec![Event::Text("x".into())]);
        let typed = column_runs(&h);
        assert_eq!(typed.len(), 3, "the Tools, Properties and icon columns are docked");
        assert!(!typed[0], "character {k} does not run the Tools column: {typed:?}");
        h.frames(1);
        assert_eq!(column_runs(&h), [false; 3], "the frame after character {k} replays the docked columns");
    }
    let caret = focused_rect(&h);
    assert!(caret.right() < h.canvas().left(), "the caret is still left of the canvas view: {caret:?}");
    let typed = match &h.app.session.active().unwrap().doc.node(text).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        _ => String::new(),
    };
    assert_eq!(typed, format!("HHHH{}", "x".repeat(11)), "the canvas took the keys");
}

/// A docked field that takes the focus from the type being edited runs the docked columns in every pass.
#[test]
fn a_docked_field_focused_during_a_type_edit_runs_the_docked_columns() {
    let (mut h, _) = typing_left_of_the_view();
    h.app.run("window.focusSelectionProperties", json!({})).unwrap();
    h.frames(3);
    let field = focused_rect(&h);
    assert!(field.left() > h.canvas().right(), "the focus is in the dock right of the canvas: {field:?}");
    assert!(h.app.session.tool_wants_text(), "the type is still being edited");
    for k in 0..5 {
        h.frames(1);
        let runs = column_runs(&h);
        assert_eq!(runs.len(), 3, "the Tools, Properties and icon columns are docked");
        assert_eq!(runs[..2], [true; 2], "idle pass {k} runs the Tools and Properties columns");
    }
}
