//! Point type placed with the Type tool and left empty is discarded when editing ends, without a
//! trace in the history; frames (dragged area type, type in or on a path) stay.

use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind, TextKind};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, SurroundingUnit, ToolKey};

use crate::*;

fn session() -> Session {
    // Type placed by the Type tools starts empty (Fill New Type Objects With Placeholder Text off).
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn drag(s: &mut Session, from: (f64, f64), to: (f64, f64)) {
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, from.0, from.1), v).unwrap();
    if from != to {
        s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1), v).unwrap();
}

fn click(s: &mut Session, x: f64, y: f64) {
    drag(s, (x, y), (x, y));
}

fn key(s: &mut Session, k: ToolKey) {
    s.tool_key(k, Mods::default(), ViewInfo::default()).unwrap();
}

/// Presses Escape: the tools that it asks the interface to switch to.
fn escape(s: &mut Session) -> Vec<String> {
    let requests = s.tool_key(ToolKey::Escape, Mods::default(), ViewInfo::default()).unwrap();
    requests.into_iter().filter_map(|r| if let UiRequest::SwitchTool(tool) = r { Some(tool) } else { None }).collect()
}

/// The text objects in the document: (id, kind is point type, plain text).
fn texts(s: &Session) -> Vec<(NodeId, bool, String)> {
    let mut v = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            v.push((n.id, matches!(t.kind, TextKind::Point), t.plain_text()));
        }
    });
    v
}

fn undo_labels(s: &Session) -> Vec<String> {
    s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect()
}

#[test]
fn clicking_without_typing_leaves_no_text_and_no_history() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    // Click, then Escape.
    click(&mut s, 100.0, 100.0);
    assert_eq!(texts(&s).len(), 1, "the click places point type to edit");
    assert!(s.tool_wants_text());
    key(&mut s, ToolKey::Escape);
    assert!(texts(&s).is_empty());
    // Click, then switch tools.
    click(&mut s, 150.0, 100.0);
    s.select_tool("rectangle", v).unwrap();
    assert!(texts(&s).is_empty());
    // Click in two places: the second click discards the first type and places none (#2871); a
    // third places new type.
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 300.0);
    click(&mut s, 400.0, 300.0);
    assert!(texts(&s).is_empty());
    assert!(!s.tool_wants_text());
    click(&mut s, 400.0, 300.0);
    assert_eq!(texts(&s).len(), 1);
    s.select_tool("selection", v).unwrap();
    assert!(texts(&s).is_empty());
    assert!(undo_labels(&s).is_empty(), "{:?}", undo_labels(&s));
    let st = s.doc().unwrap();
    assert!(!st.is_dirty() && st.selection.is_empty());
}

#[test]
fn typed_text_stays_and_typing_it_away_leaves_nothing() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    s.tool_text("Hi", v).unwrap();
    key(&mut s, ToolKey::Escape);
    assert_eq!(texts(&s).iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["Hi"]);
    let kept = undo_labels(&s);
    assert_eq!(kept, ["Type", "Typing"]);
    // Typed, the caret moved (a step of its own), then deleted: all of it goes.
    click(&mut s, 300.0, 300.0);
    s.tool_text("a", v).unwrap();
    key(&mut s, ToolKey::Left);
    key(&mut s, ToolKey::Delete);
    key(&mut s, ToolKey::Escape);
    assert_eq!(texts(&s).len(), 1);
    assert_eq!(undo_labels(&s), kept);
}

/// A click on blank canvas while type is being edited ends the editing and makes no new type; the
/// Type tool stays, and the next click places point type (#2871, #2854).
#[test]
fn a_click_away_from_typed_text_ends_editing_without_new_type() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    s.tool_text("Hi", v).unwrap();
    click(&mut s, 400.0, 300.0);
    assert_eq!(texts(&s).iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["Hi"]);
    assert_eq!(s.tool_id(), "type");
    assert!(!s.tool_wants_text());
    assert_eq!(undo_labels(&s), ["Type", "Typing"]);
    click(&mut s, 400.0, 300.0);
    assert_eq!(texts(&s).len(), 2);
    assert!(s.tool_wants_text());
}

#[test]
fn frames_stay_when_left_empty() {
    let mut s = session();
    let v = ViewInfo::default();
    // A dragged area-type frame.
    s.select_tool("type", v).unwrap();
    drag(&mut s, (100.0, 100.0), (300.0, 200.0));
    key(&mut s, ToolKey::Escape);
    assert!(matches!(texts(&s).as_slice(), [(_, false, t)] if t.is_empty()));
    // Area type made from a path.
    s.execute("shape.rectangle", &json!({"x": 400, "y": 300, "width": 200, "height": 100})).unwrap();
    s.select_tool("areaType", v).unwrap();
    click(&mut s, 500.0, 300.0);
    s.select_tool("selection", v).unwrap();
    assert_eq!(texts(&s).len(), 2);
    assert_eq!(undo_labels(&s), ["Type", "Rectangle", "Area Type"]);
}

#[test]
fn a_command_that_deselects_the_text_ends_the_edit() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    // Commands on the edited text (the Character panel) keep editing it.
    let id = texts(&s)[0].0;
    s.execute("text.setRangeStyle", &json!({"id": id.0, "size": 30})).unwrap();
    s.execute("document.inspect", &json!({})).unwrap();
    assert!(s.tool_wants_text());
    s.execute("select.none", &json!({})).unwrap();
    assert!(!s.tool_wants_text());
    assert!(texts(&s).is_empty());
    assert!(undo_labels(&s).is_empty(), "{:?}", undo_labels(&s));
    // A command that edits something else as well: the text goes in a step of its own.
    click(&mut s, 100.0, 100.0);
    s.execute("shape.rectangle", &json!({"x": 400, "y": 300, "width": 20, "height": 10})).unwrap();
    assert!(!s.tool_wants_text());
    assert!(texts(&s).is_empty());
    assert_eq!(undo_labels(&s), ["Type", "Rectangle", "Discard Empty Type"]);
}

#[test]
fn switching_documents_discards_it_in_the_document_left() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.set_active(0);
    assert!(texts(&s).is_empty() && undo_labels(&s).is_empty());
}

/// A red rectangle, selected, for the Eyedropper to sample at (525, 325).
fn red_rectangle(s: &mut Session) -> NodeId {
    let id = s.execute("shape.rectangle", &json!({"x": 500, "y": 300, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": "#ff0000"})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    NodeId(id)
}

/// The type being edited, all of it selected, takes the fill of [`red_rectangle`] from the Eyedropper, which stays
/// the tool.
fn sample_red(s: &mut Session) {
    s.execute("select.all", &json!({})).unwrap();
    s.select_tool("eyedropper", ViewInfo::default()).unwrap();
    click(s, 525.0, 325.0);
}

/// `Hi` typed as new point type with `tool` and sampled into with the Eyedropper, which stays the tool.
fn new_type_sampled(s: &mut Session, tool: &str) -> NodeId {
    s.select_tool(tool, ViewInfo::default()).unwrap();
    click(s, 100.0, 100.0);
    s.tool_text("Hi", ViewInfo::default()).unwrap();
    sample_red(s);
    let [(id, true, text)] = &texts(s)[..] else { panic!("expected one point type object: {:?}", texts(s)) };
    assert_eq!(text, "Hi");
    assert_eq!(fill(s, *id), "#ff0000");
    assert_eq!(s.tool_options()["editing"], id.0);
    *id
}

/// The fill of the first characters of type `id`.
fn fill(s: &Session, id: NodeId) -> String {
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected text") };
    t.runs[0].style.fill.color().unwrap().to_hex()
}

/// Clicks after the first character of type `id` with the current tool.
fn click_in(s: &mut Session, id: NodeId) {
    let at = {
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected text") };
        let (a, b) = vectorcraft_text::caret_position(&vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t), 1);
        t.xf * a.midpoint(b)
    };
    click(s, at.x + 0.1, at.y);
    assert_eq!(s.tool_options()["editing"], id.0);
}

/// After a sample with the Eyedropper, Escape in the Type tool goes back to the tool whose double-click began the
/// edit, or to the Selection tool when none did.
#[test]
fn escape_after_a_sample_goes_back_to_the_tool_the_edit_began_with() {
    let v = ViewInfo::default();
    for (began_with, goes_to) in
        [(json!("directSelection"), "directSelection"), (json!("groupSelection"), "groupSelection"), (json!(null), "selection")]
    {
        let mut s = session();
        red_rectangle(&mut s);
        s.select_tool("type", v).unwrap();
        click(&mut s, 100.0, 100.0);
        s.tool_text("Hi", v).unwrap();
        s.set_tool_option("prevTool", &began_with);
        for _ in 0..2 {
            sample_red(&mut s);
            s.select_tool("type", v).unwrap();
            assert!(s.tool_wants_text(), "{goes_to}: the edit goes on");
        }
        assert_eq!(escape(&mut s), [goes_to]);
    }
}

/// A batch whose step ended the edit of new type and that then fails leaves the edit as it was: Escape goes back to
/// the tool the edit began with and selects what was selected before the type, and type left empty is discarded.
#[test]
fn a_failed_batch_that_ended_the_edit_of_new_type_leaves_the_type_new() {
    let v = ViewInfo::default();
    for emptied in [false, true] {
        let mut s = session();
        s.prefs.select_newly_drawn_objects = false;
        let rect = red_rectangle(&mut s);
        let steps = undo_labels(&s);
        s.select_tool("type", v).unwrap();
        click(&mut s, 100.0, 100.0);
        s.tool_text("Hi there", v).unwrap();
        s.set_tool_option("prevTool", &json!("directSelection"));
        s.set_tool_option("select", &json!({"start": 3, "end": 3}));

        // The first step splits the type and ends its edit, so the second has no type to split.
        let split = json!({"command": "addon.cleanup.splitText"});
        let failed = s.execute("command.batch", &json!({"commands": [split, split]})).unwrap_err().to_string();
        assert!(failed.contains("batch step 1 "), "the second step fails: {failed}");
        assert!(matches!(&texts(&s)[..], [(_, true, text)] if text == "Hi there"), "{:?}", texts(&s));
        assert!(s.tool_wants_text(), "the edit goes on");
        assert_eq!((s.tool_options()["start"].as_u64(), s.tool_options()["end"].as_u64()), (Some(3), Some(3)));

        if emptied {
            s.execute("select.all", &json!({})).unwrap();
            key(&mut s, ToolKey::Backspace);
        }
        assert_eq!(escape(&mut s), ["directSelection"]);
        assert_eq!(texts(&s).len(), usize::from(!emptied));
        assert_eq!(undo_labels(&s) == steps, emptied);
        assert_eq!(s.doc().unwrap().selection.objects, [rect], "emptied: {emptied}");
    }
}

/// New type sampled into with the Eyedropper and emptied afterwards is discarded with all its steps, the
/// Eyedropper's included, whichever type tool made it or goes on with the edit.
#[test]
fn new_type_emptied_after_sampling_leaves_nothing() {
    let v = ViewInfo::default();
    for (made_with, back) in [("type", "type"), ("verticalType", "verticalType"), ("type", "areaType")] {
        for twice in [false, true] {
            let mut s = session();
            red_rectangle(&mut s);
            let (doc, steps) = (s.doc().unwrap().doc.clone(), undo_labels(&s));
            new_type_sampled(&mut s, made_with);
            s.select_tool(back, v).unwrap();
            if twice {
                sample_red(&mut s);
                // As letting go of a held tool shortcut does.
                s.switch_tool(back, v).unwrap();
            }
            assert!(s.tool_wants_text());
            key(&mut s, ToolKey::Backspace);
            assert_eq!(texts(&s).len(), 1, "the edit goes on");
            key(&mut s, ToolKey::Escape);
            assert!(texts(&s).is_empty(), "{made_with}, {back}, twice: {twice}");
            assert_eq!(undo_labels(&s), steps, "{made_with}, {back}, twice: {twice}");
            assert!(s.doc().unwrap().doc == doc, "the document is as it was before the type");
            assert!(s.execute("edit.redo", &json!({})).is_err(), "nothing to redo");
        }
    }
}

#[test]
fn new_type_that_holds_text_after_sampling_stays() {
    let v = ViewInfo::default();
    // Typed over after the sample.
    let mut s = session();
    red_rectangle(&mut s);
    let id = new_type_sampled(&mut s, "type");
    s.select_tool("type", v).unwrap();
    s.tool_text("New", v).unwrap();
    key(&mut s, ToolKey::Escape);
    assert_eq!(texts(&s), [(id, true, "New".to_string())]);
    // Left from the Eyedropper.
    let mut s = session();
    red_rectangle(&mut s);
    let id = new_type_sampled(&mut s, "type");
    s.select_tool("selection", v).unwrap();
    assert_eq!(texts(&s), [(id, true, "Hi".to_string())]);
    // Emptied, and the text put back by Undo.
    let mut s = session();
    red_rectangle(&mut s);
    let id = new_type_sampled(&mut s, "type");
    s.select_tool("type", v).unwrap();
    key(&mut s, ToolKey::Backspace);
    s.execute("edit.undo", &json!({})).unwrap();
    key(&mut s, ToolKey::Escape);
    assert_eq!(texts(&s), [(id, true, "Hi".to_string())]);
    assert_eq!(fill(&s, id), "#ff0000");
}

/// Type that was there before the edit stays when it is emptied, with the Eyedropper in between or not.
#[test]
fn existing_type_emptied_after_sampling_stays() {
    let v = ViewInfo::default();
    for sampled in [false, true] {
        let mut s = session();
        red_rectangle(&mut s);
        let id = NodeId(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Old"})).unwrap()["id"].as_u64().unwrap());
        s.select_tool("type", v).unwrap();
        click_in(&mut s, id);
        if sampled {
            sample_red(&mut s);
            s.select_tool("type", v).unwrap();
        } else {
            s.execute("select.all", &json!({})).unwrap();
        }
        key(&mut s, ToolKey::Backspace);
        key(&mut s, ToolKey::Escape);
        assert_eq!(texts(&s), [(id, true, String::new())], "sampled: {sampled}");
    }
}

/// Undo with the Eyedropper takes back the sample, then the typing, and the edit of the type goes on in the Type
/// tool: Redo still brings the text back, and the type is discarded when it is empty at the end of the edit.
#[test]
fn new_type_emptied_by_undo_with_the_eyedropper_is_discarded_when_its_edit_ends() {
    let v = ViewInfo::default();
    for redo in [false, true] {
        let mut s = session();
        red_rectangle(&mut s);
        let steps = undo_labels(&s);
        let id = new_type_sampled(&mut s, "type");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        s.select_tool("type", v).unwrap();
        assert_eq!(texts(&s), [(id, true, String::new())]);
        assert!(s.tool_wants_text());
        if redo {
            s.execute("edit.redo", &json!({})).unwrap();
        }
        key(&mut s, ToolKey::Escape);
        if redo {
            assert_eq!(texts(&s), [(id, true, "Hi".to_string())]);
        } else {
            assert!(texts(&s).is_empty());
            assert_eq!(undo_labels(&s), steps);
        }
    }
}

/// Undo past the step that made the type ends its edit: Redo brings back an empty type object that stays.
#[test]
fn undoing_new_type_with_the_eyedropper_ends_its_edit() {
    let mut s = session();
    red_rectangle(&mut s);
    let id = new_type_sampled(&mut s, "type");
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert!(texts(&s).is_empty());
    assert!(s.tool_options()["editing"].is_null());
    s.execute("edit.redo", &json!({})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    assert!(!s.tool_wants_text());
    s.select_tool("selection", ViewInfo::default()).unwrap();
    assert_eq!(texts(&s), [(id, true, String::new())]);
}

#[test]
fn switching_documents_ends_the_edit_of_sampled_new_type() {
    let v = ViewInfo::default();
    // Emptied before the switch: discarded in the document left.
    let mut s = session();
    red_rectangle(&mut s);
    let steps = undo_labels(&s);
    new_type_sampled(&mut s, "type");
    s.select_tool("type", v).unwrap();
    key(&mut s, ToolKey::Backspace);
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.set_active(0);
    assert!(texts(&s).is_empty());
    assert_eq!(undo_labels(&s), steps);
    // Emptied in a later edit: it stays, as type that was there before that edit.
    let mut s = session();
    red_rectangle(&mut s);
    let id = new_type_sampled(&mut s, "type");
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.set_active(0);
    assert!(s.tool_options()["editing"].is_null());
    s.select_tool("type", v).unwrap();
    assert!(!s.tool_wants_text());
    click_in(&mut s, id);
    s.execute("select.all", &json!({})).unwrap();
    key(&mut s, ToolKey::Backspace);
    key(&mut s, ToolKey::Escape);
    assert_eq!(texts(&s), [(id, true, String::new())]);
}

/// Select All in new type that holds no text gives the Eyedropper nothing to sample into: the type is discarded,
/// and with Select Newly Drawn Objects off the objects from before it are selected. So is type whose characters
/// were typed and deleted, with the typing still in progress.
#[test]
fn choosing_the_eyedropper_with_empty_new_type_selected_discards_it() {
    for typed in [false, true] {
        let mut s = session();
        s.prefs.select_newly_drawn_objects = false;
        let rect = red_rectangle(&mut s);
        let (doc, steps) = (s.doc().unwrap().doc.clone(), undo_labels(&s));
        s.select_tool("type", ViewInfo::default()).unwrap();
        click(&mut s, 100.0, 100.0);
        if typed {
            s.tool_text("Hi", ViewInfo::default()).unwrap();
            key(&mut s, ToolKey::Backspace);
            key(&mut s, ToolKey::Backspace);
        }
        s.execute("select.all", &json!({})).unwrap();
        assert_eq!(s.tool_options()["typing"], typed);
        s.select_tool("eyedropper", ViewInfo::default()).unwrap();
        assert!(texts(&s).is_empty(), "typed: {typed}");
        assert!(s.tool_options()["editing"].is_null(), "typed: {typed}");
        assert_eq!(s.doc().unwrap().selection.objects, [rect], "typed: {typed}");
        assert_eq!(undo_labels(&s), steps, "typed: {typed}");
        assert!(s.doc().unwrap().doc == doc, "the document is as it was before the type, typed: {typed}");
    }
}

#[test]
fn discard_empty_command() {
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi"})).unwrap();
    assert_eq!(s.execute("text.discardEmpty", &json!({"id": r["id"]})).unwrap(), json!({"removed": false}));
    let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    assert!(s.execute("text.discardEmpty", &json!({"id": rect["id"]})).is_err(), "not text");
    assert!(s.execute("text.discardEmpty", &json!({})).is_err(), "id required");
    // Created by the newest step: that step goes.
    let e = s.execute("text.create", &json!({"x": 10, "y": 80, "text": ""})).unwrap();
    assert_eq!(s.execute("text.discardEmpty", &json!({"id": e["id"]})).unwrap(), json!({"removed": true}));
    assert_eq!(undo_labels(&s), ["Type", "Rectangle"]);
    assert_eq!(texts(&s).len(), 1);
}

/// An input method that replaces text around its composition (macOS press-and-hold/dictation,
/// Wayland text-input-v3): `DeleteSurroundingBytes` counts exact UTF-8 bytes and shares the
/// commit's typing session, so the replacement is one undo step. Never splits a UTF-8 sequence.
#[test]
fn ime_delete_surrounding_bytes_replaces_text_in_one_undo_step() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    s.tool_text("Héllo", v).unwrap();
    let steps = undo_labels(&s).len();
    // "llo" is three UTF-8 bytes before the caret; the commit inserts y in the same session.
    s.tool_ime_delete_surrounding(3, 0, SurroundingUnit::Bytes, v).unwrap();
    s.tool_text("y", v).unwrap();
    key(&mut s, ToolKey::Escape);
    assert_eq!(texts(&s).iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["Héy"]);
    assert_eq!(undo_labels(&s).len(), steps + 1, "delete + commit is one typing step");
}

/// Character counts (upstream `DeleteSurrounding`) delete whole scalar values, and a byte count
/// that lands inside a multi-byte character deletes fewer bytes rather than splitting it.
#[test]
fn ime_delete_surrounding_counts_characters_and_respects_utf8_boundaries() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    s.tool_text("aé", v).unwrap();
    // A byte count starting inside é (byte 2 of the text) moves forward to the boundary: nothing
    // is deleted rather than splitting the character, and the commit still goes in.
    s.tool_ime_delete_surrounding(1, 0, SurroundingUnit::Bytes, v).unwrap();
    s.tool_text("!", v).unwrap();
    assert_eq!(texts(&s).iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["aé!"]);
    // One character before the caret removes the whole "!"; é itself is one character too.
    s.tool_ime_delete_surrounding(1, 0, SurroundingUnit::Chars, v).unwrap();
    s.tool_text("z", v).unwrap();
    assert_eq!(texts(&s).iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["aéz"]);
}

/// A selection is what an IME's surrounding bytes replace, and bytes after it count too; the
/// commit shares the one typing step.
#[test]
fn ime_delete_surrounding_replaces_a_selection_and_after_bytes() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    s.tool_text("Hello", v).unwrap();
    // Caret before "lo"; Shift+Left selects the first "l".
    key(&mut s, ToolKey::Left);
    key(&mut s, ToolKey::Left);
    s.tool_key(ToolKey::Left, Mods { shift: true, ..Mods::default() }, v).unwrap();
    let steps = undo_labels(&s).len();
    // One byte before the selection ("e") and one after it ("o") go with it.
    s.tool_ime_delete_surrounding(1, 1, SurroundingUnit::Bytes, v).unwrap();
    s.tool_text("y", v).unwrap();
    key(&mut s, ToolKey::Escape);
    assert_eq!(texts(&s).iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["Hyo"]);
    assert_eq!(undo_labels(&s).len(), steps + 1, "delete + commit is one typing step");
}

/// A pre-edit in the way is replaced by the IME's surrounding deletion, then the commit lands in
/// the same typing step.
#[test]
fn ime_delete_surrounding_replaces_the_preedit_and_commit_in_one_step() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    s.tool_text("ab", v).unwrap();
    s.tool_preedit("xy", None, v).unwrap();
    let steps = undo_labels(&s).len();
    // Two bytes before the pre-edit: "ab" and the marked "xy" all go, then é is committed.
    s.tool_ime_delete_surrounding(2, 0, SurroundingUnit::Bytes, v).unwrap();
    s.tool_text("é", v).unwrap();
    key(&mut s, ToolKey::Escape);
    assert_eq!(texts(&s).iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["é"]);
    assert_eq!(undo_labels(&s).len(), steps + 1, "delete + commit is one typing step");
}

/// RTL text follows logical UTF-8 byte offsets too: the byte count before the pre-edit deletes
/// the whole preceding Hebrew character (two bytes), never splitting it.
#[test]
fn ime_delete_surrounding_uses_logical_bytes_for_rtl_text() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    s.tool_text("שלום", v).unwrap();
    s.tool_preedit("xy", None, v).unwrap();
    s.tool_ime_delete_surrounding(2, 0, SurroundingUnit::Bytes, v).unwrap();
    s.tool_text("א", v).unwrap();
    key(&mut s, ToolKey::Escape);
    assert_eq!(texts(&s).iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["שלוא"]);
}

/// The Type tool's IME owner is stable across ordinary edits in one document and changes with the
/// document (a new tab/file has a new process-unique uid).
#[test]
fn ime_target_survives_edits_and_changes_with_the_document() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    let first = s.tool_ime_target(v).expect("editing has a target");
    s.tool_text("A", v).unwrap();
    assert_eq!(s.tool_ime_target(v), Some(first), "ordinary typing keeps the owner");
    key(&mut s, ToolKey::Left);
    assert_eq!(s.tool_ime_target(v), Some(first), "caret moves keep the owner");
    key(&mut s, ToolKey::Escape);

    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.select_tool("type", v).unwrap();
    click(&mut s, 100.0, 100.0);
    let second = s.tool_ime_target(v).expect("the new document's type has a target");
    assert_ne!(first.0, second.0, "a document replacement is a new IME owner");
}
