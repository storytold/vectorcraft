//! A command run from outside the tool (a panel, a menu item, an automation client) while a tool's drag is
//! in progress is a step of its own, before the drag's: the drag's next preview, its release and
//! Escape keep the command's edit, and the release still draws what the drag drew, with Real-time
//! Drawing on and off.

use craft_geom::Rect;
use serde_json::json;
use vectorcraft_doc::Unit;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, SurroundingUnit, ToolKey};

use crate::*;

include!("../../../engine/src/tests/support/interaction_commands.rs");

/// A pattern tile made while type is typed has the text as typed, also when Real-time Drawing is off and the
/// document does not show it yet.
#[test]
fn a_pattern_made_while_typing_has_the_typed_text() {
    for real_time in [true, false] {
        let (mut s, other) = session(real_time);
        s.execute("object.pattern.make", &json!({"ids": [other.0], "name": "Replaced", "edit": false})).unwrap();
        for (command, params, name) in [
            ("object.pattern.make", json!({"name": "Made", "edit": false}), "Made"),
            ("object.pattern.replaceArt", json!({"name": "Replaced"}), "Replaced"),
        ] {
            let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello", "size": 12})).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            s.select_tool("type", view()).unwrap();
            s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 5, "caret": 5}));
            s.tool_text("!", view()).unwrap();
            assert!(s.in_interaction(), "real time {real_time}, {command}: the typing is in progress");
            s.execute(command, &params).unwrap();
            let art = &s.doc().unwrap().doc.pattern(name).unwrap().art;
            let [tile] = &art[..] else { panic!("one object: {art:?}") };
            let vectorcraft_doc::NodeKind::Text(t) = &tile.kind else { panic!("not text") };
            assert_eq!((t.plain_text(), plain_text(&s, id)), ("Hello!".into(), "Hello!".into()), "real time {real_time}, {command}");
        }
    }
}

#[test]
fn a_command_during_a_drag_is_a_step_of_its_own_before_the_drag() {
    for real_time in [true, false] {
        let (mut s, other) = session(real_time);
        let (steps, start) = (s.doc().unwrap().history.undo.len(), s.journal.len());
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        assert!(!visible(&s, other), "real time {real_time}: the command hides the object at once");
        pointer(&mut s, PointerKind::Drag, 200.0, 180.0);
        assert!(!visible(&s, other), "real time {real_time}: the drag's next preview keeps the command's edit");
        pointer(&mut s, PointerKind::Up, 200.0, 180.0);
        assert!(!visible(&s, other), "real time {real_time}: the release keeps the command's edit");
        assert_eq!(objects(&s), 2, "real time {real_time}: the release draws the rectangle");
        let drawn = s.doc().unwrap().selection.objects[0];
        assert_ne!(drawn, other);
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[drawn], false), Some(Rect::new(100.0, 100.0, 200.0, 180.0)), "real time {real_time}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "real time {real_time}: the command and the drag are a step each");
        assert_eq!(journaled(&s, start), ["object.hide", "shape.rectangle"], "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(objects(&s), 1, "real time {real_time}: Undo takes back the drawn rectangle");
        assert!(!visible(&s, other), "real time {real_time}: and leaves the command's edit");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(visible(&s, other), "real time {real_time}: the next Undo takes back the command's edit");
    }
}

#[test]
fn escape_after_a_command_during_a_drag_keeps_the_command() {
    for real_time in [true, false] {
        let (mut s, other) = session(real_time);
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        pointer(&mut s, PointerKind::Up, 150.0, 150.0);
        assert!(!visible(&s, other), "real time {real_time}: Escape takes back only the drag");
        assert_eq!(objects(&s), 1, "real time {real_time}: nothing is drawn");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(visible(&s, other), "real time {real_time}");
    }
}

#[test]
fn transform_again_repeats_the_committed_preview_after_replaying_its_batch() {
    let (mut live, target, other) = two_squares(true);
    let movement = |distance| json!({"ids": [target.0], "matrix": [1, 0, 0, 1, distance, 0]});
    let fill = json!({"ids": [other.0], "color": "#ff0000"});
    let left = |session: &Session| session.doc().unwrap().doc.bounds_of(&[target], false).unwrap().x0;
    live.execute("object.transform", &movement(5)).unwrap();

    let mut ordinary_batch = Session::new();
    replay_from(&live, 0, &mut ordinary_batch);
    ordinary_batch
        .replay(
            "command.batch",
            &json!({"commands": [
                {"command": "object.transform", "params": movement(20)},
                {"command": "paint.setFill", "params": fill},
            ]}),
        )
        .unwrap();

    live.begin_interaction("Transform").unwrap();
    live.preview("object.transform", &movement(20)).unwrap();
    live.execute("paint.setFill", &fill).unwrap();
    live.commit_interaction().unwrap();
    assert_eq!(live.journal.last().unwrap().0, "command.batch");

    let mut replayed = Session::new();
    replay_from(&live, 0, &mut replayed);
    let before = left(&live);
    assert_eq!(left(&replayed), before);
    assert_eq!(left(&ordinary_batch), before);
    for session in [&mut live, &mut replayed, &mut ordinary_batch] {
        session.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        session.execute("object.transformAgain", &json!({})).unwrap();
    }
    assert_eq!(left(&live) - before, 20.0);
    assert_eq!(left(&replayed), left(&live));
    assert_eq!(left(&ordinary_batch) - before, 5.0);
}

/// A field's preview that left the text unchanged is applied again after a command from outside it changes what the
/// preview sets, so the field's value is kept and the journal replays to the same document.
#[test]
fn a_panel_fields_no_op_preview_reapplies_after_an_outside_style_change() {
    for real_time in [true, false] {
        let mut s = Session::new();
        s.prefs.real_time_drawing = real_time;
        s.execute("file.new", &json!({})).unwrap();
        let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello", "size": 12})).unwrap()["id"].as_u64().unwrap();
        s.begin_interaction("Character").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        it.dialog = true;
        it.keep_on_switch = true;
        it.field_preview = true;
        let before = it.doc.clone();
        s.preview("text.setStyle", &json!({"ids": [id], "size": 12})).unwrap();
        assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc), "real time {real_time}: the preview is a no-op");

        s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 5, "size": 24})).unwrap();
        s.commit_interaction().unwrap();
        let doc = &s.doc().unwrap().doc;
        let vectorcraft_doc::NodeKind::Text(text) = &doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
        assert_eq!(text.runs[0].style.size, 12.0, "real time {real_time}: the field's value is kept");

        let mut replayed = Session::new();
        replay_from(&s, 0, &mut replayed);
        assert_eq!(&replayed.doc().unwrap().doc, doc, "real time {real_time}: replay matches the document");
    }
}

/// A command that switches documents keeps a panel field's preview as one undo step, as the document tabs do.
#[test]
fn activating_another_document_keeps_a_panel_fields_text_preview() {
    let mut s = Session::new();
    s.prefs.real_time_drawing = true;
    let page = json!({"width": 400, "height": 400});
    s.execute("file.new", &page).unwrap();
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.execute("file.new", &page).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let size = |s: &Session| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.runs[0].style.size,
        _ => panic!("not text"),
    };
    let steps = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Character").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    it.dialog = true;
    it.keep_on_switch = true;
    s.preview("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 5, "size": 24})).unwrap();
    assert_eq!(size(&s), 24.0);

    s.execute("document.activate", &json!({"index": 1})).unwrap();
    assert_eq!(s.active_index(), Some(1));
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert!(!s.in_interaction());
    assert_eq!(size(&s), 24.0);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(size(&s), 12.0);
}

/// A field interaction ends when an outside command changes the text in its target frame.
#[test]
fn a_panel_fields_text_interaction_ends_when_its_frame_reflows() {
    let frame = |s: &Session, id| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    };
    for paragraph in [false, true] {
        let mut s = Session::new();
        s.prefs.real_time_drawing = true;
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let story = "The quick brown fox jumps over the lazy dog. ".repeat(4);
        let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 30}});
        let a = s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("text.thread.add", &json!({"from": a, "rect": [200, 10, 200, 200]})).unwrap()["id"].as_u64().unwrap();
        let (cmd, params) = if paragraph {
            ("text.setFormat", json!({"ids": [b], "start": 0, "end": 1, "spaceBefore": 4}))
        } else {
            ("text.setRangeStyle", json!({"id": b, "start": 0, "end": 1, "tracking": 100}))
        };
        let has_preview_style = |s: &Session, id| {
            let t = frame(s, id);
            if paragraph { t.para_at(0).space_before != 0.0 } else { t.runs.iter().any(|r| r.style.tracking != 0.0) }
        };
        let before = frame(&s, b).plain_text();
        assert!(!before.is_empty());
        let steps = s.doc().unwrap().history.undo.len();
        s.begin_interaction("Character").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        it.dialog = true;
        it.keep_on_switch = true;
        it.field_preview = true;
        s.preview(cmd, &params).unwrap();
        assert!(has_preview_style(&s, b), "{cmd}: the second frame shows the preview");
        s.execute("text.reshapeArea", &json!({"id": a, "anchors": [[0, 1], [0, 2]], "dx": -110, "dy": 0})).unwrap();
        assert_ne!(frame(&s, b).plain_text(), before, "{cmd}: the narrower first frame changes the second frame's text");
        assert!(!s.in_interaction(), "{cmd}: the field interaction ends");
        for id in [a, b] {
            assert!(!has_preview_style(&s, id), "{cmd}: frame {id} has no preview styling");
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{cmd}: only the reshape adds an undo step");
    }
}

/// Inserting text at the Type tool's caret ends a field interaction that has yet to preview a value.
#[test]
fn a_panel_fields_text_interaction_ends_before_its_first_preview() {
    let (mut s, _) = session(true);
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello\n\nWorld", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("type", view()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 6, "caret": 6}));
    assert_eq!(s.tool_options()["editing"], json!(id));
    let steps = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Character").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    it.dialog = true;
    it.keep_on_switch = true;
    it.field_preview = true;

    s.execute("text.editRange", &json!({"id": id, "start": 6, "end": 6, "insert": "A"})).unwrap();
    assert!(!s.in_interaction(), "the field interaction ends");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "only the text edit adds an undo step");
}

/// Before its first preview, a field interaction on the Type tool's text stays open when another selected text object
/// changes.
#[test]
fn a_panel_fields_text_interaction_stays_open_when_other_selected_text_changes_before_preview() {
    let (mut s, _) = session(true);
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello", "size": 12})).unwrap()["id"].as_u64().unwrap();
    let other = s.execute("text.create", &json!({"x": 100, "y": 300, "text": "World", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.select_tool("type", view()).unwrap();
    s.execute("select.set", &json!({"ids": [id, other]})).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 5, "caret": 5}));
    assert_eq!(s.tool_options()["editing"], json!(id));
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [NodeId(id), NodeId(other)]);

    s.begin_interaction("Character").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    it.dialog = true;
    it.keep_on_switch = true;
    it.field_preview = true;

    s.execute("text.editRange", &json!({"id": other, "start": 5, "end": 5, "insert": "!"})).unwrap();
    assert!(s.in_interaction(), "the field interaction stays open");
}

/// A range that ends at a frame's last newline formats the next frame's first paragraph too, so a change to that
/// frame's text ends the interaction.
#[test]
fn a_panel_fields_paragraph_interaction_ends_when_the_next_frame_changes() {
    let mut s = Session::new();
    s.prefs.real_time_drawing = true;
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "a\nExisting", "size": 12, "area": {"width": 150, "height": 20}});
    let a = s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("text.thread.add", &json!({"from": a, "rect": [200, 10, 150, 60]})).unwrap()["id"].as_u64().unwrap();
    let frame = |s: &Session, id| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => (t.plain_text(), t.para_at(0).left_indent),
        _ => panic!("not text"),
    };
    assert_eq!(frame(&s, a).0, "a\n");
    assert_eq!(frame(&s, b).0, "Existing");
    s.begin_interaction("Paragraph").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    it.dialog = true;
    it.keep_on_switch = true;
    it.field_preview = true;
    s.preview("text.setFormat", &json!({"ids": [a], "start": 1, "end": 2, "leftIndent": 30})).unwrap();
    assert_eq!(frame(&s, b).1, 30.0);

    s.execute("text.editRange", &json!({"id": b, "start": 0, "end": 0, "insert": "New\n"})).unwrap();
    assert_eq!(frame(&s, a).0, "a\n");
    assert_eq!(frame(&s, b), ("New\nExisting".to_string(), 0.0));
    assert!(!s.in_interaction());
}

/// Deleting or locking a field's text frame ends the interaction without replaying the preview.
#[test]
fn a_panel_fields_text_interaction_ends_when_its_frame_is_deleted_or_locked() {
    for command in ["edit.clear", "object.lock"] {
        let (mut s, _) = session(true);
        let area = json!({"x": 100, "y": 200, "text": "Hello", "size": 12, "area": {"width": 150, "height": 30}});
        let id = s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap();
        let size = |s: &Session| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => t.runs[0].style.size,
            _ => panic!("not text"),
        };
        s.begin_interaction("Character").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        it.dialog = true;
        it.keep_on_switch = true;
        it.field_preview = true;
        s.preview("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 5, "size": 24})).unwrap();
        assert_eq!(size(&s), 24.0);
        let result = s.execute(command, &json!({"ids": [id]})).unwrap();
        assert!(!s.in_interaction(), "{command}: the field interaction ends");
        assert!(result.get("warning").is_none(), "{command}: {result}");
        let node = s.doc().unwrap().doc.node(NodeId(id));
        if command == "object.lock" {
            assert!(node.unwrap().locked);
            assert_eq!(size(&s), 12.0);
        } else {
            assert!(node.is_none());
        }
    }
}

/// Typing that starts while a panel field's preview is open edits the text the preview shows: the preview is kept first,
/// as its own undo step.
#[test]
fn typing_during_a_panel_fields_preview_keeps_the_preview_first() {
    for real_time in [true, false] {
        let (mut s, _) = session(real_time);
        let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello", "size": 12})).unwrap()["id"].as_u64().unwrap();
        s.select_tool("type", view()).unwrap();
        s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 5, "caret": 5}));
        s.begin_interaction("Character").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        it.dialog = true;
        it.keep_on_switch = true;
        it.field_preview = true;
        s.preview("text.setRangeStyle", &json!({"id": id, "size": 20})).unwrap();
        s.tool_text("!", view()).unwrap();
        s.keep_typing().unwrap();
        let text = |s: &Session| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => (t.plain_text(), t.runs[0].style.size),
            _ => panic!("not text"),
        };
        assert_eq!(text(&s), ("Hello!".to_string(), 20.0), "real time {real_time}: the typing and the preview stay");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text(&s), ("Hello".to_string(), 20.0), "real time {real_time}: one undo takes the typing back");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text(&s), ("Hello".to_string(), 12.0), "real time {real_time}: the next one takes the preview back");
    }
}

/// A key for the active tool while a panel field previews (the Type tool's Alt+Right tracking step) keeps the preview
/// first, as its own undo step.
#[test]
fn a_tool_key_during_a_panel_fields_preview_keeps_the_preview_first() {
    let (mut s, _) = session(true);
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.select_tool("type", view()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
    let steps = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Character").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    it.dialog = true;
    it.keep_on_switch = true;
    it.field_preview = true;
    s.preview("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 2, "size": 20})).unwrap();

    s.tool_key(ToolKey::Right, Mods { alt: true, ..Mods::default() }, view()).unwrap();
    let style = |s: &Session| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => (t.runs[0].style.size, t.runs[0].style.tracking),
        _ => panic!("not text"),
    };
    assert!(!s.in_interaction());
    assert_eq!(style(&s), (20.0, s.prefs.tracking_increment));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(style(&s), (20.0, 0.0), "one undo takes the tracking step back");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(style(&s), (12.0, 0.0), "the next one takes the preview back");
}

/// A Knife gesture after a Move with Copy preview rolls back the copy and replays with the same empty selection.
#[test]
fn a_cut_after_a_copy_preview_replays_on_the_unselected_paths() {
    let (mut s, _, _) = two_squares(true);
    s.execute("shape.rectangle", &json!({"x": 100, "y": 200, "width": 40, "height": 40})).unwrap();
    s.select_tool("knife", view()).unwrap();
    let before = objects(&s);
    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"dx": 50, "dy": 0, "copy": true})).unwrap();
    assert_eq!(objects(&s), before + 1);

    pointer(&mut s, PointerKind::Down, 120.0, 50.0);
    assert!(s.doc().unwrap().selection.is_empty());
    pointer(&mut s, PointerKind::Drag, 121.0, 160.0);
    pointer(&mut s, PointerKind::Drag, 120.0, 260.0);
    pointer(&mut s, PointerKind::Up, 120.0, 260.0);
    s.finish_tool_edit().unwrap();
    assert_eq!(objects(&s), before + 2, "both paths were cut");

    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

/// Undo cancels a dialog preview and the journal replays a later Paste using the copy made while it was on show.
#[test]
fn a_copy_from_a_dialog_preview_replays_after_undo() {
    let (mut s, _, other) = two_squares(true);
    s.execute("edit.copy", &json!({})).unwrap();
    let previous = s.execute("clipboard.exportSvg", &json!({})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("paint.setFill", &json!({"color": "#00a000"})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let copied = s.execute("clipboard.exportSvg", &json!({})).unwrap();
    assert_ne!(copied, previous, "the copy holds the previewed fill");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s), 1);
    assert!(s.doc().unwrap().doc.node(other).is_some());
    s.execute("edit.pasteInPlace", &json!({})).unwrap();

    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), copied);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

/// Each way a dialog's live preview ends without being kept journals the copy made inside it once, and a replay pastes
/// the copied art.
#[test]
fn a_copy_from_a_dropped_dialog_preview_is_journaled_once() {
    type End = fn(&mut Session);
    let ends: [(&str, End); 8] = [
        ("Cancel", |s| s.cancel_interaction().unwrap()),
        ("the next preview", |s| {
            s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            s.commit_interaction().unwrap();
        }),
        ("a failed preview", |s| {
            assert!(s.preview("object.move", &json!({"dx": "wide"})).is_err());
            s.cancel_interaction().unwrap();
        }),
        ("a discarded preview", |s| s.discard_dialog_preview().unwrap()),
        ("a canvas press", |s| {
            pointer(s, PointerKind::Down, 200.0, 200.0);
            pointer(s, PointerKind::Up, 200.0, 200.0);
        }),
        ("Undo", |s| s.execute("edit.undo", &json!({})).map(drop).unwrap()),
        ("Clear History", |s| s.execute("edit.clearHistory", &json!({})).map(drop).unwrap()),
        ("a batch", |s| s.execute("command.batch", &json!({"commands": [{"command": "select.none"}]})).map(drop).unwrap()),
    ];
    for (at, end) in ends {
        for marked in [false, true] {
            let at = format!("{at}, marked {marked}");
            let (mut s, _, _) = two_squares(true);
            let mut replayed = Session::new();
            replay_from(&s, 0, &mut replayed);
            let start = s.journal.len();
            s.begin_interaction("Move").unwrap();
            let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
            (it.dialog, it.dialog_preview) = (marked, true);
            s.preview("object.move", &json!({"dx": 60, "dy": 0})).unwrap();
            s.execute("edit.copy", &json!({})).unwrap();
            let copied = s.execute("clipboard.exportSvg", &json!({})).unwrap();
            end(&mut s);
            assert!(!s.in_interaction(), "{at}");
            s.execute("edit.pasteInPlace", &json!({})).unwrap();

            let entries = s.journal.since(start);
            let copies =
                entries.iter().flat_map(|(_, p)| p["commands"].as_array().into_iter().flatten()).filter(|step| step["command"] == "edit.copy");
            assert_eq!(copies.count(), 1, "{at}: {entries:?}");
            replay_from(&s, start, &mut replayed);
            assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), copied, "{at}");
            assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "{at}");
            assert_eq!(replayed.doc().unwrap().history.undo.len(), s.doc().unwrap().history.undo.len(), "{at}");
        }
    }
}

/// A copy made during a tool's drag that joined an open preview is journaled when the drag's next move drops it, with
/// Real-time Drawing on or off.
#[test]
fn a_copy_dropped_by_a_joined_drags_next_move_replays() {
    for real_time in [true, false] {
        let (mut s, _, _) = two_squares(real_time);
        let mut replayed = Session::new();
        replayed.prefs.real_time_drawing = real_time;
        replay_from(&s, 0, &mut replayed);
        let start = s.journal.len();
        s.select_tool("rectangle", view()).unwrap();
        s.begin_interaction("Move").unwrap();
        s.preview("object.move", &json!({"dx": 60, "dy": 0})).unwrap();
        drag_with(&mut s, &[(200.0, 200.0), (230.0, 230.0), (260.0, 260.0)], |s| {
            s.execute("select.all", &json!({})).unwrap();
            s.execute("edit.copy", &json!({})).unwrap();
        });
        assert!(!s.in_interaction(), "real time {real_time}");
        s.execute("edit.pasteInPlace", &json!({})).unwrap();
        assert!(s.journal.since(start).iter().any(|(_, p)| p["discard"] == true), "real time {real_time}: the copy is journaled");
        replay_from(&s, start, &mut replayed);
        assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "real time {real_time}");
    }
}

/// A new document from the current History row uses the confirmed art, while past and redo rows keep their own art.
#[test]
fn history_rows_resolve_without_the_dialog_preview() {
    for offset in [-1, 0, 1] {
        let (mut s, _, other) = two_squares(true);
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        let st = s.doc().unwrap();
        let row = st.history.undo.len().checked_add_signed(offset).unwrap();
        let expected = st.history.state(&st.doc, row).unwrap().clone();
        s.begin_interaction("Move").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
        s.preview("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
        s.execute("edit.newDocumentFromState", &json!({"index": row})).unwrap();
        assert_eq!(s.doc().unwrap().doc.layers, expected.layers, "row offset {offset}");
    }
}

/// A copy made inside a dialog's preview, before an edit from outside the dialog changes its document, is journaled
/// before that edit: a replay copies the art the preview showed, and the document and the selection replay as they
/// were left, whether the dialog is then committed or canceled.
#[test]
fn a_dialog_rebase_journals_the_commands_run_inside_its_preview() {
    for commit in [false, true] {
        for delete in [false, true] {
            let at = format!("commit {commit}, delete {delete}");
            let (mut s, target, other) = two_squares(true);
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
            s.execute("edit.copy", &json!({})).unwrap();
            let previous = s.execute("clipboard.exportSvg", &json!({})).unwrap();
            let mut replayed = Session::new();
            replay_from(&s, 0, &mut replayed);
            let start = s.journal.len();
            s.begin_interaction("Transform").unwrap();
            s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
            let batch = json!({"commands": [
                {"command": "object.transform", "params": {"ids": [target.0], "matrix": [1, 0, 0, 1, 30, 15]}},
                {"command": "select.set", "params": {"ids": [target.0]}}
            ]});
            s.preview("command.batch", &batch).unwrap();
            s.execute("edit.copy", &json!({})).unwrap();
            let copied = s.execute("clipboard.exportSvg", &json!({})).unwrap();
            assert_ne!(copied, previous, "{at}: the copy holds the previewed square");
            let base = s.doc().unwrap().doc.clone();
            if delete {
                s.execute("edit.clear", &json!({"ids": [target.0]})).unwrap();
            } else {
                s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
            }
            assert_ne!(s.doc().unwrap().doc, base, "{at}: the outside edit changes the document");
            let rebased = s.doc().unwrap().doc.clone();
            if commit {
                s.commit_interaction().unwrap();
            } else {
                s.cancel_interaction().unwrap();
                assert_eq!(s.doc().unwrap().doc, rebased, "{at}: a cancel leaves the outside edit without the preview");
            }
            assert_eq!(s.execute("clipboard.exportSvg", &json!({})).unwrap(), copied, "{at}: the copy stays");
            replay_from(&s, start, &mut replayed);
            assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "{at}");
            assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection, "{at}");
            assert_eq!(replayed.doc().unwrap().history.undo.len(), s.doc().unwrap().history.undo.len(), "{at}");
            assert_eq!(replayed.paint, s.paint, "{at}");
            assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), copied, "{at}: the replay copies the preview");
            // An action plays a batch's steps one by one, so it leaves out the preview a replay takes back.
            let action = s.journal_for_action(start);
            assert!(action.iter().all(|(_, p)| p.get("discardedPreview").is_none()), "{at}");
            assert_eq!(action.len() + 1, s.journal.len() - start, "{at}: only the preview's entry is left out");
            let mut action_played = Session::new();
            for (id, p) in s.journal.iter().take(start) {
                action_played.replay(id, p).unwrap();
            }
            for (id, p) in &action {
                action_played.replay(id, p).unwrap();
            }
            assert_eq!(action_played.doc().unwrap().doc, s.doc().unwrap().doc, "{at}: the action leaves the preview off");
        }
    }
}

/// A dialog's preview that sets only the new-art fill, with a copy made inside it, replays with the fill the dialog's
/// cancel puts back after an edit from outside the dialog changed its document.
#[test]
fn a_rebased_defaults_only_preview_replays_with_the_fill_its_cancel_leaves() {
    let (mut s, _, other) = two_squares(true);
    s.prefs.new_art_basic = true;
    let mut replayed = Session::new();
    replayed.prefs.new_art_basic = true;
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();
    s.begin_interaction("Fill").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("paint.setFill", &json!({"color": "#00ffff", "defaultsOnly": true})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
    s.cancel_interaction().unwrap();
    assert!(s.journal.since(start).iter().any(|(_, p)| p.get("discardedPreview").is_some()), "the copy is journaled");
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    assert_eq!(replayed.paint, s.paint, "the replay leaves the fill the cancel put back");
}

/// An undo group canceled from outside a dialog's preview takes the entries the preview acted on out of the journal (here
/// the square it previews), so the copy made inside the preview is not journaled either, and the journal still replays.
#[test]
fn a_canceled_undo_group_leaves_a_dialog_previews_copy_out_of_the_journal() {
    let (mut s, _, _) = two_squares(true);
    let start = s.journal.len();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
    let drawn = s.doc().unwrap().selection.objects[0];
    s.begin_interaction("Transform").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("object.transform", &json!({"ids": [drawn.0], "matrix": [1, 0, 0, 1, 30, 15]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert!(s.doc().unwrap().doc.node(drawn).is_none(), "the cancel takes the drawn square back");
    s.commit_interaction().unwrap();
    let entries = s.journal.since(start);
    assert!(!entries.iter().any(|(_, p)| p.get("discardedPreview").is_some()), "{entries:?}");
    let mut replayed = Session::new();
    for (id, p) in s.journal.iter() {
        replayed.replay(id, p).unwrap_or_else(|e| panic!("{id} replays: {e}"));
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

/// A copy made inside a dialog's preview of art an open undo group drew is journaled in that group when an edit from
/// outside the dialog changes its document, so canceling the group afterwards drops it with the art, and the journal
/// still replays.
#[test]
fn a_rebased_dialog_previews_copy_leaves_the_journal_with_its_canceled_undo_group() {
    let (mut s, _, other) = two_squares(true);
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
    let drawn = s.doc().unwrap().selection.objects[0];
    s.begin_interaction("Transform").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("object.transform", &json!({"ids": [drawn.0], "matrix": [1, 0, 0, 1, 30, 15]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert!(s.doc().unwrap().doc.node(drawn).is_none(), "the cancel takes the drawn square back");
    s.commit_interaction().unwrap();
    assert!(!s.journal.iter().any(|(_, p)| p.get("discardedPreview").is_some()), "the copy leaves with the group");
    let mut replayed = Session::new();
    for (id, p) in s.journal.iter() {
        replayed.replay(id, p).unwrap_or_else(|e| panic!("{id} replays: {e}"));
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

/// A dialog's preview that paints the selection and makes another layer current, with a copy made inside it, replays
/// with the Recent Colors and the current layer the dialog's cancel leaves after an edit from outside the dialog
/// changed its document.
#[test]
fn a_rebased_dialog_preview_replays_with_the_recent_colors_and_layer_its_cancel_leaves() {
    let (mut s, target, _) = two_squares(true);
    let first = s.doc().unwrap().active_layer.unwrap();
    let added = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": first.0})).unwrap();
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();
    s.begin_interaction("Fill").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    let batch = json!({"commands": [
        {"command": "paint.setFill", "params": {"ids": [target.0], "color": "#ff0000"}},
        {"command": "layer.setCurrent", "params": {"id": added}}
    ]});
    s.preview("command.batch", &batch).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    // An edit that selects nothing, so no selection step makes a layer current.
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#101010"})).unwrap();
    s.cancel_interaction().unwrap();
    assert!(s.journal.since(start).iter().any(|(_, p)| p.get("discardedPreview").is_some()), "the copy is journaled");
    assert_eq!(s.doc().unwrap().active_layer, Some(first), "the cancel makes the first layer current again");
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    assert_eq!(replayed.recent_colors, s.recent_colors, "the canceled fill is not a recent color");
    assert_eq!(replayed.last_solid, s.last_solid);
    assert_eq!(replayed.doc().unwrap().active_layer, s.doc().unwrap().active_layer, "the first layer is current");
}

/// A batch of `standalonePaints` steps remembers every paint and a kept preview with a command run inside it only the
/// last one. A replay of either leaves the same recent colors, last color and last gradient, so Apply Last Color and
/// Apply Last Gradient after it paint the same.
#[test]
fn paints_of_a_batch_and_of_a_kept_preview_replay_as_the_last_ones_used() {
    let gradient = json!({"gradient": {"stops": [{"offset": 0, "color": "#112233"}, {"offset": 1, "color": "#445566"}]}});
    for (fill, stroke) in [(gradient.clone(), json!({"color": "#ff0000"})), (json!({"color": "#00ff00"}), gradient)] {
        for preview in [false, true] {
            let at = format!("{fill}, preview {preview}");
            let (mut s, target, other) = two_squares(true);
            s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
            let before = (s.last_solid, s.last_gradient.clone());
            if preview {
                s.begin_interaction("Fill").unwrap();
                s.preview("paint.setFill", &fill).unwrap();
                s.execute("paint.setStroke", &stroke).unwrap();
                s.commit_interaction().unwrap();
            } else {
                let steps = json!([
                    {"command": "paint.setFill", "params": fill, "standalonePaints": true},
                    {"command": "paint.setStroke", "params": stroke, "standalonePaints": true}
                ]);
                s.execute("command.batch", &json!({"commands": steps})).unwrap();
                assert!(s.last_solid != before.0 && s.last_gradient != before.1, "{at}: both are remembered");
            }
            let entry = s.journal.last().unwrap();
            assert_eq!(entry.0, "command.batch", "{at}");
            assert_eq!(entry.1.get("remembersEachPaint").is_some(), !preview, "{at}");
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
            s.execute("paint.lastColor", &json!({"stroke": true})).unwrap();
            s.execute("paint.lastGradient", &json!({"stroke": false})).unwrap();
            let mut replayed = Session::new();
            replay_from(&s, 0, &mut replayed);
            assert_eq!(replayed.recent_colors, s.recent_colors, "{at}");
            assert_eq!(replayed.last_solid, s.last_solid, "{at}");
            assert_eq!(replayed.last_gradient, s.last_gradient, "{at}");
            assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "{at}");
        }
    }
}

/// The paint of a `standalonePaints` step is remembered as the step ends, so the steps after it can apply it and a later
/// paint is the newer one, also with an Undo step between. A batch that fails after that remembers none of them.
#[test]
fn a_step_in_a_batch_uses_the_paint_a_standalone_step_applied_before_it() {
    let (mut s, target, other) = two_squares(true);
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    let remembered = |s: &Session| (s.last_solid, s.last_gradient.clone(), s.recent_colors.clone());
    let before = remembered(&s);
    let mut steps = vec![
        json!({"command": "paint.setFill", "params": {"color": "#ff0000"}, "standalonePaints": true}),
        json!({"command": "paint.setStroke", "params": {"color": "#0000ff"}}),
        json!({"command": "edit.undo", "params": {}}),
    ];
    let mut failing = steps.clone();
    failing.push(json!({"command": "paint.setFill", "params": {"swatch": "No Such Swatch"}}));
    s.execute("command.batch", &json!({"commands": failing})).unwrap_err();
    assert_eq!(remembered(&s), before, "a failed batch remembers no paint");
    // An Undo step takes back the step before the batch, which is not to be the one that drew the square.
    s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
    steps.push(json!({"command": "select.none", "params": {}}));
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    let hex: Vec<String> = s.recent_colors.iter().take(2).map(|c| c.to_hex()).collect();
    assert_eq!((s.last_solid.to_hex(), hex), ("#0000ff".into(), vec!["#0000ff".into(), "#ff0000".into()]));
    for (color, between) in [("#00ff00", "edit.undo"), ("#00ffff", "select.set")] {
        let select = json!({"ids": [target.0]});
        s.execute("select.set", &select).unwrap();
        s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
        let steps = json!([
            {"command": "select.set", "params": select},
            {"command": "paint.setFill", "params": {"color": color}, "standalonePaints": true},
            {"command": between, "params": if between == "select.set" { json!({"ids": [other.0]}) } else { json!({}) }},
            {"command": "paint.lastColor", "params": {"stroke": false}}
        ]);
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        let painted = if between == "select.set" { other } else { target };
        let fill = s.doc().unwrap().doc.node(painted).unwrap().appearance.fill_paint();
        assert_eq!(fill.color().map(|c| c.to_hex()).as_deref(), Some(color), "{between}: Apply Last Color uses the step's paint");
    }
}

/// A journal of an older version has no `remembersEachPaint`: its batches remembered only their last paint, and a
/// replay does too, so a later Apply Last Gradient paints as it did.
#[test]
fn a_batch_an_older_version_journaled_remembers_only_its_last_paint() {
    let (mut s, target, _) = two_squares(true);
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    let before = s.last_gradient.clone();
    let gradient = json!({"stops": [{"offset": 0, "color": "#112233"}, {"offset": 1, "color": "#445566"}]});
    let mut batch = json!({"commands": [
        {"command": "paint.setFill", "params": {"gradient": gradient}, "standalonePaints": true},
        {"command": "paint.setFill", "params": {"color": "#ff0000"}, "standalonePaints": true}
    ]});
    s.replay("command.batch", &batch).unwrap();
    assert_eq!((s.last_solid.to_hex(), &s.last_gradient), ("#ff0000".into(), &before));
    assert!(s.journal.last().unwrap().1.get("remembersEachPaint").is_none(), "it replays the same way again");
    batch["remembersEachPaint"] = json!(true);
    s.replay("command.batch", &batch).unwrap();
    assert_ne!(s.last_gradient, before, "a marked batch remembers each paint");
}

/// A `standalonePaints` shape of a trail in a batch remembers the paint applied before it, and a replay does too.
#[test]
fn a_standalone_shape_of_a_trail_in_a_batch_remembers_the_paint_before_it() {
    let (mut s, target, _) = two_squares(true);
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    let before = s.last_gradient.clone();
    let gradient = json!({"stops": [{"offset": 0, "color": "#112233"}, {"offset": 1, "color": "#445566"}]});
    let shape = json!({"command": "shape.rectangle", "params": {"x": 200, "y": 200, "width": 30, "height": 30}, "standalonePaints": true});
    let steps = json!([
        {"command": "paint.setFill", "params": {"ids": [target.0], "gradient": gradient}},
        {"command": "shape.drawTrail", "params": {"commands": [shape]}},
        {"command": "paint.setFill", "params": {"ids": [target.0], "color": "#ff0000"}}
    ]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    assert_ne!(s.last_gradient, before, "the shape remembers the gradient");
    assert_eq!(s.journal.last().unwrap().1["remembersEachPaint"], true);
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(replayed.last_gradient, s.last_gradient);
    assert_eq!((replayed.last_solid, &replayed.recent_colors), (s.last_solid, &s.recent_colors));
}

/// An undo group canceled from outside a dialog's preview that keeps part of a batch (here its layer step) and drops
/// the square the batch drew leaves the copy made inside the preview of that square out of the journal too, and the
/// journal still replays.
#[test]
fn a_canceled_undo_group_that_rewrites_a_batch_leaves_a_dialog_previews_copy_out_of_the_journal() {
    let (mut s, _, _) = two_squares(true);
    let first = s.doc().unwrap().active_layer.unwrap();
    let added = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": first.0})).unwrap();
    // A group the app begins (a scrubbed field) has no journal entry of its own that the cancel removes.
    s.begin_undo_group();
    let batch = json!({"commands": [
        {"command": "shape.rectangle", "params": {"x": 200, "y": 200, "width": 30, "height": 30}},
        {"command": "layer.setCurrent", "params": {"id": added}}
    ]});
    s.execute("command.batch", &batch).unwrap();
    let drawn = s.doc().unwrap().selection.objects[0];
    s.begin_interaction("Transform").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("object.transform", &json!({"ids": [drawn.0], "matrix": [1, 0, 0, 1, 30, 15]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert!(s.doc().unwrap().doc.node(drawn).is_none(), "the cancel takes the drawn square back");
    let layer_step = |(id, p): &(String, serde_json::Value)| {
        id == "command.batch" && p["commands"].as_array().is_some_and(|c| c.len() == 1 && c[0]["command"] == "layer.setCurrent")
    };
    assert!(s.journal.iter().any(layer_step), "the batch keeps its layer step");
    s.commit_interaction().unwrap();
    assert!(!s.journal.iter().any(|(_, p)| p.get("discardedPreview").is_some()), "the copy leaves with the square");
    let mut replayed = Session::new();
    for (id, p) in s.journal.iter() {
        replayed.replay(id, p).unwrap_or_else(|e| panic!("{id} replays: {e}"));
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

/// A dialog's preview, with a copy made inside it, that Deselect from outside the dialog takes off the document while
/// an undo group with nothing in it yet is open and a step can be redone replays with the group as the live session
/// has it, so a Redo and a canceled group then leave the same document.
#[test]
fn a_rebased_dialog_preview_replays_with_the_undo_group_as_it_was() {
    let (mut s, target, other) = two_squares(true);
    s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.begin_interaction("Transform").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("object.transform", &json!({"ids": [target.0], "matrix": [1, 0, 0, 1, 30, 15]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert!(s.journal.since(start).iter().any(|(_, p)| p.get("discardedPreview").is_some()), "the copy is journaled");
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    assert_eq!(replayed.doc().unwrap().history.undo.len(), s.doc().unwrap().history.undo.len());
    assert_eq!(replayed.doc().unwrap().history.redo.len(), s.doc().unwrap().history.redo.len());
}

/// A dialog's preview that changes the color mode, with a copy made inside it, that Deselect from outside the dialog
/// takes off the document leaves the paints the earlier color mode change recorded, so its Undo and Redo replay with
/// the paints they have in the live session.
#[test]
fn a_rebased_color_mode_preview_replays_without_changing_the_earlier_steps_paints() {
    let (mut s, _, _) = two_squares(true);
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ffff", "defaultsOnly": true})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();
    s.begin_interaction("Document Color Mode").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("command.batch", &json!({"commands": [{"command": "file.documentColorMode", "params": {"mode": "rgb"}}]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    assert!(s.journal.since(start).iter().any(|(_, p)| p.get("discardedPreview").is_some()), "the copy is journaled");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    assert_eq!(replayed.paint, s.paint, "Redo puts back the paints the color mode change recorded");
}

/// A swatch renamed by a dialog's preview, with a copy made inside it, reaches no swatch change record when the
/// preview is taken back after an edit from outside the dialog, in the live session and in a replay.
#[test]
fn a_rebased_dialog_preview_replays_without_its_swatch_rename() {
    let (mut s, _, other) = two_squares(true);
    s.execute("swatch.new", &json!({"name": "Lagoon", "color": "#008080"})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(s.take_swatch_renames(), replayed.take_swatch_renames());
    let start = s.journal.len();
    s.begin_interaction("Swatch Options").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("swatch.edit", &json!({"name": "Lagoon", "newName": "Preview teal"})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
    s.cancel_interaction().unwrap();
    assert!(s.journal.since(start).iter().any(|(_, p)| p.get("discardedPreview").is_some()), "the copy is journaled");
    assert_eq!(s.take_swatch_renames(), vec![], "the live preview's rename is not recorded");
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    assert_eq!(replayed.take_swatch_renames(), vec![], "the replayed preview's rename is not recorded");
}

/// A save made during a dialog's preview that changes no art runs as a step of its own on the document without the
/// preview and dates the document, and a replay keeps those dates. A Caps Lock step in the preview leaves the host's
/// override flag alone in the replay too.
#[test]
fn a_rebased_dialog_preview_replays_with_its_saves_dates_and_the_caps_lock_flag() {
    let dir = vectorcraft_testkit::TempDir::new("rebased-preview-save");
    let (mut s, target, other) = two_squares(true);
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();
    s.begin_interaction("Transform").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview) = (true, true);
    let batch = json!({"commands": [
        {"command": "select.set", "params": {"ids": [target.0, other.0]}},
        {"command": "view.capsLock", "params": {"on": true}}
    ]});
    s.preview("command.batch", &batch).unwrap();
    let path = dir.join("preview.vectorcraft").to_string_lossy().into_owned();
    s.execute("file.saveAs", &json!({"path": path, "modified": 2_000_000_100})).unwrap();
    assert_eq!(s.doc().unwrap().doc.metadata.modified, Some(2_000_000_100), "the save dates the document");
    s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(s.doc().unwrap().doc.metadata.modified, Some(2_000_000_100), "the dates stay after the cancel");
    assert!(s.journal.since(start).iter().any(|(id, _)| id == "file.saveAs"), "the save is journaled as a step of its own");
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "the replay keeps the save's dates");
    assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
    assert_eq!(replayed.caps_lock_set, s.caps_lock_set, "the preview's Caps Lock step sets no override");
    assert_eq!(replayed.caps_lock, s.caps_lock, "the canceled preview's Caps Lock state is gone in both");
}

/// A dialog's preview can put an envelope in place of the selected square, so nothing it selects is in the document
/// under it. After a command from outside the dialog that leaves the selection alone, the dialog previews on its square
/// again, and new art keeps the paints the command set. Locking a layer that is locked and drawing with `select: false`
/// leave the selection alone. A command that selects, deselects or locks gives the dialog the objects that are left. The
/// journal replays the same document, selection and paints.
#[test]
fn a_dialog_keeps_its_objects_unless_an_outside_command_selects_or_locks() {
    const WARP: &str = "object.envelope.makeWithWarp";
    let (mut drawn, target, other) = two_squares(true);
    let layer = drawn.doc().unwrap().doc.layers[0].id;
    let locked = drawn.execute("layer.new", &json!({"top": true, "locked": true})).unwrap()["id"].as_u64().unwrap();
    drawn.execute("layer.setCurrent", &json!({"id": layer.0})).unwrap();
    let st = drawn.doc().unwrap();
    assert_eq!((st.doc.layers[0].id, st.current_layer()), (layer, Some(layer)));
    for (command, params, kept) in [
        ("swatch.new", json!({"name": "Ink", "color": "#101010"}), vec![target]),
        ("paint.setFill", json!({"color": "#ff0000"}), vec![target]),
        ("layer.setProps", json!({"id": locked, "locked": true}), vec![target]),
        ("shape.rectangle", json!({"x": 200, "y": 200, "width": 30, "height": 30, "select": false}), vec![target]),
        ("select.set", json!({"ids": [other.0]}), vec![other]),
        ("select.none", json!({}), vec![]),
        ("layer.setProps", json!({"id": layer.0, "locked": true}), vec![]),
    ] {
        let (mut s, mut replayed) = (Session::new(), Session::new());
        replay_from(&drawn, 0, &mut s);
        replay_from(&drawn, 0, &mut replayed);
        let start = s.journal.len();
        s.begin_interaction("Make Envelope").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        (it.dialog, it.dialog_preview) = (true, true);
        s.preview(WARP, &json!({"style": "arc", "bend": 20})).unwrap();
        assert!(!s.doc().unwrap().selection.objects.contains(&target), "{command}: the preview selects the envelope");

        s.execute(command, &params).unwrap();
        assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().selection.objects, kept, "{command}");
        let again = s.preview(WARP, &json!({"style": "arc", "bend": 40}));
        assert_eq!(again.is_ok(), !kept.is_empty(), "{command}: {again:?}");
        s.commit_interaction().unwrap();
        replay_from(&s, start, &mut replayed);
        let state = |s: &Session| {
            let st = s.doc().unwrap();
            (st.doc.clone(), st.selection.objects.clone(), st.history.undo.len(), s.paint.clone())
        };
        assert_eq!(state(&replayed), state(&s), "{command}");
    }
}

/// A dialog's preview can put outlines in place of one of its two objects, a text, and keep the other, a square. A
/// command from outside the dialog that locks or deletes the square leaves the dialog its text.
#[test]
fn a_dialog_keeps_its_text_when_an_outside_command_locks_or_deletes_its_square() {
    let (mut drawn, square, _) = two_squares(true);
    let text = NodeId(drawn.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello", "size": 12})).unwrap()["id"].as_u64().unwrap());
    drawn.execute("select.set", &json!({"ids": [text.0, square.0]})).unwrap();
    for (command, params) in [("object.setProps", json!({"ids": [square.0], "locked": true})), ("edit.clear", json!({"ids": [square.0]}))] {
        let (mut s, mut replayed) = (Session::new(), Session::new());
        replay_from(&drawn, 0, &mut s);
        replay_from(&drawn, 0, &mut replayed);
        let start = s.journal.len();
        s.begin_interaction("Create Outlines").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        (it.dialog, it.dialog_preview) = (true, true);
        let outlined = s.preview("type.createOutlines", &json!({})).unwrap();
        let group = NodeId(outlined["ids"][0].as_u64().unwrap());
        let st = s.doc().unwrap();
        assert!(st.doc.node(text).is_none(), "{command}: the preview replaces the text");
        assert!(st.doc.node(group).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. })), "{command}: the preview makes an outline group");
        assert_eq!(st.selection.objects, [square, group], "{command}: the square and outline group are selected");

        s.execute(command, &params).unwrap();
        assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().selection.objects, [text], "{command}: the dialog keeps the text");
        s.cancel_interaction().unwrap();
        replay_from(&s, start, &mut replayed);
        let (st, replayed) = (s.doc().unwrap(), replayed.doc().unwrap());
        let square_after = st.doc.node(square).map(|n| n.locked);
        assert_eq!(square_after, (command == "object.setProps").then_some(true), "{command}: the outside edit survives cancel");
        assert_eq!(st.selection.objects, [text], "{command}: the text remains selected after cancel");
        let state = |st: &DocState| (st.doc.clone(), st.selection.objects.clone());
        assert_eq!(state(replayed), state(st), "{command}: the journal replays the document and selection");
    }
}

/// A dialog's preview can change the look of new art. An outside drawing command uses the look from before the preview,
/// or the look of the object the preview selected when New Art Has Basic Appearance is off. A refused command leaves
/// the preview on show, and Cancel restores the starting paints when no outside edit ran. The journal replays the same
/// art and paints.
#[test]
fn art_drawn_during_a_dialogs_preview_has_none_of_its_look() {
    let (mut drawn, target, other) = two_squares(true);
    drawn.execute("paint.setFill", &json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
    for id in [other, target] {
        drawn.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    }
    for (basic, command, params, like) in [
        (false, "effect.apply", json!({"effect": "stylize.dropShadow"}), target),
        (true, "paint.setFill", json!({"color": "#ff0000"}), target),
        (false, "select.set", json!({"ids": [other.0]}), other),
        (true, "select.set", json!({"ids": [other.0]}), target),
        (true, "command.batch", json!({"commands": [{"command": "select.set", "params": {"ids": [other.0]}, "standalonePaints": true}]}), target),
    ] {
        for draw in [true, false] {
            let case = format!("{command}, basic {basic}, draw {draw}");
            let (mut s, mut replayed) = (Session::new(), Session::new());
            replay_from(&drawn, 0, &mut s);
            replay_from(&drawn, 0, &mut replayed);
            let start = s.journal.len();
            s.execute("appearance.setNewArtBasic", &json!({"on": basic})).unwrap();
            let before = s.paint.clone();
            s.begin_interaction("Dialog").unwrap();
            let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
            (it.dialog, it.dialog_preview) = (true, true);
            s.preview(command, &params).unwrap();
            let shown = s.paint.clone();
            assert_ne!(shown, before, "{case}: the preview changes the look of new art");

            assert!(s.execute("object.move", &json!({"ids": [u32::MAX], "dx": 1, "dy": 1})).is_err(), "{case}: the move is refused");
            assert_eq!(s.paint, shown, "{case}: the refused command leaves the preview on show");
            let square = draw.then(|| {
                let square = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap();
                NodeId(square["id"].as_u64().unwrap())
            });
            s.cancel_interaction().unwrap();
            let doc = &s.doc().unwrap().doc;
            if let Some(square) = square {
                let look = |id: NodeId| &doc.node(id).unwrap().appearance;
                assert_eq!(look(square), look(like), "{case}: the outside square's appearance");
            } else {
                assert_eq!(s.paint, before, "{case}: Cancel restores the starting paints");
            }
            replay_from(&s, start, &mut replayed);
            assert_eq!(&replayed.doc().unwrap().doc, doc, "{case}: the replayed document");
            assert_eq!(replayed.paint, s.paint, "{case}: the replayed paints");
        }
    }
}

/// A command that turns on New Art Has Basic Appearance or chooses another drawing mode takes a dialog's preview of new
/// art off. The dialog previews again with that setting, and OK records the art on show. Choosing the drawing mode that
/// is set already leaves the preview on show.
#[test]
fn new_art_settings_chosen_during_a_preview_show_before_ok() {
    let square = json!({"x": 200, "y": 200, "width": 30, "height": 30});
    for (command, params) in [("appearance.setNewArtBasic", json!({"on": true})), ("view.drawMode", json!({"mode": "behind"}))] {
        let (mut s, target, _) = two_squares(true);
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        s.execute("effect.apply", &json!({"effect": "stylize.dropShadow"})).unwrap();
        let baseline = s.doc().unwrap().doc.clone();
        s.begin_interaction("Square").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        (it.dialog, it.dialog_preview) = (true, true);
        let id = NodeId(s.preview("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap());
        let first = s.doc().unwrap().doc.clone();
        assert_eq!(first.node(id).unwrap().appearance, baseline.node(target).unwrap().appearance, "{command}: new art inherits the effect");
        assert!(first.position(id).unwrap().1 > first.position(target).unwrap().1, "{command}: Draw Normal puts new art above the target");

        s.execute("view.drawMode", &json!({"mode": "normal"})).unwrap();
        assert_eq!(s.doc().unwrap().doc, first, "{command}: choosing the current mode keeps the preview on show");
        s.execute(command, &params).unwrap();
        assert_eq!(s.doc().unwrap().doc, baseline, "{command}: the old preview is removed");
        let again = NodeId(s.preview("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap());
        let shown = s.doc().unwrap().doc.clone();
        if command == "appearance.setNewArtBasic" {
            assert_ne!(shown.node(again).unwrap().appearance, first.node(id).unwrap().appearance, "{command}: the preview loses the effect");
        } else {
            assert!(shown.position(again).unwrap().1 < shown.position(target).unwrap().1, "{command}: the preview draws behind the target");
        }
        s.preview("shape.rectangle", &square).unwrap();
        s.commit_interaction().unwrap();
        assert_eq!(s.doc().unwrap().doc.layers, shown.layers, "{command}: OK records the art on show");
    }
}

/// Isolating a group takes a dialog's preview off and places its next rectangle inside the group.
#[test]
fn a_group_isolated_during_a_preview_receives_the_next_rectangle() {
    let (mut s, target, other) = two_squares(true);
    let group = NodeId(s.execute("object.group", &json!({"ids": [target.0, other.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let (layer, selection, paint) = (st.active_layer, st.selection.clone(), s.paint.clone());
    assert!(selection.is_empty());
    assert_eq!(st.isolation, None);
    assert_eq!(st.doc.position(group).unwrap().0, layer);
    let undo = st.history.undo.len();
    begin_live_dialog(&mut s);
    let square = json!({"x": 200, "y": 200, "width": 30, "height": 30, "select": false});
    let first = NodeId(s.preview("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap());
    let st = s.doc().unwrap();
    assert_eq!(st.doc.position(first).unwrap().0, layer);
    assert_eq!(st.selection, selection);
    assert_eq!(s.paint, paint);

    s.execute("object.isolate", &json!({"id": group.0})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!((st.active_layer, st.isolation), (layer, Some(group)));
    assert_eq!(st.selection, selection);
    assert_eq!(s.paint, paint);
    assert_eq!(st.doc.position(first), None);

    let again = NodeId(s.preview("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap());
    let shown = s.doc().unwrap().doc.layers.clone();
    assert_eq!(s.doc().unwrap().doc.position(again).unwrap().0, Some(group));
    s.commit_interaction().unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.doc.layers, shown);
    assert_eq!(st.history.undo.len(), undo + 1);
}

/// Starts a live dialog interaction.
fn begin_live_dialog(s: &mut Session) {
    s.begin_interaction("Dialog").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview) = (true, true);
}

/// Checks the units edit after Cancel or after undoing the kept move.
fn check_units_step(s: &mut Session, undo: usize) {
    let st = s.doc().unwrap();
    assert_eq!((st.doc.units, st.history.undo.len()), (Unit::Millimeters, undo + 1));
    assert_eq!(s.execute("edit.undo", &json!({})).unwrap()["undone"], "Document Setup");
    let st = s.doc().unwrap();
    assert_eq!((st.doc.units, st.history.undo.len()), (Unit::Points, undo));
}

/// A live dialog leaves the units edit in its own undo step.
#[test]
fn units_set_during_a_live_dialog_survive_cancel_and_ok() {
    for keep in [false, true] {
        let (mut s, target, _) = two_squares(true);
        let undo = s.doc().unwrap().history.undo.len();
        begin_live_dialog(&mut s);
        let moving = json!({"dx": 20, "dy": 10});
        s.preview("object.move", &moving).unwrap();
        s.execute("prefs.set", &json!({"values": {"unitsGeneral": "inches"}, "documentUnits": false})).unwrap();
        assert_eq!(s.default_units(), Unit::Inches);
        assert_eq!(s.doc().unwrap().doc.units, Unit::Points);

        s.execute("prefs.set", &json!({"key": "unitsGeneral", "value": "millimeters"})).unwrap();
        s.preview("object.move", &moving).unwrap();
        if keep {
            s.commit_interaction().unwrap();
            let st = s.doc().unwrap();
            assert_eq!(st.doc.units, Unit::Millimeters);
            assert_eq!(st.doc.bounds_of(&[target], false), Some(Rect::new(120.0, 110.0, 160.0, 150.0)));
            assert_eq!(st.history.undo.len(), undo + 2);
            s.execute("edit.undo", &json!({})).unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)));
        check_units_step(&mut s, undo);
    }
}

/// A Selection tool drag leaves the units edit in its own undo step.
#[test]
fn units_set_during_a_selection_drag_survive_escape_and_release() {
    for keep in [false, true] {
        let (mut s, target, _) = two_squares(true);
        s.select_tool("selection", view()).unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
        assert!(s.in_interaction());
        s.execute("prefs.set", &json!({"values": {"unitsGeneral": "millimeters"}})).unwrap();
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        if !keep {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        }
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        if keep {
            let st = s.doc().unwrap();
            assert_eq!(st.doc.units, Unit::Millimeters);
            assert_eq!(st.doc.bounds_of(&[target], false), Some(Rect::new(150.0, 130.0, 190.0, 170.0)));
            assert_eq!(st.history.undo.len(), undo + 2);
            s.execute("edit.undo", &json!({})).unwrap();
        }
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)));
        check_units_step(&mut s, undo);
    }
}

/// A grid change stays through a live dialog's next preview, Cancel, OK and Undo.
#[test]
fn a_grid_set_during_a_live_dialog_survives_preview_cancel_ok_and_undo() {
    for keep in [false, true] {
        let (mut s, ..) = two_squares(true);
        let undo = s.doc().unwrap().history.undo.len();
        begin_live_dialog(&mut s);
        s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        s.execute("prefs.set", &json!({"key": "gridlineEvery", "value": 36})).unwrap();
        s.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
        assert_eq!(s.doc().unwrap().doc.grid.spacing, 36.0);

        if keep {
            s.commit_interaction().unwrap();
            let st = s.doc().unwrap();
            assert_eq!((st.doc.grid.spacing, st.history.undo.len()), (36.0, undo + 1));
            s.execute("edit.undo", &json!({})).unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        let st = s.doc().unwrap();
        assert_eq!((st.doc.grid.spacing, st.history.undo.len()), (36.0, undo));
    }
}

/// A grid change stays through a Selection tool drag's next preview, Escape, release and Undo.
#[test]
fn a_grid_set_during_a_selection_drag_survives_preview_escape_release_and_undo() {
    for keep in [false, true] {
        let (mut s, ..) = two_squares(true);
        s.select_tool("selection", view()).unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
        assert!(s.in_interaction());
        s.execute("prefs.set", &json!({"key": "gridlineEvery", "value": 36})).unwrap();
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        assert_eq!(s.doc().unwrap().doc.grid.spacing, 36.0);

        if !keep {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        }
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        if keep {
            let st = s.doc().unwrap();
            assert_eq!((st.doc.grid.spacing, st.history.undo.len()), (36.0, undo + 1));
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let st = s.doc().unwrap();
        assert_eq!((st.doc.grid.spacing, st.history.undo.len()), (36.0, undo));
    }
}

/// With an envelope on show in place of the selected square, a fill chosen from outside the dialog goes to new art alone.
/// The dialog's square is selected again after it: new art keeps the fill with New Art Has Basic Appearance on or with
/// `defaultsOnly`, and has the square's look otherwise. A cancel leaves it so, also after another preview. A rectangle
/// that another command draws has that fill. With the setting off, new art has the look of the selected square from that
/// command on, as it does without a dialog. The journal replays the same paints.
#[test]
fn a_fill_chosen_while_a_dialog_previews_replays_as_the_cancel_leaves_it() {
    const WARP: &str = "object.envelope.makeWithWarp";
    let (drawn, ..) = two_squares(true);
    let fill = |s: &Session| s.paint.fill.color().map(|c| c.to_hex());
    let bend = json!({"style": "arc", "bend": 20});
    for (basic, only) in [(true, false), (false, false), (true, true), (false, true)] {
        for (again, draw) in [(false, false), (true, false), (false, true), (true, true)] {
            let case = format!("basic {basic}, defaults only {only}, previewed again {again}, drawn {draw}");
            let (mut s, mut replayed) = (Session::new(), Session::new());
            replay_from(&drawn, 0, &mut s);
            replay_from(&drawn, 0, &mut replayed);
            let start = s.journal.len();
            s.execute("appearance.setNewArtBasic", &json!({"on": basic})).unwrap();
            let (chosen, square) = (Some("#ff0000".to_string()), fill(&s));
            s.begin_interaction("Make Envelope").unwrap();
            let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
            (it.dialog, it.dialog_preview) = (true, true);
            s.preview(WARP, &bend).unwrap();

            s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": only})).unwrap();
            let kept = if basic || only { &chosen } else { &square };
            let left = if draw && !basic { &square } else { kept };
            assert_eq!(fill(&s), *kept, "{case}: after the command");
            if again {
                s.preview(WARP, &bend).unwrap();
            }
            if draw {
                let params = json!({"x": 200, "y": 200, "width": 30, "height": 30, "select": false});
                let id = NodeId(s.execute("shape.rectangle", &params).unwrap()["id"].as_u64().unwrap());
                assert_eq!(fill(&s), *left, "{case}: after the rectangle");
                let doc = &s.doc().unwrap().doc;
                let drawn = doc.node(id).unwrap().appearance.fill().and_then(|f| f.paint.color()).map(|c| c.to_hex());
                assert_eq!(drawn, *kept, "{case}: the rectangle's fill");
            }
            s.cancel_interaction().unwrap();
            assert_eq!(fill(&s), *left, "{case}: after the cancel");
            replay_from(&s, start, &mut replayed);
            assert_eq!(replayed.paint, s.paint, "{case}: the replayed paints");
            assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "{case}: the replayed document");
        }
    }
}

/// Save As writes the drawing on show during a panel field gesture.
#[test]
fn save_as_writes_a_panel_field_preview() {
    let dir = vectorcraft_testkit::TempDir::new("panel-field-save");
    let path = dir.join("drawing.vectorcraft");
    let (mut s, target, _) = two_squares(true);
    let original = s.doc().unwrap().doc.node(target).cloned();

    s.begin_interaction("Panel Field").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview, it.field_preview) = (true, false, true);
    s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
    let shown = s.doc().unwrap().doc.node(target).cloned();
    s.execute("file.saveAs", &json!({"path": path, "pdfCompatible": false})).unwrap();

    let written = vectorcraft_format::load(&std::fs::read(&path).unwrap()).unwrap();
    assert_ne!(shown, original);
    assert_eq!(written.node(target).cloned(), shown);
}

/// A save during a dialog's live preview that moves art writes the document without the preview, whether or not the
/// dialog runs outside commands as steps of their own, and the preview goes on; the journal replays the same file.
#[test]
fn a_save_during_a_live_preview_writes_and_replays_without_the_preview() {
    for marked in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("live-preview-save");
        let (mut s, target, other) = two_squares(true);
        let mut replayed = Session::new();
        replay_from(&s, 0, &mut replayed);
        let start = s.journal.len();
        let mut base = Session::new();
        replay_from(&s, 0, &mut base);
        let path = dir.join("preview.svg");
        base.execute("file.saveAs", &json!({"path": path.to_string_lossy(), "modified": 2_000_000_100})).unwrap();
        let confirmed = std::fs::read(&path).unwrap();

        s.begin_interaction("Transform").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        (it.dialog, it.dialog_preview) = (marked, true);
        s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
        let shown = s.doc().unwrap().doc.node(target).cloned();
        s.execute("file.saveAs", &json!({"path": path.to_string_lossy(), "modified": 2_000_000_100})).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), confirmed, "marked {marked}: the file holds none of the preview");
        assert!(s.in_interaction(), "marked {marked}: the preview goes on");
        // A dialog that runs outside commands as steps of their own previews again with its next value.
        if !marked {
            assert_eq!(s.doc().unwrap().doc.node(target).cloned(), shown, "the preview stays on show");
        }
        s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
        s.cancel_interaction().unwrap();
        assert!(s.journal.since(start).iter().any(|(id, _)| id == "file.saveAs"), "marked {marked}: the save is journaled");

        std::fs::remove_file(&path).unwrap();
        replay_from(&s, start, &mut replayed);
        assert_eq!(std::fs::read(&path).unwrap(), confirmed, "marked {marked}: the replay writes the same file");
        assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "marked {marked}");
    }
}

#[test]
fn a_save_during_a_live_preview_keeps_the_previewed_pattern_in_new_art() {
    let dir = vectorcraft_testkit::TempDir::new("live-preview-pattern-save");
    let path = dir.join("drawing.vectorcraft");
    let (mut s, _) = session(true);
    s.begin_interaction("Pattern").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview) = (true, true);
    s.preview("swatch.library.add", &json!({"library": "geometric-patterns", "names": ["Polka Dots"], "apply": "fill"})).unwrap();
    let fill = s.paint.fill.clone();
    assert!(matches!(&fill, Paint::Pattern { pattern, .. } if pattern == "Polka Dots"));

    s.execute("file.saveAs", &json!({"path": path, "modified": null, "pdfCompatible": false, "preview": false})).unwrap();
    assert!(s.in_interaction());
    assert_eq!(s.paint.fill, fill);
    let written = vectorcraft_format::load(&std::fs::read(&path).unwrap()).unwrap();
    assert!(written.pattern("Polka Dots").is_none());
}

/// A print to the save's destination replays before the save even when a canvas press cancels the preview.
#[test]
fn a_save_replays_after_a_print_to_the_same_path_during_a_canceled_preview() {
    check_preview_print_before_save(false, "file.saveAs", |s| {
        pointer(s, PointerKind::Down, 200.0, 200.0);
        pointer(s, PointerKind::Up, 200.0, 200.0);
    });
}

/// Save a Copy replays after a marked preview's print to the same path when Cancel ends the preview.
#[test]
fn save_copy_replays_after_a_print_to_the_same_path_during_a_canceled_marked_preview() {
    check_preview_print_before_save(true, "file.saveCopy", |s| s.discard_dialog_preview().unwrap());
}

/// Save As replays after a marked preview's print to the same path when Cancel ends the preview.
#[test]
fn save_as_replays_after_a_print_to_the_same_path_during_a_canceled_marked_preview() {
    check_preview_print_before_save(true, "file.saveAs", |s| s.discard_dialog_preview().unwrap());
}

/// The dialog's Cancel, or its next preview, drops a print already replayed before a save to the same path, so the
/// replay does not print over the saved file.
#[test]
fn a_dropped_preview_does_not_replay_its_print_over_a_later_save() {
    for marked in [false, true] {
        check_preview_print_before_save(marked, "file.saveAs", |s| s.cancel_interaction().unwrap());
        check_preview_print_before_save(marked, "file.saveCopy", |s| {
            s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            s.commit_interaction().unwrap();
        });
    }
}

/// Keeping the preview replays its edits without printing again over the later save.
#[test]
fn a_save_replays_after_a_print_to_the_same_path_during_a_committed_preview() {
    check_preview_print_before_save(false, "file.saveAs", |s| s.commit_interaction().unwrap());
}

/// A package writes the preview's drawing before Save a Copy overwrites it, even when Cancel ends the preview.
#[test]
fn a_save_copy_replays_after_a_package_to_the_same_path_during_a_canceled_preview() {
    let dir = vectorcraft_testkit::TempDir::new("preview-package-before-save");
    let source = dir.join("drawing.vectorcraft");
    let path = dir.join("handoff").join("drawing.vectorcraft");
    let (mut s, target, _) = two_squares(true);
    s.execute("file.saveAs", &json!({"path": source, "modified": 2_000_000_100, "pdfCompatible": false, "preview": false})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();

    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
    s.execute("file.package", &json!({"folder": source.parent().unwrap(), "name": "handoff", "copyFonts": false, "report": false})).unwrap();
    let packaged = std::fs::read(&path).unwrap();
    s.execute("file.saveCopy", &json!({"path": path, "pdfCompatible": false, "preview": false})).unwrap();
    s.discard_dialog_preview().unwrap();
    let saved = std::fs::read(&path).unwrap();
    assert_ne!(packaged, saved);

    std::fs::remove_file(&path).unwrap();
    replay_from(&s, start, &mut replayed);
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

/// A metadata template written from a preview replays before the save that overwrote it.
#[test]
fn a_save_replays_after_a_metadata_template_to_the_same_path_during_a_canceled_preview() {
    let dir = vectorcraft_testkit::TempDir::new("preview-metadata-before-save");
    let path = dir.join("drawing.vectorcraft");
    let (mut s, _, _) = two_squares(true);
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();

    s.begin_interaction("File Info").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("file.info", &json!({"author": "Preview author"})).unwrap();
    s.execute("file.info.saveTemplate", &json!({"path": path})).unwrap();
    let template = std::fs::read(&path).unwrap();
    s.execute("file.saveAs", &json!({"path": path, "modified": 2_000_000_100, "pdfCompatible": false, "preview": false})).unwrap();
    s.discard_dialog_preview().unwrap();
    let saved = std::fs::read(&path).unwrap();
    assert_ne!(template, saved);

    std::fs::remove_file(&path).unwrap();
    replay_from(&s, start, &mut replayed);
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

fn check_preview_print_before_save(marked: bool, save: &str, finish: impl FnOnce(&mut Session)) {
    check_preview_output_before_save("file.print", json!({"format": "pdf"}), marked, save, finish);
}

/// A CSS export to the save's path during an unmarked preview replays before the save after Cancel.
#[test]
fn a_save_replays_after_a_css_export_to_the_same_path_during_a_canceled_preview() {
    check_preview_output_before_save("css.export", json!({}), false, "file.saveAs", |s| s.discard_dialog_preview().unwrap());
}

/// A swatch library written to the save's path during an unmarked preview replays before the save after OK.
#[test]
fn a_save_replays_after_a_swatch_library_to_the_same_path_during_a_committed_preview() {
    check_preview_output_before_save("swatch.library.save", json!({"format": "gpl"}), false, "file.saveAs", |s| s.commit_interaction().unwrap());
}

/// Runs `output` with `params` and a `path` on the preview, then `save` to the same path, then `finish`;
/// the live file and the replayed file match.
fn check_preview_output_before_save(output: &str, mut params: serde_json::Value, marked: bool, save: &str, finish: impl FnOnce(&mut Session)) {
    let dir = vectorcraft_testkit::TempDir::new("preview-print-before-save");
    let path = dir.join("drawing.vectorcraft");
    let (mut s, target, _) = two_squares(true);
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();

    s.begin_interaction("Move").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview) = (marked, true);
    s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
    params["path"] = json!(path);
    s.execute(output, &params).unwrap();
    let printed = std::fs::read(&path).unwrap();
    s.execute(save, &json!({"path": path, "modified": 2_000_000_100, "pdfCompatible": false, "preview": false})).unwrap();
    let saved = std::fs::read(&path).unwrap();
    assert_ne!(printed, saved);
    finish(&mut s);
    assert!(!s.in_interaction());
    assert_eq!(std::fs::read(&path).unwrap(), saved, "{save}, marked {marked}: after finishing the live preview");

    std::fs::remove_file(&path).unwrap();
    replay_from(&s, start, &mut replayed);
    assert_eq!(std::fs::read(&path).unwrap(), saved, "{save}, marked {marked}");
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

/// Replaying a print before the save leaves the original clipboard and preferences for the committed preview.
#[test]
fn replaying_a_preview_print_does_not_change_the_inputs_of_the_committed_preview() {
    let dir = vectorcraft_testkit::TempDir::new("preview-print-clipboard");
    let path = dir.join("drawing.vectorcraft");
    let (mut s, target, other) = two_squares(true);
    s.execute("edit.copy", &json!({})).unwrap();
    let basic = s.prefs.new_art_basic;
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();

    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
    s.execute("edit.paste", &json!({"dx": 50, "dy": 0})).unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("appearance.setNewArtBasic", &json!({"on": !basic})).unwrap();
    s.execute("file.print", &json!({"path": path, "format": "pdf"})).unwrap();
    s.execute("file.saveAs", &json!({"path": path, "modified": 2_000_000_100, "pdfCompatible": false, "preview": false})).unwrap();

    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.prefs.new_art_basic, basic, "the output batch leaves preferences for the retained commands");
    let after_save = s.journal.len();
    s.commit_interaction().unwrap();
    replay_from(&s, after_save, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc, "the committed batch pastes the original clipboard item");
    assert_eq!(replayed.prefs.new_art_basic, s.prefs.new_art_basic);
}

/// A replacement request during a preview leaves export settings and files alone when a save and commit replay.
#[test]
fn a_save_and_preview_commit_do_not_replay_an_unconfirmed_screen_export() {
    let dir = vectorcraft_testkit::TempDir::new("preview-unconfirmed-screen-export");
    let folder = dir.join("export");
    let existing = folder.join("Artboard-1.svg");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(&existing, b"existing export").unwrap();
    let (mut s, target, _) = two_squares(true);
    let settings = s.doc().unwrap().doc.export_settings.clone();
    s.replace_check = Some(Arc::new(|path| std::path::Path::new(path).exists()));

    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
    let reply = s.execute("document.exportForScreens", &json!({"folder": folder, "formats": [{"format": "svg"}]})).unwrap();
    assert!(reply["replaces"][0].as_str().is_some(), "{reply}");
    s.execute("file.saveAs", &json!({"path": dir.join("drawing.vectorcraft"), "modified": 2_000_000_100, "preview": false})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().doc.export_settings, settings);
    assert_eq!(std::fs::read(&existing).unwrap().as_slice(), b"existing export");

    std::fs::remove_file(&existing).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc.export_settings, s.doc().unwrap().doc.export_settings);
    assert!(std::fs::read_dir(&folder).unwrap().next().is_none());
}

/// With the Quick Pen selected, `file.saveAs` and `document.save` during a dialog's live preview still write the
/// document without the preview, and the preview stays on show.
#[test]
fn saving_with_quick_pen_selected_excludes_an_unmarked_dialog_preview() {
    let dir = vectorcraft_testkit::TempDir::new("quick-pen-dialog-save");
    let path = dir.join("drawing.svg");
    let save = json!({"path": path.to_string_lossy(), "modified": 2_000_000_100});
    let (mut s, target, _) = two_squares(true);
    s.select_tool("quickPen", view()).unwrap();
    s.execute("file.saveAs", &save).unwrap();
    let confirmed = std::fs::read(&path).unwrap();
    let original = s.doc().unwrap().doc.node(target).cloned();

    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
    let shown = s.doc().unwrap().doc.node(target).cloned();
    assert_ne!(shown, original);
    for command in ["file.saveAs", "document.save"] {
        s.execute(command, &save).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), confirmed, "{command}");
        assert!(s.in_interaction(), "{command}");
        assert_eq!(s.doc().unwrap().doc.node(target).cloned(), shown, "{command}");
    }
}

/// A Selection drag after a failed dialog preview moves the object selected by the press, including on replay.
#[test]
fn a_drag_after_a_failed_dialog_preview_moves_the_pressed_object() {
    let (mut s, target, other) = two_squares(true);
    s.select_tool("selection", view()).unwrap();
    let original = s.doc().unwrap().doc.clone();
    s.begin_interaction("Fill Color").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    assert!(s.preview("paint.setFill", &json!({"color": true})).is_err());

    pointer(&mut s, PointerKind::Down, 20.0, 20.0);
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [other]);
    pointer(&mut s, PointerKind::Drag, 55.0, 20.0);
    let shown = &s.doc().unwrap().doc;
    assert_eq!(shown.node(target), original.node(target));
    assert_ne!(shown.bounds_of(&[other], false), original.bounds_of(&[other], false));
    pointer(&mut s, PointerKind::Up, 55.0, 20.0);
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.node(target), original.node(target));
    assert_ne!(doc.bounds_of(&[other], false), original.bounds_of(&[other], false));

    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(&replayed.doc().unwrap().doc, doc);
}

/// A drawing tool press inherits the restored selection's paint, and the journal replays with that same paint.
#[test]
fn a_press_after_a_dialog_selection_preview_inherits_the_shown_objects_paint() {
    let (mut s, target, other) = two_squares(true);
    s.execute("prefs.set", &json!({"key": "newArtBasic", "value": false})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [target.0], "color": "#ff0000"})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    s.select_tool("rectangle", view()).unwrap();
    let fill = |s: &Session| s.paint.fill.color().map(|c| c.to_hex());
    assert_eq!(fill(&s).as_deref(), Some("#ff0000"));

    s.begin_interaction("Select").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("select.set", &json!({"ids": [other.0]})).unwrap();
    pointer(&mut s, PointerKind::Down, 200.0, 200.0);
    assert_eq!(s.doc().unwrap().selection.objects, [other]);
    assert_eq!(fill(&s).as_deref(), Some("#0000ff"));

    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert_eq!(replayed.doc().unwrap().selection.objects, [other]);
    assert_eq!(fill(&replayed), fill(&s));
}

/// An edit of the text at the Type tool's caret, made while a dialog's preview shows and with no press before it.
type TextEdit = fn(&mut Session);

/// Every edit the Type tool makes of its text while a dialog previews reads the text without the preview: the text it
/// leaves is the text the same edit leaves with no dialog open, and one Undo takes back the edit alone.
#[test]
fn text_edits_during_a_dialog_preview_take_none_of_its_formatting() {
    let edits: [(&str, bool, TextEdit); 9] = [
        ("typed text", true, |s| drop(s.tool_text("ab", view()).unwrap())),
        ("typed text in two inputs", true, |s| {
            s.tool_typed_text("a", view()).unwrap();
            s.tool_typed_text("b", view()).unwrap();
        }),
        ("marked text", true, |s| drop(s.tool_preedit("ab", None, view()).unwrap())),
        ("an IME deletion", true, |s| drop(s.tool_ime_delete_surrounding(1, 1, vectorcraft_tools::SurroundingUnit::Chars, view()).unwrap())),
        ("Enter", true, |s| drop(s.tool_key(ToolKey::Enter, Mods::default(), view()).unwrap())),
        ("Backspace", true, |s| drop(s.tool_key(ToolKey::Backspace, Mods::default(), view()).unwrap())),
        ("Delete", true, |s| drop(s.tool_key(ToolKey::Delete, Mods::default(), view()).unwrap())),
        ("Tab, a list level down", false, |s| drop(s.tool_key(ToolKey::Tab, Mods::default(), view()).unwrap())),
        ("Alt+Right, a kerning step", false, |s| drop(s.tool_key(ToolKey::Right, Mods { alt: true, ..Mods::default() }, view()).unwrap())),
    ];
    for real_time in [true, false] {
        for (name, types, edit) in &edits {
            let case = format!("{name}, real time {real_time}");
            let run = |previews: bool| {
                let (mut s, _) = session(real_time);
                let text = json!({"x": 100, "y": 200, "text": "One\nTwo\nThree", "size": 12});
                let id = s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap();
                s.execute("text.setFormat", &json!({"ids": [id], "list": "bullet"})).unwrap();
                s.select_tool("type", view()).unwrap();
                s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 4, "caret": 4}));
                let before = s.doc().unwrap().doc.clone();
                let steps = s.doc().unwrap().history.undo.len();
                if previews {
                    s.begin_interaction("Format").unwrap();
                    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
                    let format = json!({"ids": [id], "leftIndent": 40, "listLevel": 3, "warichuLines": 4, "kerning": 50});
                    s.preview("text.setFormat", &format).unwrap();
                    assert_ne!(s.doc().unwrap().doc, before, "{case}: the preview shows");
                }
                edit(&mut s);
                if previews {
                    assert_eq!(s.dialog_preview_suspended(), *types, "{case}: the dialog waits for typing alone");
                }
                if s.in_interaction() {
                    s.keep_typing().unwrap();
                }
                assert!(!s.dialog_preview_suspended(), "{case}");
                let edited = s.doc().unwrap().doc.clone();
                assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{case}: the edit is one step");
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(s.doc().unwrap().doc, before, "{case}: Undo takes back the edit alone");
                edited
            };
            assert_eq!(run(true), run(false), "{case}");
        }
    }
}

/// Keys and typed or IME text that leave the text as it is, as the keys that move the caret do, leave a dialog's
/// preview on show.
#[test]
fn input_that_edits_no_text_leaves_a_dialog_preview_on_show() {
    let (mut s, _) = session(true);
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "One\nTwo", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [id], "list": "bullet"})).unwrap();
    s.select_tool("type", view()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 4, "caret": 4}));
    s.begin_interaction("Format").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("text.setFormat", &json!({"ids": [id], "leftIndent": 40, "listLevel": 3})).unwrap();
    let shown = s.doc().unwrap().doc.clone();

    for key in [ToolKey::Left, ToolKey::Up, ToolKey::End] {
        s.tool_key(key, Mods { shift: true, ..Mods::default() }, view()).unwrap();
    }
    for (key, caret) in [(ToolKey::Backspace, 0), (ToolKey::Delete, 7)] {
        s.set_tool_option("textSelection", &json!({"editing": id, "anchor": caret, "caret": caret}));
        s.tool_key(key, Mods::default(), view()).unwrap();
    }
    s.tool_preedit("", None, view()).unwrap();
    s.tool_ime_delete_surrounding(0, 1, vectorcraft_tools::SurroundingUnit::Chars, view()).unwrap();
    s.tool_text("", view()).unwrap();
    // Without the preview the paragraph is at the first list level already.
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 4, "caret": 4}));
    s.tool_key(ToolKey::Tab, Mods { shift: true, ..Mods::default() }, view()).unwrap();
    assert_eq!(s.doc().unwrap().doc, shown);
    assert!(s.doc().unwrap().interaction.as_ref().is_some_and(|it| it.dialog_preview));
    assert!(!s.dialog_preview_suspended());
}

/// Typed, pasted and IME text, Enter and Tab that put back the selected characters edit no text: the caret goes after
/// them, a dialog's preview stays on show and no undo step is made. The next input that changes the text is a step of
/// its own, made without the preview.
#[test]
fn input_that_retypes_the_selection_leaves_a_dialog_preview_on_show() {
    let inputs: [(&str, (usize, usize), TextEdit); 6] = [
        ("typed text", (0, 2), |s| drop(s.tool_typed_text("On", view()).unwrap())),
        ("plain pasted text", (0, 2), |s| drop(s.tool_text("On", view()).unwrap())),
        ("type pasted with its formatting", (0, 2), |s| {
            let id = NodeId(s.tool_options()["editing"].as_u64().unwrap());
            let d = &s.doc().unwrap().interaction.as_ref().unwrap().doc;
            let vectorcraft_doc::NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("type") };
            let copied = json!({"runs": [{"text": "On", "style": t.runs[0].style}]});
            s.set_tool_option("copy", &copied);
            s.tool_text("On", view()).unwrap();
        }),
        ("marked and then committed text", (0, 2), |s| {
            s.tool_preedit("On", None, view()).unwrap();
            assert!(s.tool_composing(), "the text is marked");
            s.tool_typed_text("On", view()).unwrap();
        }),
        ("Enter", (3, 4), |s| drop(s.tool_key(ToolKey::Enter, Mods::default(), view()).unwrap())),
        ("Tab", (5, 6), |s| drop(s.tool_key(ToolKey::Tab, Mods::default(), view()).unwrap())),
    ];
    for real_time in [true, false] {
        for (name, (start, end), input) in &inputs {
            let case = format!("{name}, real time {real_time}");
            let (mut s, _) = session(real_time);
            let text = json!({"x": 100, "y": 200, "text": "One\nT\two", "size": 12});
            let id = s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap();
            s.select_tool("type", view()).unwrap();
            s.set_tool_option("textSelection", &json!({"editing": id, "anchor": start, "caret": end}));
            let before = s.doc().unwrap().doc.clone();
            let steps = s.doc().unwrap().history.undo.len();
            s.begin_interaction("Format").unwrap();
            s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
            s.preview("text.setFormat", &json!({"ids": [id], "leftIndent": 40})).unwrap();
            let shown = s.doc().unwrap().doc.clone();
            assert_ne!(shown, before, "{case}: the preview shows");

            input(&mut s);
            assert_eq!(s.doc().unwrap().doc, shown, "{case}: the preview stays on show");
            assert!(s.doc().unwrap().interaction.as_ref().is_some_and(|it| it.dialog_preview), "{case}");
            assert!(!s.dialog_preview_suspended(), "{case}");
            let options = s.tool_options();
            assert_eq!((&options["caret"], &options["anchor"]), (&json!(end), &json!(end)), "{case}: the caret follows the characters");

            s.tool_text("x", view()).unwrap();
            assert!(s.dialog_preview_suspended(), "{case}: the next edit takes the preview off");
            s.keep_typing().unwrap();
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{case}: the edit is the only step");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before, "{case}: Undo takes back the edit alone");
        }
    }
}

/// Type reading "XYOne" in which an IME marks the selected "On" as it is, so that no typing has begun. The "XY" is an
/// undo step of its own.
fn unchanged_text_marked() -> (Session, u64) {
    let (mut s, _) = session(true);
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "One", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.select_tool("type", view()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
    s.tool_text("XY", view()).unwrap();
    s.keep_typing().unwrap();
    s.set_tool_option("select", &json!({"start": 2, "end": 4}));
    s.tool_preedit("On", None, view()).unwrap();
    assert!(s.tool_composing() && !s.in_interaction(), "the text is marked with no typing begun");
    (s, id)
}

/// Undo ends the marking of text an IME left unchanged, so the IME's commit goes in at the caret and replaces no
/// other characters.
#[test]
fn undo_ends_the_marking_of_unchanged_text() {
    let (mut s, id) = unchanged_text_marked();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(plain_text(&s, id), "One");
    assert!(!s.tool_composing());
    s.tool_typed_text("Q", view()).unwrap();
    assert_eq!(plain_text(&s, id), "QOne");
}

/// A batch that fails after its Undo step is rolled back, and the text an IME left unchanged is marked again, so the
/// IME's commit replaces it.
#[test]
fn a_failed_batch_with_undo_keeps_the_marking_of_unchanged_text() {
    let (mut s, id) = unchanged_text_marked();
    let steps = json!({"commands": [{"command": "edit.undo"}, {"command": "no.suchCommand"}]});
    s.execute("command.batch", &steps).unwrap_err();
    assert_eq!(plain_text(&s, id), "XYOne");
    assert!(s.tool_composing());
    s.tool_typed_text("ON", view()).unwrap();
    assert_eq!(plain_text(&s, id), "XYONe");
}

/// A command that changes the text ends the marking of text an IME left unchanged, and one that changes the formatting
/// alone keeps it.
#[test]
fn an_outside_edit_ends_the_marking_of_unchanged_text() {
    let (mut s, id) = unchanged_text_marked();
    s.execute("text.setFormat", &json!({"ids": [id], "leftIndent": 40})).unwrap();
    assert!(s.tool_composing());
    s.tool_typed_text("ON", view()).unwrap();
    assert_eq!(plain_text(&s, id), "XYONe", "the commit replaces the marked text");

    let (mut s, id) = unchanged_text_marked();
    s.execute("text.editRange", &json!({"id": id, "start": 0, "end": 2, "insert": ""})).unwrap();
    assert!(!s.tool_composing());
    s.tool_typed_text("Q", view()).unwrap();
    assert_eq!(plain_text(&s, id), "OneQ", "the commit replaces no other characters");
}

/// A caret the keys move while a dialog's preview or a panel's drag reflows a threaded story stays before the same
/// character when Cancel takes the preview off, also after another preview, and it moves to the frame that holds that
/// character then.
#[test]
fn a_caret_moved_during_a_preview_stays_at_its_character_after_cancel() {
    for (again, panel) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut s, a, b) = two_frame_story();
        edit_frame_at(&mut s, a, 2);
        if panel {
            // A panel's drag opens a plain interaction, which a key does not keep first.
            s.begin_interaction("Leading").unwrap();
        }
        preview_tight_leading(&mut s, a, b, 20);
        for _ in 0..6 {
            s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
        }
        assert!(s.in_interaction(), "panel {panel}: the keys leave the preview on show");
        assert_eq!(text_place(&s), (a, 8, 8), "again {again}, panel {panel}: the caret is before the third 'b' on show");
        if again {
            preview_tight_leading(&mut s, a, b, 30);
            assert_eq!(text_place(&s), (a, 8, 8), "panel {panel}: the next preview leaves the caret on show");
        }
        s.cancel_interaction().unwrap();
        assert_eq!(plain_text(&s, a), "Aaaa\n", "again {again}, panel {panel}");
        assert_eq!(text_place(&s), (b, 3, 3), "again {again}, panel {panel}: the caret is before the third 'b' in the second frame");
        s.tool_typed_text("X", view()).unwrap();
        s.keep_typing().unwrap();
        assert_eq!((plain_text(&s, a).as_str(), plain_text(&s, b).as_str()), ("Aaaa\n", "BbbXb\nCccc"), "again {again}, panel {panel}");
    }
}

/// The byte offsets of frame `frame`'s text whose fill is #ff0000.
fn red_bytes_in_frame(s: &Session, frame: u64) -> Vec<usize> {
    let vectorcraft_doc::NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(frame)).unwrap().kind else { panic!("text frame") };
    let mut at = 0;
    let mut red = Vec::new();
    for run in &text.runs {
        let end = at + run.text.len();
        if run.style.fill.color().is_some_and(|color| color.to_hex() == "#ff0000") {
            red.extend(at..end);
        }
        at = end;
    }
    red
}

#[test]
fn successive_dialog_previews_fill_the_same_selected_characters() {
    let (mut s, a, b) = dialog_fill_selection();
    s.begin_interaction("Format").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    for leading in [120, 150] {
        let batch = json!({"commands": [
            {"command": "paint.setFill", "params": {"color": "#ff0000"}},
            {"command": "text.setFormat", "params": {"ids": [a, b], "autoLeading": leading}},
        ]});
        s.preview("command.batch", &batch).unwrap();
        let (frame, start, end) = text_place(&s);
        assert_eq!(frame, b);
        assert!(start > 1);
        assert_eq!(end, start + 1);
        assert_eq!(red_bytes_in_frame(&s, b), [start as usize]);
    }
}

#[test]
fn outside_fill_uses_the_base_range_and_a_no_op_restores_the_shown_range() {
    let (mut s, a, b) = dialog_fill_selection();
    let fill = json!({"color": "#ff0000"});
    s.begin_interaction("Format").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview) = (true, true);
    let format = json!({"ids": [a, b], "autoLeading": 120});
    s.preview("text.setFormat", &format).unwrap();
    let shown_place = text_place(&s);
    assert!(shown_place.1 > 1);

    s.execute("paint.setFill", &fill).unwrap();
    assert_eq!(text_place(&s), (b, 1, 2));
    assert_eq!(red_bytes_in_frame(&s, b), [1]);

    s.preview("text.setFormat", &format).unwrap();
    let shown = s.doc().unwrap().doc.clone();
    s.execute("paint.setFill", &fill).unwrap();
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &shown));
    assert_eq!(text_place(&s), shown_place);
    assert_eq!(red_bytes_in_frame(&s, b), [shown_place.1 as usize]);
}

#[test]
fn a_dialog_base_move_leaves_ranges_that_do_not_fit_the_editing_frame() {
    for (anchor, caret) in [(8, 8), (8, 2)] {
        let (mut s, a, b) = two_frame_story();
        edit_frame_at(&mut s, a, 2);
        preview_tight_leading(&mut s, a, b, 20);
        s.set_tool_option("select", &json!({"start": anchor, "end": caret}));
        let shown_place = text_place(&s);
        assert_eq!(shown_place, (a, anchor, caret));

        s.move_dialog_text_place_to_base();
        assert_eq!(text_place(&s), shown_place);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(a)]);
    }
}

#[test]
fn an_outside_text_edit_drops_the_tracked_story_place() {
    let (mut s, a, b) = long_two_frame_story();
    s.execute("text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    let last = plain_text(&s, b);
    let end = last.len();
    let baseline = plain_text(&s, a) + &last;
    edit_frame_at(&mut s, b, 1);
    s.begin_interaction("Format").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview) = (true, true);
    let format = json!({"ids": [a, b], "autoLeading": 120});
    s.preview("text.setFormat", &format).unwrap();
    assert!(text_place(&s).2 > 1);
    assert!(s.has_preview_text_place());

    s.execute("text.editRange", &json!({"id": b, "start": end, "end": end, "insert": "Z"})).unwrap();
    assert_eq!(plain_text(&s, a) + &plain_text(&s, b), format!("{baseline}Z"));
    assert_eq!(text_place(&s), (b, 1, 1));

    s.preview("text.setFormat", &format).unwrap();
    let place = text_place(&s);
    assert!(place.2 > 1);
    assert!(s.has_preview_text_place());

    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": "X"})).unwrap();
    assert_eq!(plain_text(&s, a) + &plain_text(&s, b), format!("X{baseline}Z"));
    assert!(!s.has_preview_text_place());
    assert_eq!(text_place(&s), (b, 1, 1));
}

/// A caret placed before a dialog's preview and not moved is where it was after Cancel, even when the preview took its
/// character into another frame.
#[test]
fn a_caret_left_alone_during_a_dialog_preview_is_where_it_was_after_cancel() {
    for again in [false, true] {
        let (mut s, a, b) = two_frame_story();
        edit_frame_at(&mut s, b, 1);
        preview_tight_leading(&mut s, a, b, 20);
        if again {
            preview_tight_leading(&mut s, a, b, 30);
        }
        let shown = s.doc().unwrap().doc.clone();
        assert_text_edit_refused(s.tool_typed_text("X", view()));
        assert_eq!(s.doc().unwrap().doc, shown);
        s.cancel_interaction().unwrap();
        assert_eq!(text_place(&s), (b, 1, 1), "again {again}");
    }
}

#[test]
fn edits_are_refused_when_the_preview_moves_the_selection_to_another_frame() {
    let (mut s, a, b) = long_two_frame_story();
    let baseline = plain_text(&s, b);
    assert!(baseline.starts_with("Bbbb"));
    edit_frame_at(&mut s, b, 0);
    s.set_tool_option("select", &json!({"start": 0, "end": 2}));
    preview_tight_leading(&mut s, a, b, 20);
    let shown = s.doc().unwrap().doc.clone();
    assert_text_edit_refused(s.tool_typed_text("X", view()));
    assert_text_edit_refused(s.tool_key(ToolKey::Delete, Mods::default(), view()));
    assert_text_edit_refused(s.tool_key(ToolKey::Right, Mods { alt: true, ..Mods::default() }, view()));
    assert_eq!(s.doc().unwrap().doc, shown);
    assert_eq!(text_place(&s), (b, 0, 2));

    s.cancel_interaction().unwrap();
    assert_eq!(plain_text(&s, b), baseline);
    assert_eq!(text_place(&s), (b, 0, 2));
}

#[test]
fn committing_a_dialog_preview_moves_the_range_to_its_new_frame() {
    let (mut s, a, b) = long_two_frame_story();
    let selected = plain_text(&s, b)[..2].to_owned();
    let first = plain_text(&s, a);
    let mut expected = first.clone() + &plain_text(&s, b);
    expected.replace_range(first.len()..first.len() + selected.len(), "X");
    edit_frame_at(&mut s, b, 0);
    s.set_tool_option("select", &json!({"start": 0, "end": selected.len()}));
    preview_tight_leading(&mut s, a, b, 20);

    s.commit_interaction().unwrap();
    let (frame, anchor, caret) = text_place(&s);
    assert_eq!(frame, a);
    assert_eq!(&plain_text(&s, frame)[anchor as usize..caret as usize], selected.as_str());

    s.tool_typed_text("X", view()).unwrap();
    s.keep_typing().unwrap();
    assert_eq!(plain_text(&s, a) + &plain_text(&s, b), expected);
}

/// The caret follows its character within the second frame as another line flows into that frame.
#[test]
fn a_preview_moves_the_caret_within_its_frame() {
    let (mut s, a, b) = long_two_frame_story();
    s.execute("text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    let baseline = plain_text(&s, b);
    assert!(baseline.len() > 1);
    edit_frame_at(&mut s, b, 1);
    let selection = s.doc().unwrap().selection.clone();
    let owner = s.tool_ime_target(view());
    s.begin_interaction("Format").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    for leading in [120, 150] {
        s.preview("text.setFormat", &json!({"ids": [a, b], "autoLeading": leading})).unwrap();
        let shown = plain_text(&s, b);
        assert!(shown.starts_with("Bbbb"));
        let (frame, anchor, caret) = text_place(&s);
        assert_eq!(frame, b);
        assert_eq!(anchor, caret);
        assert_eq!(&shown[caret as usize..], &baseline[1..]);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(s.tool_ime_target(view()), owner);
    }
    s.cancel_interaction().unwrap();
    assert_eq!(plain_text(&s, b), baseline);
    assert_eq!(text_place(&s), (b, 1, 1));
}

/// A panel field's preview leaves the caret at its frame and offsets as another line flows into that frame, on show
/// and after OK.
#[test]
fn a_panel_preview_leaves_the_caret_at_its_offsets() {
    let (mut s, a, b) = long_two_frame_story();
    s.execute("text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    assert!(!plain_text(&s, b).starts_with("Bbbb"));
    edit_frame_at(&mut s, b, 1);
    s.begin_interaction("Leading").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview, it.field_preview) = (true, false, true);
    for leading in [120, 150] {
        s.preview("text.setFormat", &json!({"ids": [a, b], "autoLeading": leading})).unwrap();
        assert!(plain_text(&s, b).starts_with("Bbbb"), "leading {leading}: another line flows into the second frame");
        assert_eq!(text_place(&s), (b, 1, 1), "leading {leading}");
    }
    s.commit_interaction().unwrap();
    assert!(plain_text(&s, b).starts_with("Bbbb"));
    assert_eq!(text_place(&s), (b, 1, 1));
}

#[test]
fn a_tracking_step_during_a_dialog_preview_styles_the_baseline_selection() {
    let (mut s, a, b) = long_two_frame_story();
    s.execute("text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    edit_frame_at(&mut s, b, 1);
    s.set_tool_option("select", &json!({"start": 1, "end": 2}));
    s.begin_interaction("Format").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap();
    assert!(text_place(&s).1 > 1, "the selection moves within the second frame");

    s.tool_key(ToolKey::Right, Mods { alt: true, ..Mods::default() }, view()).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(b)).unwrap().kind else { panic!("not text") };
    assert_eq!(text_place(&s), (b, 1, 2));
    let mut tracking = t.runs.iter().flat_map(|run| run.text.chars().map(move |_| run.style.tracking));
    assert_eq!(tracking.next(), Some(0.0));
    assert_eq!(tracking.next(), Some(s.prefs.tracking_increment));
    assert!(tracking.all(|value| value == 0.0));
}

/// A type step refuses a selection that a dialog's preview splits between two frames, and leaves the document and the
/// Type tool's place as they were.
#[test]
fn a_tracking_step_refuses_a_selection_split_by_a_dialog_preview() {
    let (mut s, a, b) = two_frame_story();
    s.execute("text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    edit_frame_at(&mut s, a, 2);
    let tight = plain_text(&s, a);
    let end = tight.find('B').unwrap() + 2;
    s.set_tool_option("select", &json!({"start": 2, "end": end}));
    s.begin_interaction("Format").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap();
    let len = plain_text(&s, a).len();
    assert!(2 < len && len < end, "the preview splits the selection between the frames");
    let shown = s.doc().unwrap().doc.clone();
    let place = text_place(&s);
    assert_eq!(place, (a, 2, end as u64));

    assert_text_edit_refused(s.tool_key(ToolKey::Right, Mods { alt: true, ..Mods::default() }, view()));
    assert_eq!(s.doc().unwrap().doc, shown);
    assert_eq!(text_place(&s), place);
}

/// Delete and Backspace require the same character with and without the preview.
#[test]
fn deletion_keys_use_their_side_of_a_frame_break_without_the_preview() {
    for key in [ToolKey::Delete, ToolKey::Backspace] {
        let (mut s, a, b) = two_frame_story();
        edit_frame_at(&mut s, a, 2);
        preview_tight_leading(&mut s, a, b, 20);
        for _ in 0..3 {
            s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
        }
        assert_eq!(text_place(&s), (a, 5, 5));
        s.tool_key(key, Mods::default(), view()).unwrap();
        s.keep_typing().unwrap();
        let (first, second) = (plain_text(&s, a), plain_text(&s, b));
        if key == ToolKey::Delete {
            assert_eq!(second, "bbb\nCccc");
        } else {
            assert_eq!(first + &second, "AaaaBbbb\nCccc");
        }
    }

    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, b, 0);
    preview_tight_leading(&mut s, a, b, 20);
    let shown = s.doc().unwrap().doc.clone();
    assert_text_edit_refused(s.tool_key(ToolKey::Backspace, Mods::default(), view()));
    assert_eq!(s.doc().unwrap().doc, shown);

    for key in [ToolKey::Delete, ToolKey::Backspace] {
        let (mut s, a, b) = long_two_frame_story();
        let frame = if key == ToolKey::Delete { a } else { b };
        edit_frame_at(&mut s, frame, 1);
        preview_tight_leading(&mut s, a, b, 20);
        let at = if key == ToolKey::Delete { plain_text(&s, a).len() } else { 0 };
        s.set_tool_option("textSelection", &json!({"editing": frame, "anchor": at, "caret": at}));
        let shown = s.doc().unwrap().doc.clone();
        assert_text_edit_refused(s.tool_key(key, Mods::default(), view()));
        assert_eq!(s.doc().unwrap().doc, shown);
    }
}

#[test]
fn word_forward_delete_refuses_a_range_across_baseline_frames() {
    let (mut s, a, b) = two_frame_story();
    let before_newline = plain_text(&s, a).trim_end_matches('\n').len();
    edit_frame_at(&mut s, a, before_newline);
    preview_tight_leading(&mut s, a, b, 20);
    let shown = s.doc().unwrap().doc.clone();
    let place = text_place(&s);

    let mods = Mods { alt: true, ..Mods::default() };
    assert_text_edit_refused(s.tool_key(ToolKey::Delete, mods, view()));
    assert_eq!(s.doc().unwrap().doc, shown);
    assert_eq!(text_place(&s), place);
}

/// Text typed while a dialog's preview shows goes in before the character the keys moved the caret to on show.
#[test]
fn typing_after_a_caret_move_during_a_dialog_preview_goes_in_at_that_character() {
    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, a, 2);
    preview_tight_leading(&mut s, a, b, 20);
    for _ in 0..6 {
        s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
    }
    s.tool_typed_text("X", view()).unwrap();
    s.keep_typing().unwrap();
    assert!(!s.in_interaction());
    assert_eq!((plain_text(&s, a).as_str(), plain_text(&s, b).as_str()), ("Aaaa\n", "BbbXb\nCccc"));
    assert_eq!(text_place(&s), (b, 4, 4), "the caret follows the typed character");
}

/// Retyping a character the keys selected while a dialog's preview shows edits nothing: the preview stays, the caret
/// goes after that character on show, and Cancel keeps it there.
#[test]
fn retyping_a_character_selected_during_a_dialog_preview_keeps_the_caret_on_show() {
    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, a, 2);
    preview_tight_leading(&mut s, a, b, 20);
    for _ in 0..6 {
        s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
    }
    s.tool_key(ToolKey::Right, Mods { shift: true, ..Mods::default() }, view()).unwrap();
    s.tool_typed_text("b", view()).unwrap();
    assert!(s.doc().unwrap().interaction.as_ref().is_some_and(|it| it.dialog_preview), "the preview stays");
    assert!(plain_text(&s, a).starts_with("Aaaa\nBbbb"), "the preview stays on show");
    assert_eq!(text_place(&s), (a, 9, 9), "the caret is after the retyped character on show");
    s.cancel_interaction().unwrap();
    assert_eq!(text_place(&s), (b, 4, 4));
}

#[test]
fn retyping_the_last_character_during_a_dialog_preview_keeps_the_visible_frame() {
    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, a, 2);
    s.begin_interaction("Format").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("text.setRangeStyle", &json!({"id": a, "story": true, "size": 4})).unwrap();
    assert!(plain_text(&s, b).is_empty());
    let end = plain_text(&s, a).len();
    let shown = s.doc().unwrap().doc.clone();
    s.set_tool_option("select", &json!({"start": end - 1, "end": end}));

    s.tool_typed_text("c", view()).unwrap();

    assert_eq!(s.doc().unwrap().doc, shown);
    assert_eq!(text_place(&s), (a, end as u64, end as u64));
}

/// IME input that would move to another frame is refused. Typing the selected character leaves the preview open.
#[test]
fn an_ime_commit_of_marked_text_during_a_dialog_preview_adds_no_characters() {
    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, a, 2);
    preview_tight_leading(&mut s, a, b, 20);
    let shown = s.doc().unwrap().doc.clone();
    for _ in 0..6 {
        s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
    }
    s.tool_key(ToolKey::Right, Mods { shift: true, ..Mods::default() }, view()).unwrap();
    let place = text_place(&s);
    let selection = s.doc().unwrap().selection.clone();
    let owner = s.tool_ime_target(view());
    assert_text_edit_refused(s.tool_preedit("b", None, view()));
    assert_text_edit_refused(s.tool_ime_delete_surrounding(1, 0, SurroundingUnit::Chars, view()));
    assert!(!s.tool_composing());
    assert_eq!(text_place(&s), place);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(s.tool_ime_target(view()), owner);
    assert_eq!(s.doc().unwrap().doc, shown);
    s.tool_typed_text("b", view()).unwrap();
    assert!(!s.tool_composing());
    assert_eq!(s.doc().unwrap().doc, shown, "the commit leaves the text as it is, with the preview on show");
    assert_eq!(text_place(&s), (a, 9, 9), "the caret is after the committed character on show");
    s.cancel_interaction().unwrap();
    assert_eq!((plain_text(&s, a).as_str(), plain_text(&s, b).as_str()), ("Aaaa\n", "Bbbb\nCccc"));
    assert_eq!(text_place(&s), (b, 4, 4));
}

fn assert_text_edit_refused(result: Result<Vec<UiRequest>>) {
    let error = result.unwrap_err();
    assert!(matches!(error, EngineError::Other(ref message) if message == crate::tooling::TEXT_EDIT_OUTSIDE_ONE_FRAME), "{error}");
}

#[test]
fn an_ime_surrounding_deletion_must_fit_the_editing_frame_without_the_preview() {
    for unit in [SurroundingUnit::Chars, SurroundingUnit::Bytes] {
        for marked in [false, true] {
            let (mut s, a, b) = two_frame_story();
            edit_frame_at(&mut s, a, 3);
            preview_tight_leading(&mut s, a, b, 20);
            s.tool_key(ToolKey::Right, Mods { shift: true, ..Mods::default() }, view()).unwrap();
            if marked {
                s.tool_preedit("a", None, view()).unwrap();
                assert!(s.tool_composing());
            }
            let shown = s.doc().unwrap().doc.clone();
            let place = text_place(&s);

            // The request after the selection or mark covers the newline and the B in the next frame.
            assert_text_edit_refused(s.tool_ime_delete_surrounding(0, 2, unit, view()));
            assert_eq!(s.doc().unwrap().doc, shown);
            assert_eq!(text_place(&s), place);
            assert_eq!(s.tool_composing(), marked);

            s.tool_ime_delete_surrounding(1, 0, unit, view()).unwrap();
            if marked {
                s.tool_typed_text("a", view()).unwrap();
            }
            s.keep_typing().unwrap();
            assert_eq!(plain_text(&s, a) + &plain_text(&s, b), "Aaa\nBbbb\nCccc");
        }

        let (mut s, a, b) = long_two_frame_story();
        s.execute("text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap();
        let baseline_end = plain_text(&s, a).len();
        edit_frame_at(&mut s, a, 0);
        s.begin_interaction("Format").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
        s.preview("text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap();
        let end = plain_text(&s, a).len();
        assert!(end > 0 && end < baseline_end);
        s.set_tool_option("select", &json!({"start": end, "end": end}));
        let shown = s.doc().unwrap().doc.clone();

        // The visible frame has no text after the caret, but the baseline frame does.
        assert_text_edit_refused(s.tool_ime_delete_surrounding(0, 1, unit, view()));
        assert_eq!(s.doc().unwrap().doc, shown);
        assert_eq!(text_place(&s), (a, end as u64, end as u64));
    }
}

/// Clearing an idle IME leaves a caret that would otherwise need to move to another frame.
#[test]
fn clearing_an_idle_ime_during_a_preview_does_not_refuse_input() {
    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, a, 2);
    preview_tight_leading(&mut s, a, b, 20);
    for _ in 0..6 {
        s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
    }
    let place = text_place(&s);
    let owner = s.tool_ime_target(view());
    assert!(s.tool_preedit("", None, view()).unwrap().is_empty());
    assert_eq!(text_place(&s), place);
    assert_eq!(s.tool_ime_target(view()), owner);
}

/// A preedit can replace text at its remapped place within the same frame.
#[test]
fn an_ime_preedit_can_remap_offsets_within_its_frame() {
    let (mut s, a, b) = long_two_frame_story();
    s.execute("text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    let baseline = plain_text(&s, b);
    let selected = &baseline[1..2];
    edit_frame_at(&mut s, b, 1);
    s.set_tool_option("select", &json!({"start": 1, "end": 2}));
    let owner = s.tool_ime_target(view());
    s.begin_interaction("Format").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap();
    let place = text_place(&s);
    assert!(place.1 > 1, "the preview moved the selection within the second frame");
    let shown = s.doc().unwrap().doc.clone();
    s.tool_preedit(selected, None, view()).unwrap();
    assert!(s.tool_composing());
    assert_eq!(s.tool_ime_target(view()), owner);
    assert_eq!(s.doc().unwrap().doc, shown);
    let marked = &s.tool_options()["markedRange"];
    assert_eq!(marked, &json!({"start": place.1, "end": place.2}));
    assert_eq!(text_place(&s), (b, place.2, place.2));
    s.tool_typed_text(selected, view()).unwrap();
    assert_eq!(s.doc().unwrap().doc, shown);
    assert_eq!(text_place(&s), (b, place.2, place.2));
}

/// A caret the keys move away and back during a dialog's preview is measured where it is on show: in a frame whose
/// characters the preview changed, the same byte names another character than before the preview.
#[test]
fn a_caret_moved_away_and_back_during_a_dialog_preview_keeps_the_character_on_show() {
    let (mut s, a, b) = long_two_frame_story();
    edit_frame_at(&mut s, b, 1);
    preview_tight_leading(&mut s, a, b, 20);
    let on_show = plain_text(&s, b);
    assert!(on_show.len() > 2 && !on_show.starts_with("Bbbb"), "the second frame starts with a later line on show: {on_show:?}");
    s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
    s.tool_key(ToolKey::Left, Mods::default(), view()).unwrap();
    assert_eq!(text_place(&s), (b, 1, 1));
    let line_after = |s: &Session| {
        let (frame, _, caret) = text_place(s);
        plain_text(s, frame)[caret as usize..].lines().next().unwrap_or_default().to_string()
    };
    let shown_line = line_after(&s);
    s.cancel_interaction().unwrap();
    assert_eq!(line_after(&s), shown_line, "the caret is before the same characters");
}

/// A backward range whose caret is at the end of one frame and whose characters are all in the next frame without the
/// preview goes to that frame: typing replaces it.
#[test]
fn typing_over_a_range_that_starts_at_a_frame_break_replaces_it() {
    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, a, 5);
    preview_tight_leading(&mut s, a, b, 20);
    for _ in 0..3 {
        s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
    }
    for _ in 0..3 {
        s.tool_key(ToolKey::Left, Mods { shift: true, ..Mods::default() }, view()).unwrap();
    }
    assert_eq!(text_place(&s), (a, 8, 5));
    s.tool_typed_text("X", view()).unwrap();
    s.keep_typing().unwrap();
    assert_eq!((plain_text(&s, a).as_str(), plain_text(&s, b).as_str()), ("Aaaa\n", "Xb\nCccc"));
}

/// A range that a preview's reflow leaves across two frames keeps the caret at its character, and the anchor goes to
/// the nearest end of the caret's frame.
#[test]
fn a_range_across_frames_after_a_dialog_preview_keeps_its_caret() {
    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, a, 2);
    preview_tight_leading(&mut s, a, b, 20);
    for _ in 0..6 {
        s.tool_key(ToolKey::Right, Mods { shift: true, ..Mods::default() }, view()).unwrap();
    }
    assert_eq!(text_place(&s), (a, 2, 8));
    s.cancel_interaction().unwrap();
    assert_eq!(text_place(&s), (b, 0, 3));
}

/// Typing over a range that is in one frame on show and in two without the preview edits nothing: the preview stays on
/// show, the range stays selected, and the engine returns the reason.
#[test]
fn typing_over_a_range_the_preview_joined_into_one_frame_is_refused() {
    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, a, 2);
    preview_tight_leading(&mut s, a, b, 20);
    let shown = s.doc().unwrap().doc.clone();
    for _ in 0..6 {
        s.tool_key(ToolKey::Right, Mods { shift: true, ..Mods::default() }, view()).unwrap();
    }
    assert_text_edit_refused(s.tool_typed_text("X", view()));
    assert_text_edit_refused(s.tool_key(ToolKey::Right, Mods { alt: true, ..Mods::default() }, view()));
    assert_eq!(s.doc().unwrap().doc, shown, "the text is as it was on show");
    assert!(s.doc().unwrap().interaction.as_ref().is_some_and(|it| it.dialog_preview), "the preview stays");
    assert_eq!(text_place(&s), (a, 2, 8), "the range stays selected");

    // Cmd+Enter edits no text: it ends the edit.
    let cmd = Mods { cmd: true, ..Mods::default() };
    s.tool_key(ToolKey::Enter, cmd, view()).unwrap();
    assert_eq!(s.tool_options()["editing"], json!(null), "the edit ends");
}

/// A caret the keys moved on show to a character that is in a locked frame without the preview stays in the frame it
/// edits after Cancel, and an edit there is refused while the preview shows.
#[test]
fn a_caret_moved_during_a_dialog_preview_does_not_go_into_a_locked_frame() {
    let (mut s, a, b) = two_frame_story();
    s.execute("object.lock", &json!({"ids": [b]})).unwrap();
    edit_frame_at(&mut s, a, 2);
    preview_tight_leading(&mut s, a, b, 20);
    for _ in 0..3 {
        s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
    }
    let shown = s.doc().unwrap().doc.clone();
    assert_text_edit_refused(s.tool_key(ToolKey::Delete, Mods::default(), view()));
    assert_eq!(s.doc().unwrap().doc, shown);

    for _ in 0..3 {
        s.tool_key(ToolKey::Right, Mods::default(), view()).unwrap();
    }
    assert_text_edit_refused(s.tool_typed_text("X", view()));
    assert!(plain_text(&s, a).starts_with("Aaaa\nBbbb"), "the preview stays on show");
    s.cancel_interaction().unwrap();
    assert_eq!((plain_text(&s, a).as_str(), plain_text(&s, b).as_str()), ("Aaaa\n", "Bbbb\nCccc"));
    assert_eq!(text_place(&s), (a, 5, 5), "the caret stays in the frame it edits, at its end");
}

/// A headless Place release after a failed dialog preview keeps the placement as its own undo step.
#[test]
fn a_place_release_after_a_failed_dialog_preview_has_its_own_undo_step() {
    let (mut s, _, _) = two_squares(true);
    let original = s.doc().unwrap().doc.clone();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20"/></svg>"#;
    let file = json!({"name": "square.svg", "dataBase64": vectorcraft_format::base64_encode(svg)});
    assert_eq!(s.execute("file.place.queue", &json!({"files": [file]})).unwrap()["count"], 1);
    s.begin_interaction("Fill Color").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    assert!(s.preview("paint.setFill", &json!({"color": true})).is_err());

    pointer(&mut s, PointerKind::Down, 200.0, 200.0);
    assert!(!s.in_interaction());
    assert!(s.dialog_preview_suspended());
    pointer(&mut s, PointerKind::Up, 200.0, 200.0);
    assert!(!s.dialog_preview_suspended());
    assert_ne!(s.doc().unwrap().doc, original);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, original);
}

/// A canvas Place sent to the frontend after a failed dialog preview records its own undo step.
#[test]
fn a_frontend_place_after_a_failed_dialog_preview_has_its_own_undo_step() {
    let (mut s, _, _) = two_squares(true);
    s.place_cursor_requests = true;
    let original = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20"/></svg>"#;
    let file = json!({"name": "square.svg", "dataBase64": vectorcraft_format::base64_encode(svg)});
    assert_eq!(s.execute("file.place.queue", &json!({"files": [file]})).unwrap()["count"], 1);
    s.begin_interaction("Fill Color").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    assert!(s.preview("paint.setFill", &json!({"color": true})).is_err());

    pointer(&mut s, PointerKind::Down, 200.0, 200.0);
    let requests = s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0), view()).unwrap();
    let [UiRequest::Place(params), UiRequest::SwitchTool(_)] = requests.as_slice() else { panic!("{requests:?}") };
    let mut params = params.clone();
    for key in [vectorcraft_tools::place::SOURCE_INDEX, vectorcraft_tools::place::CLICK, vectorcraft_tools::place::FORMAT] {
        params.as_object_mut().unwrap().remove(key);
    }
    s.execute("file.place", &params).unwrap();
    assert_ne!(s.doc().unwrap().doc, original);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, original);
}

/// A dialog preview that opened after the press is canceled when the release hands the place cursor's file to the
/// frontend, so the frontend's `file.place` records its own undo step.
#[test]
fn a_frontend_place_release_cancels_a_preview_opened_after_the_press() {
    let (mut s, _, _) = two_squares(true);
    s.place_cursor_requests = true;
    let original = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20"/></svg>"#;
    let file = json!({"name": "square.svg", "dataBase64": vectorcraft_format::base64_encode(svg)});
    assert_eq!(s.execute("file.place.queue", &json!({"files": [file]})).unwrap()["count"], 1);

    pointer(&mut s, PointerKind::Down, 200.0, 200.0);
    s.begin_interaction("Fill Color").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("paint.setFill", &json!({"color": "#00a000"})).unwrap();
    let requests = s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0), view()).unwrap();
    assert!(!s.in_interaction(), "the release canceled the preview");
    assert_eq!(s.doc().unwrap().doc, original);
    let Some(UiRequest::Place(params)) = requests.first() else { panic!("{requests:?}") };
    let mut params = params.clone();
    for key in [vectorcraft_tools::place::SOURCE_INDEX, vectorcraft_tools::place::CLICK, vectorcraft_tools::place::FORMAT] {
        params.as_object_mut().unwrap().remove(key);
    }
    s.execute("file.place", &params).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, original);
}

/// A move run from outside a drag that canceled a failed dialog preview records its own undo step
/// and stays when the drag is canceled.
#[test]
fn an_outside_edit_survives_canceling_a_drag_after_a_failed_dialog_preview() {
    let (mut s, target, other) = two_squares(true);
    s.select_tool("selection", view()).unwrap();
    let original = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Fill Color").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    assert!(s.preview("paint.setFill", &json!({"color": true})).is_err());

    pointer(&mut s, PointerKind::Down, 120.0, 120.0);
    pointer(&mut s, PointerKind::Drag, 155.0, 120.0);
    assert_ne!(s.doc().unwrap().doc.node(target), original.node(target));
    s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
    s.cancel_interaction().unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.doc.node(target), original.node(target));
    assert_ne!(st.doc.node(other), original.node(other));
    assert_eq!(st.history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, original);
}

/// A dialog's preview whose edits cancel out, with a copy made inside it, replays on a saved document so that undoing the
/// outside edit that rebased the preview leaves the replayed document saved, as it leaves the live one.
#[test]
fn a_rebased_dialog_preview_that_cancels_out_replays_with_the_saved_document() {
    let dir = vectorcraft_testkit::TempDir::new("rebased-preview-saved");
    let (mut s, target, other) = two_squares(true);
    let path = dir.join("saved.vectorcraft").to_string_lossy().into_owned();
    s.execute("file.saveAs", &json!({"path": path})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    assert!(!replayed.doc().unwrap().is_dirty(), "the replay saves the document");
    let start = s.journal.len();
    s.begin_interaction("Transform").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    let batch = json!({"commands": [
        {"command": "object.move", "params": {"ids": [target.0], "dx": 10, "dy": 0}},
        {"command": "object.move", "params": {"ids": [target.0], "dx": -10, "dy": 0}}
    ]});
    s.preview("command.batch", &batch).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
    s.cancel_interaction().unwrap();
    assert!(s.journal.since(start).iter().any(|(_, p)| p.get("discardedPreview").is_some()), "the copy is journaled");
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    s.execute("edit.undo", &json!({})).unwrap();
    replayed.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.doc().unwrap().is_dirty(), "the undo returns the live document to the saved one");
    assert!(!replayed.doc().unwrap().is_dirty(), "the undo returns the replayed document to the saved one");
}

/// A Save As during a dialog's preview that changes only the selection, stamping the dates the document already has,
/// runs as a step of its own and leaves the document saved after Deselect from outside the dialog and a cancel, in the
/// live session and in a replay.
#[test]
fn a_rebased_dialog_previews_save_with_the_same_dates_replays_as_saved() {
    let dir = vectorcraft_testkit::TempDir::new("rebased-preview-same-dates");
    let (mut s, _, other) = two_squares(true);
    let first = dir.join("first.vectorcraft").to_string_lossy().into_owned();
    s.execute("file.saveAs", &json!({"path": first, "modified": 2_000_000_100})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();
    s.begin_interaction("Transform").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview) = (true, true);
    s.preview("select.set", &json!({"ids": [other.0]})).unwrap();
    let second = dir.join("second.vectorcraft").to_string_lossy().into_owned();
    s.execute("file.saveAs", &json!({"path": second, "modified": 2_000_000_100})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    assert!(s.journal.since(start).iter().any(|(id, _)| id == "file.saveAs"), "the save is journaled as a step of its own");
    assert!(!s.doc().unwrap().is_dirty(), "the live document stays saved");
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    assert!(!replayed.doc().unwrap().is_dirty(), "the replayed document stays saved");
}

/// `prefs.import` is refused as a dialog's preview, which takes back the preview before it as any failed preview does,
/// so a copy made inside the dialog and an edit from outside it leave a journal that replays.
#[test]
fn a_dialog_refuses_prefs_import_as_its_preview() {
    let (mut s, target, other) = two_squares(true);
    let base = s.doc().unwrap().doc.clone();
    s.begin_interaction("Preferences").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("object.transform", &json!({"ids": [target.0], "matrix": [1, 0, 0, 1, 30, 15]})).unwrap();
    let file = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"uiAccent": "green"}}).to_string();
    let e = s.preview("prefs.import", &json!({"data": file})).unwrap_err().to_string();
    assert!(e.contains("`prefs.import` runs on its own, not as a preview"), "{e}");
    assert_eq!(s.doc().unwrap().doc, base, "the refusal takes back the earlier preview");
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
    s.cancel_interaction().unwrap();
    let mut replayed = Session::new();
    for (id, p) in s.journal.iter() {
        replayed.replay(id, p).unwrap_or_else(|e| panic!("{id} replays: {e}"));
    }
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
}

/// Canceling an undo group of another document from outside a dialog's preview leaves the preview on show. The copy made
/// inside it stays in the journal, so a replay copies what the live copy copied.
#[test]
fn canceling_another_documents_undo_group_keeps_a_dialog_previews_copy() {
    let (mut s, _, other) = two_squares(true);
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 30, "height": 30})).unwrap();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 10, "dy": 5})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.begin_interaction("Transform").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("select.set", &json!({"ids": [other.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let copied = s.execute("clipboard.exportSvg", &json!({})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [other], "the preview is on show");
    s.cancel_interaction().unwrap();
    assert!(s.journal.since(start).iter().any(|(_, p)| p["discard"] == true), "the copy is journaled");
    replay_from(&s, start, &mut replayed);
    assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
    assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).ok(), Some(copied), "the replay copies the preview");
}

/// Every object of the first layer but `other`, as the document has it.
fn others(s: &Session, other: NodeId) -> Vec<vectorcraft_doc::Node> {
    let d = &s.doc().unwrap().doc;
    d.layers[0].children().map_or_else(Vec::new, |c| c.iter().filter(|n| n.id != other).map(|n| (**n).clone()).collect())
}

/// A press at the first point of `pts`, drags to the others and a release at the last, with
/// `mid` run after the first drag.
fn drag_with(s: &mut Session, pts: &[(f64, f64)], mid: impl FnOnce(&mut Session)) {
    let (&(x0, y0), rest) = pts.split_first().expect("a press");
    pointer(s, PointerKind::Down, x0, y0);
    let mut mid = Some(mid);
    for &(x, y) in rest {
        pointer(s, PointerKind::Drag, x, y);
        if let Some(f) = mid.take() {
            f(s);
        }
    }
    let &(x, y) = pts.last().expect("a release");
    pointer(s, PointerKind::Up, x, y);
}

/// Is `id` filled red?
fn red(s: &Session, id: NodeId) -> bool {
    s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.fill_paint().color()).is_some_and(|c| c.to_hex() == "#ff0000")
}

/// The Selection tool's move, the Scale and Rotate tools and the Pen, each with a command that
/// fills another object red during the drag: the release keeps both, as two undo steps, and Undo
/// takes back the drag first.
#[test]
fn the_move_scale_rotate_and_pen_drags_keep_a_command_run_during_them() {
    let drags: [(&str, &[(f64, f64)]); 4] = [
        ("selection", &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)]),
        ("scale", &[(150.0, 150.0), (170.0, 170.0), (190.0, 190.0)]),
        ("rotate", &[(160.0, 120.0), (150.0, 150.0), (120.0, 160.0)]),
        ("pen", &[(300.0, 300.0), (320.0, 300.0), (350.0, 320.0)]),
    ];
    for (tool, pts) in drags {
        for real_time in [true, false] {
            let at = format!("{tool}, real time {real_time}");
            let (mut s, _, other) = two_squares(real_time);
            if tool == "pen" {
                s.execute("select.none", &json!({})).unwrap();
            }
            s.select_tool(tool, view()).unwrap();
            let (before, steps) = (others(&s, other), s.doc().unwrap().history.undo.len());
            drag_with(&mut s, pts, |s| {
                s.execute("paint.setFill", &json!({"ids": [other.0], "color": "#ff0000"})).unwrap();
            });
            assert!(!s.in_interaction(), "{at}");
            assert!(red(&s, other), "{at}: the release keeps the command's edit");
            assert_ne!(others(&s, other), before, "{at}: the release keeps the drag's edit");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "{at}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(others(&s, other), before, "{at}: Undo takes back the drag");
            assert!(red(&s, other), "{at}: and leaves the command's edit");
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(!red(&s, other), "{at}: the next Undo takes back the command's edit");
        }
    }
}

/// A command that changes the object being moved: the move applies to the changed object.
#[test]
fn a_move_drag_moves_the_object_as_a_command_during_it_changed_it() {
    for real_time in [true, false] {
        let (mut s, target, _) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let fill = |s: &Session| s.doc().unwrap().doc.node(target).unwrap().appearance.fill_paint().color().map(|c| c.to_hex());
        let was = fill(&s);
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("paint.setFill", &json!({"ids": [target.0], "color": "#ff0000"})).unwrap();
        });
        let moved = s.doc().unwrap().doc.bounds_of(&[target], false);
        assert_eq!(moved, Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "real time {real_time}");
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "real time {real_time}");
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "real time {real_time}: the fill is a step of its own");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(fill(&s), was, "real time {real_time}");
    }
}

/// A command that deletes the object being moved: the drag goes on and ends without an edit of
/// its own, on release and on Escape, and the deletion stays.
#[test]
fn a_move_drag_of_an_object_a_command_deleted_ends_without_an_edit() {
    for (real_time, escape) in [(true, false), (false, false), (true, true), (false, true)] {
        let at = format!("real time {real_time}, Escape {escape}");
        let (mut s, target, other) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
        s.execute("edit.clear", &json!({"ids": [target.0]})).unwrap();
        assert!(s.doc().unwrap().doc.node(target).is_none(), "{at}");
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        if escape {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        }
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert!(!s.in_interaction(), "{at}");
        assert!(s.doc().unwrap().doc.node(target).is_none(), "{at}: the deletion stays");
        assert_eq!(others(&s, other), [], "{at}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{at}: only the deletion is a step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "{at}");
    }
}

/// A command that hides or locks the object being moved: the object stays where it was and
/// unselected, and the drag ends without an edit of its own.
#[test]
fn a_move_drag_of_an_object_a_command_hid_or_locked_leaves_it_alone() {
    for command in ["object.hide", "object.lock"] {
        for real_time in [true, false] {
            let at = format!("{command}, real time {real_time}");
            let (mut s, target, _) = two_squares(real_time);
            s.select_tool("selection", view()).unwrap();
            let steps = s.doc().unwrap().history.undo.len();
            drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
                s.execute(command, &json!({"ids": [target.0]})).unwrap();
            });
            assert!(!s.in_interaction(), "{at}");
            assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "{at}: not moved");
            assert!(!s.doc().unwrap().selection.objects.contains(&target), "{at}: not selected");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{at}: only the command is a step");
        }
    }
}

/// The commands that end a drag first still do: Undo during a drag keeps the drag as a step and
/// takes it back, and `command.batch` and `swatch.renameGroup` keep it as a step before their own.
#[test]
fn undo_and_a_batch_during_a_drag_still_keep_the_drag_first() {
    for real_time in [true, false] {
        let (mut s, target, other) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!s.in_interaction(), "real time {real_time}");
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "real time {real_time}");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "real time {real_time}");
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);

        let (mut s, target, other2) = two_squares(real_time);
        assert_eq!(other, other2);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        s.execute("command.batch", &json!({"commands": [{"command": "object.hide", "params": {"ids": [other.0]}}]})).unwrap();
        assert!(!s.in_interaction(), "real time {real_time}: the batch keeps the drag first");
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(visible(&s, other), "real time {real_time}: Undo takes back the batch first");
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "real time {real_time}");

        // A color group renamed during the drag keeps the drag as a step before the rename.
        let (mut s, target, _) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        s.execute("swatch.renameGroup", &json!({"group": "Brights", "name": "Vivid"})).unwrap();
        assert!(!s.in_interaction(), "real time {real_time}: the rename keeps the drag first");
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "real time {real_time}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.swatch_groups.iter().any(|g| g.name == "Brights"), "real time {real_time}: Undo takes back the rename");
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[target], false), Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "real time {real_time}");
    }
}

/// A copy made with `object.transform` during an Alt-drag runs inside the drag, with Real-time
/// Drawing on and off: the release records one step that holds both.
#[test]
fn a_copy_during_an_alt_drag_is_part_of_the_drag() {
    for real_time in [true, false] {
        let (mut s, target, _) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        let alt = Mods { alt: true, ..Mods::default() };
        for (kind, x, y) in [(PointerKind::Down, 120.0, 120.0), (PointerKind::Drag, 170.0, 150.0)] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(alt), view()).unwrap();
        }
        s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 60], "copy": true, "ids": [target.0]})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 170.0, 150.0).with_mods(alt), view()).unwrap();
        assert!(!s.in_interaction(), "real time {real_time}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "real time {real_time}: one step for the drag and the copy");

        // With Alt let go during the drag, the drag moves again, and the copy is a step of its own.
        let (mut s, target, _) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0).with_mods(alt), view()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 140.0).with_mods(alt), view()).unwrap();
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 60], "copy": true, "ids": [target.0]})).unwrap();
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "real time {real_time}: the copy and the move");
    }
}

/// A command that changes only the current layer during a drag keeps its change through Escape.
#[test]
fn escape_keeps_a_current_layer_set_during_a_drag() {
    for real_time in [true, false] {
        let (mut s, _) = session(real_time);
        let first = s.doc().unwrap().active_layer;
        let second = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
        let first = first.expect("a current layer");
        s.execute("layer.setCurrent", &json!({"id": first.0})).unwrap();
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        s.execute("layer.setCurrent", &json!({"id": second.0})).unwrap();
        s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        pointer(&mut s, PointerKind::Up, 150.0, 150.0);
        assert_eq!(s.doc().unwrap().active_layer, Some(second), "real time {real_time}");
    }
}

/// With Real-time Drawing on, the drag's preview is on show again right after the command.
#[test]
fn the_drag_preview_shows_again_after_the_command() {
    let (mut s, other) = session(true);
    pointer(&mut s, PointerKind::Down, 100.0, 100.0);
    pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
    assert_eq!(objects(&s), 2, "the preview draws the rectangle");
    s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
    assert_eq!(objects(&s), 2, "the preview is on show after the command");
    s.execute("object.showAll", &json!({})).unwrap();
    assert_eq!(objects(&s), 2, "and after a second one");
    assert!(visible(&s, other));
    assert!(s.in_interaction());
    pointer(&mut s, PointerKind::Up, 150.0, 150.0);
    assert_eq!(objects(&s), 2);
    assert!(visible(&s, other));
}

/// A command that changes the selection during a move drag (Select All, Deselect, a duplicate)
/// leaves the drag moving the object it began with.
#[test]
fn a_selection_made_during_a_move_drag_leaves_the_drag_moving_its_object() {
    for command in ["select.all", "select.none", "edit.duplicate"] {
        for real_time in [true, false] {
            let at = format!("{command}, real time {real_time}");
            let (mut s, target, other) = two_squares(real_time);
            s.select_tool("selection", view()).unwrap();
            drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
                s.execute(command, &json!({})).unwrap();
            });
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.bounds_of(&[target], false), Some(Rect::new(150.0, 130.0, 190.0, 170.0)), "{at}: the drag moves its object");
            assert_eq!(d.bounds_of(&[other], false), Some(Rect::new(10.0, 10.0, 30.0, 30.0)), "{at}: and nothing else");
            if command == "edit.duplicate" {
                let copies = others(&s, other).into_iter().filter(|n| n.id != target).map(|n| n.id).collect::<Vec<_>>();
                assert_eq!(copies.len(), 1, "{at}");
                assert_eq!(d.bounds_of(&copies, false), Some(Rect::new(100.0, 100.0, 140.0, 140.0)), "{at}: the copy stays where it was made");
            }
        }
    }
}

/// A command that selects another object during a move drag: the drag's object stays selected,
/// and the fill and stroke proxies keep showing its paints.
#[test]
fn a_selection_made_during_a_move_drag_leaves_the_paints_of_the_drag_object() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, target, other) = two_squares(real_time);
        s.execute("paint.setFill", &json!({"ids": [target.0], "color": "#ff0000"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        s.select_tool("selection", view()).unwrap();
        let fill = |s: &Session| s.paint.fill.color().map(|c| c.to_hex());
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "{at}");
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, [target], "{at}");
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "{at}: after the command");
        pointer(&mut s, PointerKind::Drag, 170.0, 150.0);
        pointer(&mut s, PointerKind::Up, 170.0, 150.0);
        assert_eq!(s.doc().unwrap().selection.objects, [target], "{at}");
        assert_eq!(fill(&s).as_deref(), Some("#ff0000"), "{at}: after the release");
    }
}

/// The journal of a move drag with a selection command run during it replays as the drag went:
/// the drag moves its own object, not the one the command selected.
#[test]
fn a_move_drag_after_a_selection_command_replays_on_its_own_object() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, target, other) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let bounds = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            (d.bounds_of(&[target], false), d.bounds_of(&[other], false))
        };
        assert_eq!(bounds(&s), (Some(Rect::new(150.0, 130.0, 190.0, 170.0)), Some(Rect::new(10.0, 10.0, 30.0, 30.0))), "{at}");
        let (mut replayed, _, _) = two_squares(real_time);
        replay_from(&s, start, &mut replayed);
        assert_eq!(bounds(&replayed), bounds(&s), "{at}: {:?}", journaled(&s, start));
        assert_eq!(replayed.doc().unwrap().selection.objects, s.doc().unwrap().selection.objects, "{at}");
        assert_eq!(replayed.doc().unwrap().active_layer, s.doc().unwrap().active_layer, "{at}");
    }
}

/// Find Objects with `select` during a drag is a step of its own, as it is journaled: it finds and
/// selects only the objects outside the drag's preview, as its replay before the drag does.
#[test]
fn find_objects_with_select_during_a_drag_skips_the_drag_preview() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, other) = session(real_time);
        let start = s.journal.len();
        let find = json!({"intersects": [0, 0, 400, 400], "select": true});
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        let r = s.execute("document.find", &find).unwrap();
        assert_eq!(r["total"], 1, "{at}: {r}");
        assert_eq!(r["matches"][0]["id"], other.0, "{at}: {r}");
        pointer(&mut s, PointerKind::Up, 200.0, 180.0);
        assert_eq!(objects(&s), 2, "{at}: the release draws the rectangle");
        // The drag's own selection is journaled after the find, so the release replays on it.
        assert_eq!(journaled(&s, start), ["document.find", "select.set", "shape.rectangle"], "{at}");
        let (mut replayed, _) = session(real_time);
        replay_from(&s, start, &mut replayed);
        assert_eq!(objects(&replayed), 2, "{at}");
        assert_eq!(replayed.doc().unwrap().selection.objects, s.doc().unwrap().selection.objects, "{at}");
    }
}

/// A square on a second layer selected with a ruler guide, and a square on the first layer →
/// the session (with Real-time Drawing `real_time`) and the square on the first layer.
fn square_and_guide(real_time: bool) -> (Session, NodeId) {
    let mut s = Session::new();
    s.prefs.real_time_drawing = real_time;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let other = s.doc().unwrap().selection.objects[0];
    s.execute("layer.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap();
    let target = s.doc().unwrap().selection.objects[0];
    s.execute("guide.add", &json!({"vertical": true, "pos": 300})).unwrap();
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    (s, other)
}

/// The journal of a move drag of a square and a ruler guide, with a command during it that
/// selects an object on another layer, replays with the drag's selection, guide included, with
/// the layer the command made current and with the Layers panel rows the command left highlighted.
#[test]
fn a_move_drag_of_a_guide_after_a_selection_command_replays_its_selection_and_layer() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, other) = square_and_guide(real_time);
        s.select_tool("selection", view()).unwrap();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let (mut replayed, _) = square_and_guide(real_time);
        replay_from(&s, start, &mut replayed);
        let state = |s: &mut Session| {
            let d = s.doc().unwrap();
            let state = (
                d.selection.objects.clone(),
                d.selection.guides.clone(),
                d.active_layer,
                d.highlighted_rows(),
                d.doc.bounds_of(&d.selection.objects, false),
            );
            (state, s.execute("guide.list", &json!({})).unwrap())
        };
        assert_eq!(state(&mut replayed), state(&mut s), "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a targeted square, with a command during it that selects another
/// square, replays with the square targeted, as the drag leaves it.
#[test]
fn a_move_drag_of_a_targeted_object_after_a_selection_command_replays_its_target() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, target, other) = two_squares(real_time);
            s.execute("layer.target", &json!({"id": target.0})).unwrap();
            s.select_tool("selection", view()).unwrap();
            (s, other)
        };
        let (mut s, other) = setup();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let (mut replayed, _) = setup();
        replay_from(&s, start, &mut replayed);
        let state = |s: &Session| {
            let d = s.doc().unwrap();
            (d.selection.objects.clone(), d.selection.target, d.doc.bounds_of(&d.selection.objects, false))
        };
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a targeted square and a ruler guide, with a command during it
/// that selects another square, replays with the square targeted and the guide selected.
#[test]
fn a_move_drag_of_a_targeted_object_and_a_guide_after_a_selection_command_replays_both() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, target, other) = two_squares(real_time);
            s.execute("guide.add", &json!({"vertical": true, "pos": 300})).unwrap();
            s.execute("layer.target", &json!({"id": target.0})).unwrap();
            s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
            s.select_tool("selection", view()).unwrap();
            (s, target, other)
        };
        let (mut s, target, other) = setup();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let state = |s: &mut Session| {
            let d = s.doc().unwrap();
            let state = (d.selection.objects.clone(), d.selection.target, d.selection.guides.clone(), d.doc.bounds_of(&d.selection.objects, false));
            (state, s.execute("guide.list", &json!({})).unwrap())
        };
        let live = state(&mut s);
        assert_eq!((live.0.1, live.0.2.len()), (Some(target), 1), "{at}: the drag leaves the square targeted and the guide selected");
        let (mut replayed, _, _) = setup();
        replay_from(&s, start, &mut replayed);
        assert_eq!(state(&mut replayed), live, "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a path with every anchor selected as anchor points, with a
/// command during it that selects another square, replays with those anchors selected.
#[test]
fn a_move_drag_of_every_anchor_of_a_path_after_a_selection_command_replays_its_anchors() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, target, other) = two_squares(real_time);
            s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
            s.execute("select.anchors", &json!({"id": target.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
            s.select_tool("selection", view()).unwrap();
            (s, target, other)
        };
        let (mut s, target, other) = setup();
        let every = s.doc().unwrap().selection.anchors.get(&target).cloned();
        assert!(every.as_ref().is_some_and(|a| a.len() > 1), "{at}: {every:?}");
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let state = |s: &Session| {
            let d = s.doc().unwrap();
            (d.selection.objects.clone(), d.selection.anchors.clone(), d.doc.bounds_of(&d.selection.objects, false))
        };
        assert_eq!(state(&s).1.get(&target), every.as_ref(), "{at}: the drag leaves every anchor selected as anchors");
        let (mut replayed, _, _) = setup();
        replay_from(&s, start, &mut replayed);
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a group selected with some anchors of one of its squares, with a
/// command during it that selects the other square, replays with the group and those anchors
/// selected.
#[test]
fn a_move_drag_of_a_group_and_a_members_anchors_after_a_selection_command_replays_both() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, target, other) = two_squares(real_time);
            s.execute("select.set", &json!({"ids": [target.0, other.0]})).unwrap();
            let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
            s.execute("select.anchors", &json!({"id": target.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
            s.select_tool("selection", view()).unwrap();
            (s, target, other, group)
        };
        let (mut s, target, other, group) = setup();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        let state = |s: &Session| {
            let d = s.doc().unwrap();
            (d.selection.objects.clone(), d.selection.anchors.clone(), d.doc.bounds_of(&[group], false))
        };
        assert_eq!(state(&s).0, [group, target], "{at}");
        let (mut replayed, ..) = setup();
        replay_from(&s, start, &mut replayed);
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// The journal of a move drag of a targeted layer's art, with a duplicate made on that layer
/// during it, replays with the drag moving its own objects, not the duplicates.
#[test]
fn a_move_drag_of_a_targeted_layer_after_a_duplicate_replays_its_objects() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let setup = || {
            let (mut s, _, _) = two_squares(real_time);
            let layer = s.doc().unwrap().doc.layers[0].id;
            s.execute("layer.target", &json!({"id": layer.0})).unwrap();
            s.select_tool("selection", view()).unwrap();
            s
        };
        let mut s = setup();
        let start = s.journal.len();
        drag_with(&mut s, &[(120.0, 120.0), (140.0, 130.0), (170.0, 150.0)], |s| {
            s.execute("edit.duplicate", &json!({})).unwrap();
        });
        let mut replayed = setup();
        replay_from(&s, start, &mut replayed);
        let state = |s: &Session| {
            let d = s.doc().unwrap();
            (d.selection.objects.clone(), d.doc.bounds_of(&d.selection.objects, false), objects(s))
        };
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// A selected user slice and a square → the session (with Real-time Drawing `real_time`), the
/// slice and the square.
fn slice_and_square(real_time: bool) -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.prefs.real_time_drawing = real_time;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let other = s.doc().unwrap().selection.objects[0];
    let slice = s.execute("object.slice.create", &json!({"x": 200, "y": 200, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.slice.select", &json!({"slices": [slice]})).unwrap();
    (s, NodeId(slice), other)
}

/// The journal of a Slice Selection drag, with a command during it that selects an object,
/// replays with the slice selected, as the drag leaves it.
#[test]
fn a_slice_drag_after_a_selection_command_replays_its_slice_selection() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, slice, other) = slice_and_square(real_time);
        s.select_tool("sliceSelection", view()).unwrap();
        let start = s.journal.len();
        drag_with(&mut s, &[(220.0, 220.0), (230.0, 230.0), (240.0, 240.0)], |s| {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        });
        assert_eq!(s.doc().unwrap().selection.slices, [slice], "{at}");
        let (mut replayed, _, _) = slice_and_square(real_time);
        replay_from(&s, start, &mut replayed);
        let state = |s: &Session| {
            let sel = &s.doc().unwrap().selection;
            (sel.objects.clone(), sel.slices.clone())
        };
        assert_eq!(state(&replayed), state(&s), "{at}: {:?}", journaled(&s, start));
    }
}

/// A Warp stroke over two selected squares, with a command that deletes one of them during the
/// stroke: the release still warps the other square, and the stroke's journal entry names it.
#[test]
fn a_warp_stroke_over_an_object_a_command_deleted_still_warps_the_others() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, target, other) = two_squares(real_time);
        s.execute("select.all", &json!({})).unwrap();
        s.select_tool("warp", view()).unwrap();
        let before = s.doc().unwrap().doc.node(target).cloned();
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 135.0, 125.0);
        let r = s.execute("edit.clear", &json!({"ids": [other.0]})).unwrap();
        assert!(r.get("warning").is_none(), "{at}: {r}");
        pointer(&mut s, PointerKind::Up, 135.0, 125.0);
        assert!(!s.in_interaction(), "{at}");
        assert!(s.doc().unwrap().doc.node(other).is_none(), "{at}: the deletion stays");
        assert_ne!(s.doc().unwrap().doc.node(target).cloned(), before, "{at}: the release warps the other square");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "{at}: the deletion and the stroke are a step each");
        let (id, p) = s.journal.last().unwrap();
        assert_eq!((id.as_str(), &p["ids"]), ("object.liquify", &json!([target.0])), "{at}");
    }
}

/// The Scale and Rotate tools and the Pen adding to a path, with a command that deletes the
/// object they act on during the drag: the drag ends without an edit of its own and the deletion
/// stays.
#[test]
fn a_scale_rotate_or_pen_drag_of_an_object_a_command_deleted_ends_without_an_edit() {
    let drags: [(&str, &[(f64, f64)]); 3] = [
        ("scale", &[(150.0, 150.0), (170.0, 170.0), (190.0, 190.0)]),
        ("rotate", &[(160.0, 120.0), (150.0, 150.0), (120.0, 160.0)]),
        ("pen", &[(350.0, 350.0), (370.0, 360.0), (380.0, 380.0)]),
    ];
    for (tool, pts) in drags {
        for real_time in [true, false] {
            let at = format!("{tool}, real time {real_time}");
            let (mut s, target, _) = two_squares(real_time);
            s.select_tool(tool, view()).unwrap();
            let target = if tool == "pen" {
                s.execute("select.none", &json!({})).unwrap();
                for (x, y) in [(300.0, 300.0), (350.0, 300.0)] {
                    pointer(&mut s, PointerKind::Down, x, y);
                    pointer(&mut s, PointerKind::Up, x, y);
                }
                s.doc().unwrap().selection.objects[0]
            } else {
                target
            };
            let before = s.doc().unwrap().doc.clone();
            let steps = s.doc().unwrap().history.undo.len();
            drag_with(&mut s, pts, |s| {
                s.execute("edit.clear", &json!({"ids": [target.0]})).unwrap();
            });
            assert!(!s.in_interaction(), "{at}");
            assert!(s.doc().unwrap().doc.node(target).is_none(), "{at}: the deletion stays");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{at}: only the deletion is a step");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(*s.doc().unwrap().doc, *before, "{at}: Undo brings the object back as it was");
        }
    }
}

/// A Direct Selection drag of an anchor, with a command during it that numbers the path's anchors
/// anew (Add Anchor Point before the dragged one, Reverse Path Direction): the command's edit
/// stays, the drag ends without an edit of its own and moves no other anchor of the path.
#[test]
fn an_anchor_drag_after_a_command_renumbers_its_anchors_moves_no_other_anchor() {
    let commands = [("path.insertAnchor", json!({"segment": 0, "t": 0.5}), 1), ("path.reverse", json!({}), 0)];
    for ((id, params, added), real_time) in commands.iter().flat_map(|c| [(c, true), (c, false)]) {
        let at = format!("{id}, real time {real_time}");
        let (mut s, target, _) = two_squares(real_time);
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("directSelection", view()).unwrap();
        let points = |s: &Session| -> Vec<(f64, f64)> {
            let doc = &s.doc().unwrap().doc;
            let path = doc.node(target).and_then(|n| n.path_data()).expect("the square is a path");
            path.anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
        };
        let before = points(&s);
        let &(x, y) = before.last().expect("the square has anchors");
        let steps = s.doc().unwrap().history.undo.len();
        let mut params = params.clone();
        params["id"] = json!(target.0);
        drag_with(&mut s, &[(x, y), (x + 10.0, y + 10.0), (x + 30.0, y + 20.0)], |s| {
            s.execute(id, &params).unwrap();
        });
        assert!(!s.in_interaction(), "{at}");
        let after = points(&s);
        assert_eq!(after.len(), before.len() + added, "{at}: the command's edit stays");
        assert!(before.iter().all(|p| after.contains(p)), "{at}: no anchor of the square moved: {before:?} → {after:?}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{at}: only the command is a step");
    }
}

/// A Direct Selection drag of an anchor, with a command during it that moves the path: the drag
/// goes on and moves the same anchor of the moved path.
#[test]
fn an_anchor_drag_after_a_command_moves_its_path_moves_the_same_anchor() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, target, _) = two_squares(real_time);
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("directSelection", view()).unwrap();
        let points = |s: &Session| -> Vec<(f64, f64)> {
            let doc = &s.doc().unwrap().doc;
            let path = doc.node(target).and_then(|n| n.path_data()).expect("the square is a path");
            path.anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
        };
        let before = points(&s);
        let &(x, y) = before.last().expect("the square has anchors");
        let steps = s.doc().unwrap().history.undo.len();
        drag_with(&mut s, &[(x, y), (x + 10.0, y + 10.0), (x + 30.0, y + 20.0)], |s| {
            s.execute("object.move", &json!({"ids": [target.0], "dx": 0, "dy": 50})).unwrap();
        });
        let after = points(&s);
        let last = before.len() - 1;
        let moved: Vec<(f64, f64)> =
            before.iter().enumerate().map(|(i, &(px, py))| if i == last { (px + 30.0, py + 70.0) } else { (px, py + 50.0) }).collect();
        assert_eq!(after, moved, "{at}: the drag moves the same anchor of the moved square");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "{at}: the move and the drag are a step each");
    }
}

/// A document with a closed path selected, its second segment curved, and `tool` chosen.
fn curved_path(real_time: bool, tool: &str) -> (Session, NodeId) {
    let mut s = Session::new();
    s.prefs.real_time_drawing = real_time;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("path.create", &json!({"d": "M100 100 L140 100 C160 100 160 140 140 140 L100 140 Z"})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    s.select_tool(tool, view()).unwrap();
    // With the whole path selected, Direct Selection moves it by its segments.
    if tool == "directSelection" {
        s.execute("select.none", &json!({})).unwrap();
    }
    (s, id)
}

/// Anchor Point and Direct Selection hold the pressed anchor or segment by its number. A command that adds an
/// anchor before it, before the drag begins or during it, ends the gesture, and the rest of it edits nothing.
#[test]
fn a_command_that_renumbers_a_path_ends_the_press_or_drag_on_it() {
    let (curve, anchor) = ((155.0, 120.0), (140.0, 140.0));
    for (tool, at) in [("anchorPoint", curve), ("anchorPoint", anchor), ("directSelection", curve)] {
        for (real_time, dragged) in [(true, false), (true, true), (false, false), (false, true)] {
            let what = format!("{tool} at {at:?}, real time {real_time}, dragged {dragged}");
            let (mut s, id) = curved_path(real_time, tool);
            let path = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
            let steps = s.doc().unwrap().history.undo.len();
            pointer(&mut s, PointerKind::Down, at.0, at.1);
            if dragged {
                pointer(&mut s, PointerKind::Drag, at.0 + 10.0, at.1);
                assert!(s.in_interaction(), "{what}: the drag is under way");
            }
            s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.5})).unwrap();
            assert!(!s.in_interaction(), "{what}: no drag is left");
            let after = path(&s);
            assert_eq!(after.subpaths[0].anchors.len(), 5, "{what}: the command adds its anchor");

            pointer(&mut s, PointerKind::Drag, at.0 + 30.0, at.1);
            pointer(&mut s, PointerKind::Up, at.0 + 30.0, at.1);
            assert_eq!(path(&s), after, "{what}: the rest of the gesture edits nothing");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{what}: the command is the one step");
        }
    }
}

/// A click with Anchor Point makes the pressed anchor a corner on the release, unless a command gave its number to
/// another anchor during the press.
#[test]
fn an_anchor_point_click_after_a_command_renumbers_the_path_converts_no_anchor() {
    let (mut s, id) = curved_path(true, "anchorPoint");
    let path = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
    pointer(&mut s, PointerKind::Down, 140.0, 140.0);
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.5})).unwrap();
    let after = path(&s);
    pointer(&mut s, PointerKind::Up, 140.0, 140.0);
    assert_eq!(path(&s), after);
}

/// A command that moves the whole path keeps its numbers, so a press made before it still drags the segment.
#[test]
fn an_anchor_point_press_outlasts_a_move_of_its_path() {
    let (mut s, id) = curved_path(true, "anchorPoint");
    let path = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
    let steps = s.doc().unwrap().history.undo.len();
    pointer(&mut s, PointerKind::Down, 155.0, 120.0);
    s.execute("object.move", &json!({"ids": [id.0], "dx": 0, "dy": 50})).unwrap();
    let moved = path(&s);
    pointer(&mut s, PointerKind::Drag, 175.0, 120.0);
    pointer(&mut s, PointerKind::Up, 175.0, 120.0);
    let after = path(&s);
    assert_ne!(after, moved, "the drag bends the segment");
    assert_eq!(after.subpaths[0].anchors[0], moved.subpaths[0].anchors[0], "the anchor off the segment stays");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "the move and the drag are a step each");
}

/// The `document.patch` that replaces the object `id` with `node`.
fn replace_patch(s: &mut Session, node: &vectorcraft_doc::Node) -> serde_json::Value {
    let base = s.execute("document.inspect", &json!({})).unwrap();
    json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [node]})
}

/// With Real-time Drawing off, a drag has not changed the path yet, so a `document.patch` beneath it replaces the path.
/// A patch that numbers the anchors anew ends the drag and stays. One that keeps the anchors leaves the drag going.
#[test]
fn a_patch_that_renumbers_a_path_beneath_a_drag_ends_it() {
    let (curve, anchor) = ((155.0, 120.0), (140.0, 140.0));
    for (tool, at) in [("anchorPoint", curve), ("directSelection", curve), ("directSelection", anchor)] {
        for renumbers in [true, false] {
            let what = format!("{tool} at {at:?}, the patch renumbers {renumbers}");
            let (mut s, id) = curved_path(false, tool);
            let node = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().clone();
            let steps = s.doc().unwrap().history.undo.len();
            pointer(&mut s, PointerKind::Down, at.0, at.1);
            pointer(&mut s, PointerKind::Drag, at.0 + 10.0, at.1);
            let mut patched = node(&s);
            if renumbers {
                let NodeKind::Path { path, .. } = &mut patched.kind else { panic!("not a path") };
                path.subpaths[0].anchors.rotate_left(1);
            } else {
                patched.name = Some("Patched".into());
            }
            let patch = replace_patch(&mut s, &patched);
            s.execute("document.patch", &patch).unwrap();
            assert_eq!(node(&s), patched, "{what}: the patch replaces the path");
            assert_eq!(s.in_interaction(), !renumbers, "{what}");

            pointer(&mut s, PointerKind::Drag, at.0 + 30.0, at.1);
            pointer(&mut s, PointerKind::Up, at.0 + 30.0, at.1);
            let after = node(&s);
            assert_eq!(after.name, patched.name, "{what}: the patch stays");
            assert_eq!(after.kind == patched.kind, renumbers, "{what}: only a drag that goes on edits the path");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + usize::from(!renumbers), "{what}");
        }
    }
}

#[test]
fn a_patch_that_renumbers_an_area_type_frame_beneath_a_drag_ends_it() {
    let mut s = Session::new();
    s.prefs.real_time_drawing = false;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let made = s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Area type", "area": {"width": 120, "height": 80}})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("directSelection", view()).unwrap();
    let frame = |s: &Session| vectorcraft_tools::direct::editable_path(s.doc().unwrap().doc.node(id).unwrap()).unwrap().into_owned();
    let before = frame(&s);
    let at = before.anchors().last().unwrap().2.p;
    pointer(&mut s, PointerKind::Down, at.x, at.y);
    pointer(&mut s, PointerKind::Drag, at.x + 12.0, at.y + 12.0);
    let (cmd, _) = s.doc().unwrap().interaction.as_ref().unwrap().preview.as_ref().unwrap();
    assert_eq!(cmd, "text.reshapeArea");
    assert_eq!(frame(&s), before, "the drag is queued");

    let mut patched = s.doc().unwrap().doc.node(id).unwrap().clone();
    let NodeKind::Text(t) = &mut patched.kind else { panic!("expected text") };
    let vectorcraft_doc::TextKind::Area { frame: outline } = &mut t.kind else { panic!("expected area type") };
    outline.subpaths[0].anchors.rotate_left(1);
    let expected = t.area_frame().unwrap();
    let patch = replace_patch(&mut s, &patched);
    s.execute("document.patch", &patch).unwrap();
    assert!(!s.in_interaction(), "the patch ends the drag");

    pointer(&mut s, PointerKind::Drag, at.x + 24.0, at.y + 24.0);
    pointer(&mut s, PointerKind::Up, at.x + 24.0, at.y + 24.0);
    assert_eq!(frame(&s), expected, "the reordered frame stays");
}

#[test]
fn a_patch_that_renumbers_explicit_corners_ends_the_widget_drag() {
    use vectorcraft_tools::corners::CornerWidgets;

    let mut s = Session::new();
    s.prefs.real_time_drawing = false;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    // The short side hides its two widgets, so a drag sends explicit corners.
    s.execute("path.create", &json!({"d": "M100 100 L120 100 L180 180 L100 180 Z"})).unwrap();
    s.select_tool("directSelection", view()).unwrap();
    let st = s.doc().unwrap();
    let id = st.selection.objects[0];
    let node = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().clone();
    let widgets = CornerWidgets::showing(&st.doc, &st.selection, view().zoom, true, view().corner_widgets, s.prefs.hide_corner_widget_above).unwrap();
    let at = widgets.visible().last().unwrap();
    let mut patched = node(&s);
    let NodeKind::Path { path, .. } = &mut patched.kind else { panic!("expected a path") };
    let corner = path.anchors().last().unwrap().2.p;
    let inward = at - corner;
    path.subpaths[0].anchors.rotate_left(1);
    let moved = at + inward;
    pointer(&mut s, PointerKind::Down, at.x, at.y);
    pointer(&mut s, PointerKind::Drag, moved.x, moved.y);
    let st = s.doc().unwrap();
    assert!(st.selection.partial(id).is_none(), "the path is selected whole");
    let (cmd, params) = st.interaction.as_ref().unwrap().preview.as_ref().unwrap();
    assert_eq!(cmd, "object.setLiveShape");
    assert!(params["corners"].is_array(), "only shown corners are edited");

    let patch = replace_patch(&mut s, &patched);
    s.execute("document.patch", &patch).unwrap();
    assert!(!s.in_interaction(), "the patch ends the widget drag");
    let farther = moved + inward;
    pointer(&mut s, PointerKind::Drag, farther.x, farther.y);
    pointer(&mut s, PointerKind::Up, farther.x, farther.y);
    assert_eq!(node(&s), patched, "the reordered path stays");
}

/// A press on the handle of a selected anchor joins the interaction of a panel field that previews an edit of another
/// object. A command that adds an anchor to the pressed path ends the press alone.
#[test]
fn a_handle_press_ended_in_a_fields_interaction_leaves_the_fields_preview() {
    let (mut s, id) = curved_path(true, "directSelection");
    let made = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap();
    let other = NodeId(made["id"].as_u64().unwrap());
    s.execute("select.anchorsMany", &json!({"items": [{"id": id.0, "anchors": [[0, 1]]}], "mode": "replace"})).unwrap();
    s.begin_interaction("Panel").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.field_preview) = (true, true);
    s.preview("path.moveAnchor", &json!({"id": other.0, "subpath": 0, "anchor": 0, "x": 280, "y": 280})).unwrap();
    let node = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().clone();
    let shown = node(&s, other);

    pointer(&mut s, PointerKind::Down, 160.0, 100.0);
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.5})).unwrap();
    let after = node(&s, id);
    assert!(s.in_interaction(), "the field's interaction stays open");
    pointer(&mut s, PointerKind::Drag, 180.0, 90.0);
    pointer(&mut s, PointerKind::Up, 180.0, 90.0);
    assert!(s.in_interaction(), "the release leaves it open");
    assert_eq!(node(&s, other), shown, "the field's preview stays on show");
    assert_eq!(node(&s, id), after, "the gesture edits nothing");
}

#[test]
fn a_field_preview_on_the_renumbered_path_ends_with_the_handle_press() {
    let (mut s, id) = curved_path(true, "directSelection");
    s.execute("select.anchorsMany", &json!({"items": [{"id": id.0, "anchors": [[0, 1]]}], "mode": "replace"})).unwrap();
    let points = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect::<Vec<_>>();
    let before = points(&s);
    s.begin_interaction("Panel").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.field_preview) = (true, true);
    s.preview("path.moveAnchor", &json!({"id": id.0, "subpath": 0, "anchor": 2, "x": 180, "y": 150})).unwrap();
    assert_ne!(points(&s), before, "the field previews an anchor move");

    pointer(&mut s, PointerKind::Down, 160.0, 100.0);
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.5})).unwrap();
    assert!(!s.in_interaction(), "the field and the press end together");
    let after = points(&s);
    assert_eq!(after.len(), before.len() + 1, "the command adds an anchor");
    assert_eq!([&after[..1], &after[2..]].concat(), before, "the field moves no anchor");

    let path = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
    pointer(&mut s, PointerKind::Drag, 180.0, 90.0);
    pointer(&mut s, PointerKind::Up, 180.0, 90.0);
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data(), Some(&path), "the gesture edits nothing");
}

#[test]
fn a_patch_ends_a_joined_anchor_drag_and_keeps_the_panels_preview() {
    let (mut s, id) = curved_path(true, "directSelection");
    let made = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap();
    let other = NodeId(made["id"].as_u64().unwrap());
    s.execute("select.anchorsMany", &json!({"items": [{"id": id.0, "anchors": [[0, 2]]}], "mode": "set"})).unwrap();
    s.begin_interaction("Panel").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.field_preview) = (true, true);
    let panel = it.id;
    let node = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().clone();
    let before = node(&s, id);
    pointer(&mut s, PointerKind::Down, 140.0, 140.0);
    pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
    assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().id, panel, "the drag joins the panel");
    assert_ne!(node(&s, id), before, "the drag previews an anchor move");

    let other_before = node(&s, other);
    s.preview("path.moveAnchor", &json!({"id": other.0, "subpath": 0, "anchor": 0, "x": 280, "y": 280})).unwrap();
    let shown = node(&s, other);
    assert_ne!(shown, other_before, "the panel previews an edit");
    assert_eq!(node(&s, id), before, "the panel replaces the drag preview");

    let mut patched = before;
    let NodeKind::Path { path, .. } = &mut patched.kind else { panic!("not a path") };
    path.subpaths[0].anchors.rotate_left(1);
    let patch = replace_patch(&mut s, &patched);
    s.execute("document.patch", &patch).unwrap();
    for kind in [PointerKind::Drag, PointerKind::Up] {
        pointer(&mut s, kind, 170.0, 160.0);
        assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().id, panel, "the panel stays open");
        assert_eq!(node(&s, other), shown, "the panel's preview stays on show");
        assert_eq!(node(&s, id), patched, "the gesture leaves the patched path alone");
    }
}

/// A drag that draws a rectangle names no anchor, so a patch that renumbers the path with the selected anchor leaves
/// it going.
#[test]
fn a_patch_that_renumbers_the_selected_path_keeps_a_drag_that_draws_new_art() {
    let (mut s, id) = curved_path(false, "rectangle");
    s.execute("select.anchorsMany", &json!({"items": [{"id": id.0, "anchors": [[0, 2]]}], "mode": "replace"})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    pointer(&mut s, PointerKind::Down, 200.0, 200.0);
    pointer(&mut s, PointerKind::Drag, 250.0, 250.0);
    let mut patched = s.doc().unwrap().doc.node(id).unwrap().clone();
    let NodeKind::Path { path, .. } = &mut patched.kind else { panic!("not a path") };
    path.subpaths[0].anchors.rotate_left(1);
    let patch = replace_patch(&mut s, &patched);
    s.execute("document.patch", &patch).unwrap();
    assert!(s.in_interaction(), "the drag goes on");
    pointer(&mut s, PointerKind::Up, 250.0, 250.0);
    assert_eq!(*s.doc().unwrap().doc.node(id).unwrap(), patched, "the patch stays");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "the rectangle is one step");
}

/// A panel's preview has reshaped the path that Anchor Point presses. A patch of another object leaves the path as
/// it was, on show and beneath the preview, so the press still drags the segment.
#[test]
fn an_anchor_point_press_on_a_previewed_path_outlasts_a_patch_of_another_object() {
    let (mut s, id) = curved_path(true, "anchorPoint");
    let made = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap();
    let other = NodeId(made["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.begin_interaction("Panel").unwrap();
    s.preview("path.moveAnchor", &json!({"id": id.0, "subpath": 0, "anchor": 0, "x": 80, "y": 80})).unwrap();
    let handle = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[1].h_out;
    let before = handle(&s);
    pointer(&mut s, PointerKind::Down, 155.0, 120.0);
    let mut patched = s.doc().unwrap().doc.node(other).unwrap().clone();
    patched.name = Some("Patched".into());
    let patch = replace_patch(&mut s, &patched);
    s.execute("document.patch", &patch).unwrap();
    pointer(&mut s, PointerKind::Drag, 175.0, 120.0);
    assert_ne!(handle(&s), before, "the drag bends the segment");
    pointer(&mut s, PointerKind::Up, 175.0, 120.0);
    assert_eq!(s.doc().unwrap().doc.node(other).unwrap().name.as_deref(), Some("Patched"), "the patch stays");
}

/// With the Live Paint Bucket's Selection tool (Cmd+drag), a fill chosen during the drag stays the
/// new-art fill after the release and after Escape, though the drag puts back the bucket's colors
/// it began with.
#[test]
fn a_fill_chosen_during_a_bucket_drag_stays() {
    for (real_time, escape) in [(true, false), (false, false), (true, true), (false, true)] {
        let at = format!("real time {real_time}, Escape {escape}");
        let (mut s, _, _) = two_squares(real_time);
        s.select_tool("livePaintBucket", view()).unwrap();
        let cmd = Mods { cmd: true, ..Mods::default() };
        for (kind, x, y) in [(PointerKind::Down, 120.0, 120.0), (PointerKind::Drag, 140.0, 130.0)] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(cmd), view()).unwrap();
        }
        assert!(s.in_interaction(), "{at}: the lent Selection tool drags the square");
        s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": []})).unwrap();
        let green = s.paint.fill.clone();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0).with_mods(cmd), view()).unwrap();
        if escape {
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 170.0, 150.0).with_mods(cmd), view()).unwrap();
        assert_eq!(s.paint.fill, green, "{at}");
    }
}

#[test]
fn the_stand_in_fill_chosen_during_a_bucket_drag_stays_after_redo() {
    for real_time in [true, false] {
        let (mut s, _, _) = two_squares(real_time);
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("livePaintBucket", view()).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
        let white = s.paint.fill.clone();
        s.execute("swatch.library.add", &json!({"library": "geometric-patterns", "names": ["Polka Dots"], "apply": "fill"})).unwrap();
        assert!(matches!(&s.paint.fill, Paint::Pattern { pattern, .. } if pattern == "Polka Dots"));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.paint.fill, white);

        let cmd = Mods { cmd: true, ..Mods::default() };
        for (kind, x, y) in [(PointerKind::Down, 120.0, 120.0), (PointerKind::Drag, 140.0, 130.0)] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(cmd), view()).unwrap();
        }
        assert!(s.in_interaction());
        assert_eq!(s.paint.fill, white);
        s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": []})).unwrap();
        s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 140.0, 130.0).with_mods(cmd), view()).unwrap();
        s.execute("edit.redo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.pattern("Polka Dots").is_some());
        assert_eq!(s.paint.fill, white, "real time {real_time}");
    }
}

/// With New Art Has Basic Appearance off, a fill chosen during a rectangle drag from an empty
/// selection is the fill the drag's next preview and its release draw with.
#[test]
fn a_fill_chosen_during_a_rectangle_drag_draws_the_rectangle() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, _) = session(real_time);
        s.prefs.new_art_basic = false;
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": []})).unwrap();
        let blue = s.paint.fill.clone();
        pointer(&mut s, PointerKind::Drag, 200.0, 180.0);
        pointer(&mut s, PointerKind::Up, 200.0, 180.0);
        let drawn = s.doc().unwrap().selection.objects[0];
        assert_eq!(s.doc().unwrap().doc.node(drawn).unwrap().appearance.fill_paint(), blue, "{at}");
    }
}

/// A command run during a Quick Pen press still runs inside the press, so it records no undo
/// step of its own while the press is held.
#[test]
fn a_command_during_a_quick_pen_press_runs_inside_it() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, other) = session(real_time);
        s.select_tool(vectorcraft_tools::quickpen::ID, view()).unwrap();
        pointer(&mut s, PointerKind::Down, 50.0, 50.0);
        pointer(&mut s, PointerKind::Up, 50.0, 50.0);
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 120.0);
        assert!(s.in_interaction(), "{at}: the press drags a piece");
        let steps = s.doc().unwrap().history.undo.len();
        s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        assert!(s.in_interaction(), "{at}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{at}: no step of its own during the press");
    }
}

#[test]
fn reapplied_page_bounds_preview_reports_only_actual_pixel_snapping() {
    for offset in [1.0, 1.3] {
        let (mut s, target, other) = two_squares(true);
        s.execute("object.setPixelAligned", &json!({"ids": [target.0]})).unwrap();
        s.select_tool("selection", view()).unwrap();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
        let x = s.doc().unwrap().interaction.as_ref().unwrap().doc.node(target).unwrap().geometric_bounds().unwrap().x0;
        let preview = s.preview("object.setBounds", &json!({"basis": "page", "x": x + offset, "reference": 0})).unwrap();
        let snaps = offset.fract() != 0.0;
        assert_eq!(preview.get("warning").is_some(), snaps, "{preview}");
        let edit = s.execute("appearance.setItem", &json!({"ids": [other.0], "index": 1, "weight": 3})).unwrap();
        assert_eq!(edit.get("previewWarning"), preview.get("warning"), "{edit}");

        let matrix = json!({"matrix": [1, 0, 0, 1, 1.3, 0]});
        s.preview("object.transform", &matrix).unwrap();
        let edit = s.execute("appearance.setItem", &json!({"ids": [other.0], "index": 1, "weight": 5})).unwrap();
        assert!(edit.get("previewWarning").is_none(), "{edit}");
        s.cancel_interaction().unwrap();
    }
}

/// Smart Guides: a move lines up with another object until a command hides that object, or a patch removes
/// it, during the drag.
#[test]
fn a_move_stops_lining_up_with_art_hidden_during_the_drag() {
    for removed in [false, true] {
        let (mut s, target, other) = two_squares(true);
        let smart = || ViewInfo { smart_guides: true, ..view() };
        let left = |s: &Session| s.doc().unwrap().doc.node(target).unwrap().geometric_bounds().unwrap().x0;
        let drag = |s: &mut Session| s.pointer(&PointerEvent::new(PointerKind::Drag, 38.5, 238.0), smart()).unwrap();
        s.select_tool("selection", smart()).unwrap();
        // Between the corner widgets, 10 pt in from the square's corners, which a press within 5 pt takes.
        s.pointer(&PointerEvent::new(PointerKind::Down, 110.0, 120.0), smart()).unwrap();
        drag(&mut s);
        let edge = s.doc().unwrap().doc.node(other).unwrap().geometric_bounds().unwrap().x1;
        assert_eq!(left(&s), edge, "in line with the other square");
        if removed {
            let base = s.execute("document.inspect", &json!({})).unwrap();
            let patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "remove": [other.0]});
            s.execute("document.patch", &patch).unwrap();
        } else {
            s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        }
        drag(&mut s);
        assert_eq!(left(&s), 100.0 + (38.5 - 110.0), "where the pointer took it, removed {removed}");
        s.cancel_interaction().unwrap();
    }
}

/// With Select Newly Drawn Objects off, a command during the drag that places a Pen anchor leaves that anchor the Pen's
/// own pick, so finishing the path selects again what was selected before it. Undo keeps the drag as a step first, and
/// Redo brings the pick back.
#[test]
fn a_command_during_a_pen_drag_leaves_the_new_anchor_the_pens_own_pick() {
    for real_time in [true, false] {
        for undoes in [false, true] {
            let at = format!("real time {real_time}, undoes {undoes}");
            let (mut s, other) = session(real_time);
            s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
            s.select_tool("pen", view()).unwrap();
            for (x, y) in [(300.0, 300.0), (350.0, 300.0)] {
                pointer(&mut s, PointerKind::Down, x, y);
                pointer(&mut s, PointerKind::Up, x, y);
            }
            let path = s.doc().unwrap().selection.objects[0];
            pointer(&mut s, PointerKind::Down, 350.0, 350.0);
            pointer(&mut s, PointerKind::Drag, 370.0, 360.0);
            if undoes {
                s.execute("edit.undo", &json!({})).unwrap();
                s.execute("edit.redo", &json!({})).unwrap();
            } else {
                s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
            }
            pointer(&mut s, PointerKind::Up, 370.0, 360.0);
            let selection = &s.doc().unwrap().selection;
            assert_eq!(selection.objects, [path], "{at}");
            assert_eq!(selection.pen_endpoint.0, Some((path, (0, 2))), "{at}");
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
            assert_eq!(s.doc().unwrap().selection.objects, [], "{at}: nothing was selected before the path");
        }
    }
}

/// A command or a patch that locks the path the Pen is adding to: the drag adds no anchor, also when it goes on.
#[test]
fn a_pen_drag_adds_no_anchor_to_a_path_locked_during_it() {
    for real_time in [true, false] {
        for patches in [false, true] {
            let at = format!("real time {real_time}, patch {patches}");
            let (mut s, _) = session(real_time);
            s.select_tool("pen", view()).unwrap();
            for (x, y) in [(300.0, 300.0), (350.0, 300.0)] {
                pointer(&mut s, PointerKind::Down, x, y);
                pointer(&mut s, PointerKind::Up, x, y);
            }
            let path = s.doc().unwrap().selection.objects[0];
            let anchors = |s: &Session| s.doc().unwrap().doc.node(path).unwrap().path_data().unwrap().subpaths[0].anchors.len();
            pointer(&mut s, PointerKind::Down, 350.0, 350.0);
            pointer(&mut s, PointerKind::Drag, 370.0, 360.0);
            assert_eq!(anchors(&s), if real_time { 3 } else { 2 }, "{at}");
            let layer = s.doc().unwrap().doc.layers[0].id;
            if patches {
                let patch = lock_layer_patch(&mut s, layer);
                s.execute("document.patch", &patch).unwrap();
            } else {
                s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
            }
            assert_eq!(anchors(&s), 2, "{at}: the anchor goes at once");
            pointer(&mut s, PointerKind::Drag, 380.0, 370.0);
            pointer(&mut s, PointerKind::Up, 380.0, 370.0);
            assert_eq!(anchors(&s), 2, "{at}");
        }
    }
}

/// A patch that locks one of two objects an Alt-drag copies leaves the other copy's ID replayable.
#[test]
fn a_copy_an_alt_drag_makes_again_after_a_patch_replays_with_its_id() {
    for real_time in [true, false] {
        for pattern_options in [false, true] {
            let at = format!("real time {real_time}, pattern options {pattern_options}");
            let (mut s, target, upper, layer) = squares_on_two_layers(real_time);
            s.execute("pattern.new", &json!({"name": "Tile"})).unwrap();
            let alt = |kind, x, y| PointerEvent { mods: Mods { alt: true, ..Mods::default() }, ..PointerEvent::new(kind, x, y) };
            pointer(&mut s, PointerKind::Down, 120.0, 120.0);
            s.pointer(&alt(PointerKind::Drag, 140.0, 130.0), view()).unwrap();
            let mut patch = lock_layer_patch(&mut s, layer);
            if pattern_options {
                patch["patterns"] = json!([{"name": "Tile", "hSpacing": 5}]);
            }
            s.execute("document.patch", &patch).unwrap();
            s.pointer(&alt(PointerKind::Up, 140.0, 130.0), view()).unwrap();
            let copies = s.doc().unwrap().selection.objects.clone();
            assert_eq!(copies.len(), 1, "{at}: one copy of the unlocked square");
            assert!(![target, upper].contains(&copies[0]), "{at}");
            let mut replayed = Session::new();
            replay_from(&s, 0, &mut replayed);
            assert_eq!(replayed.doc().unwrap().selection.objects, copies, "{at}");
            if pattern_options {
                for session in [&s, &replayed] {
                    assert_eq!(session.doc().unwrap().doc.pattern("Tile").unwrap().h_spacing, 5.0, "{at}");
                }
            }
        }
    }
}

/// With Use Preview Bounds, a command that thickens the stroke of the object being resized leaves the size the drag
/// asked for, with Real-time Drawing on and off.
#[test]
fn a_resize_keeps_its_requested_size_when_a_command_thickens_the_stroke() {
    for real_time in [true, false] {
        let (mut s, target, _) = two_squares(real_time);
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        s.select_tool("selection", view()).unwrap();
        let corner = s.transform_bounds(&[target]).unwrap();
        pointer(&mut s, PointerKind::Down, corner.x1, corner.y1);
        pointer(&mut s, PointerKind::Drag, corner.x1 + 40.0, corner.y1 + 20.0);
        s.execute("stroke.set", &json!({"ids": [target.0], "weight": 11})).unwrap();
        pointer(&mut s, PointerKind::Up, corner.x1 + 40.0, corner.y1 + 20.0);
        let size = s.transform_bounds(&[target]).unwrap();
        let asked = (corner.width() + 40.0, corner.height() + 20.0);
        assert!((size.width() - asked.0).abs() < 1e-6 && (size.height() - asked.1).abs() < 1e-6, "real time {real_time}: {size:?}, not {asked:?}");
        let (journaled, params) = s.journal.last().unwrap();
        assert!(journaled == "object.transform" && params["matrix"].is_array(), "real time {real_time}: {journaled} {params}");
    }
}

/// The `document.patch` that locks `layer` and leaves its art as it is.
fn lock_layer_patch(s: &mut Session, layer: NodeId) -> serde_json::Value {
    let mut node = s.execute("document.node", &json!({"id": layer.0})).unwrap();
    node["kind"].as_object_mut().unwrap().remove("children");
    node["locked"] = json!(true);
    let base = s.execute("document.inspect", &json!({})).unwrap();
    json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [node]})
}

/// A patch that locks a layer during a move: the objects on it go back to where they were and are no longer selected,
/// the others move on, and the journal replays that.
#[test]
fn a_move_drag_leaves_alone_what_a_patch_locked() {
    for (real_time, cancel) in [(true, false), (false, false), (true, true), (false, true)] {
        for basic in [true, false] {
            let at = format!("real time {real_time}, basic appearance {basic}, cancel {cancel}");
            let (mut s, target, _) = two_squares(real_time);
            s.execute("appearance.setNewArtBasic", &json!({"on": basic})).unwrap();
            let layer = NodeId(s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap());
            let upper = json!({"x": 200, "y": 100, "width": 40, "height": 40});
            let upper = NodeId(s.execute("shape.rectangle", &upper).unwrap()["id"].as_u64().unwrap());
            assert_eq!(s.doc().unwrap().doc.layer_containing(upper), Some(layer), "{at}");
            s.execute("paint.setFill", &json!({"ids": [target.0], "color": "#ff0000"})).unwrap();
            s.execute("paint.setFill", &json!({"ids": [upper.0], "color": "#00ff00"})).unwrap();
            s.execute("select.none", &json!({})).unwrap();
            s.execute("select.set", &json!({"ids": [upper.0]})).unwrap();
            s.execute("select.set", &json!({"ids": [upper.0, target.0]})).unwrap();
            s.select_tool("selection", view()).unwrap();
            let left = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
            assert_eq!(s.paint.fill.color().map(|c| c.to_hex()).as_deref(), Some("#00ff00"), "{at}: fill before the drag");
            pointer(&mut s, PointerKind::Down, 120.0, 120.0);
            pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
            let patch = lock_layer_patch(&mut s, layer);
            s.execute("document.patch", &patch).unwrap();
            assert_eq!(left(&s, upper), 200.0, "{at}: back in its place at once");
            assert_eq!(left(&s, target), if real_time { 120.0 } else { 100.0 }, "{at}: the drag goes on");
            assert_eq!(s.doc().unwrap().selection.objects, [target], "{at}");
            if cancel {
                s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
            }
            pointer(&mut s, PointerKind::Up, 140.0, 130.0);
            let final_left = if cancel { 100.0 } else { 120.0 };
            assert_eq!((left(&s, target), left(&s, upper)), (final_left, 200.0), "{at}");

            let mut replayed = Session::new();
            replay_from(&s, 0, &mut replayed);
            assert_eq!((left(&replayed, target), left(&replayed, upper)), (final_left, 200.0), "{at}: replayed");
            assert_eq!(replayed.doc().unwrap().selection.objects, [target], "{at}: replayed");
            let new_fill = |s: &mut Session| {
                s.execute("select.none", &json!({})).unwrap();
                let layer = s.doc().unwrap().doc.layer_containing(target).unwrap();
                s.execute("layer.setCurrent", &json!({"id": layer.0})).unwrap();
                let square = json!({"x": 300, "y": 300, "width": 20, "height": 20});
                let drawn = NodeId(s.execute("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap());
                s.doc().unwrap().doc.node(drawn).unwrap().appearance.fill_paint().color().map(|c| c.to_hex())
            };
            let expected = if basic { "#00ff00" } else { "#ff0000" };
            assert_eq!(new_fill(&mut s).as_deref(), Some(expected), "{at}: live fill");
            assert_eq!(new_fill(&mut replayed).as_deref(), Some(expected), "{at}: replayed fill");
        }
    }
}

/// A handle drag names its flare: when a patch locks the flare's layer, the flare goes back to how it was and the drag
/// ends without an edit.
#[test]
fn a_flare_handle_drag_ends_without_an_edit_when_a_patch_locks_the_flare() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, _) = session(real_time);
        let flare = json!({"cx": 100, "cy": 100, "x2": 300, "y2": 100, "seed": 7, "ringSeed": 7});
        let flare = NodeId(s.execute("shape.flare", &flare).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [flare.0]})).unwrap();
        s.select_tool("flare", view()).unwrap();
        let drawn = |s: &Session| s.doc().unwrap().doc.node(flare).unwrap().clone();
        let (before, steps) = (drawn(&s), s.doc().unwrap().history.undo.len());
        pointer(&mut s, PointerKind::Down, 300.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 300.0, 160.0);
        assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().preview.as_ref().unwrap().0, "shape.editFlare", "{at}");
        assert_eq!(drawn(&s) == before, !real_time, "{at}: a queued preview is not drawn");
        let layer = s.doc().unwrap().doc.layers[0].id;
        let patch = lock_layer_patch(&mut s, layer);
        s.execute("document.patch", &patch).unwrap();
        assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview.is_none(), "{at}: the preview has no object left");
        assert_eq!(drawn(&s), before, "{at}");
        s.commit_interaction().unwrap();
        assert_eq!(drawn(&s), before, "{at}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{at}: the drag is no step");
    }
}

#[test]
fn a_rebased_drag_advances_its_baseline_revision() {
    for real_time in [true, false] {
        let (mut s, _, other) = two_squares(real_time);
        s.select_tool("selection", view()).unwrap();
        pointer(&mut s, PointerKind::Down, 120.0, 120.0);
        pointer(&mut s, PointerKind::Drag, 140.0, 130.0);
        let revision = s.doc().unwrap().interaction.as_ref().unwrap().revision;
        pointer(&mut s, PointerKind::Drag, 150.0, 140.0);
        assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().revision, revision, "previews keep the baseline revision");
        s.execute("appearance.setItem", &json!({"ids": [other.0], "index": 1, "weight": 3})).unwrap();
        let rebased = s.doc().unwrap().interaction.as_ref().unwrap().revision;
        assert!(rebased > revision, "an outside document edit advances the baseline revision");
        pointer(&mut s, PointerKind::Drag, 160.0, 150.0);
        assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().revision, rebased, "later previews keep the rebased revision");
        s.cancel_interaction().unwrap();
        assert_eq!(s.doc().unwrap().doc.node(other).unwrap().appearance.stroke().unwrap().width, 3.0);
    }
}

fn squares_on_two_layers(real_time: bool) -> (Session, NodeId, NodeId, NodeId) {
    let (mut s, first, _) = two_squares(real_time);
    let layer = NodeId(s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap());
    let square = json!({"x": 200, "y": 100, "width": 40, "height": 40});
    let second = NodeId(s.execute("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [first.0, second.0]})).unwrap();
    s.select_tool("selection", view()).unwrap();
    (s, first, second, layer)
}

#[test]
fn a_corner_drag_leaves_out_the_shape_locked_during_it() {
    use vectorcraft_tools::corners::CornerWidgets;

    for real_time in [true, false] {
        for patches in [true, false] {
            let at = format!("real time {real_time}, patch {patches}");
            let (mut s, first, second, layer) = squares_on_two_layers(real_time);
            s.select_tool("directSelection", view()).unwrap();
            let node = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().clone();
            let (before_first, before_second) = (node(&s, first), node(&s, second));
            let st = s.doc().unwrap();
            let widgets =
                CornerWidgets::showing(&st.doc, &st.selection, view().zoom, true, view().corner_widgets, s.prefs.hide_corner_widget_above).unwrap();
            let grip = widgets.visible().find(|p| p.x < 140.0 && p.y < 120.0).unwrap();
            pointer(&mut s, PointerKind::Down, grip.x, grip.y);
            pointer(&mut s, PointerKind::Drag, grip.x, grip.y + 8.0);
            let preview = &s.doc().unwrap().interaction.as_ref().unwrap().preview;
            let (cmd, params) = preview.as_ref().unwrap();
            assert_eq!(cmd, "object.setLiveShape", "{at}");
            assert_eq!(params["items"].as_array().unwrap().len(), 2, "{at}");
            if patches {
                let patch = lock_layer_patch(&mut s, layer);
                s.execute("document.patch", &patch).unwrap();
            } else {
                s.execute("layer.setProps", &json!({"ids": [layer.0], "locked": true})).unwrap();
            }
            let (_, params) = s.doc().unwrap().interaction.as_ref().unwrap().preview.as_ref().unwrap();
            let items = params["items"].as_array().unwrap();
            assert_eq!(items.len(), 1, "{at}");
            assert_eq!(items[0]["id"], first.0, "{at}");
            assert_eq!(node(&s, first) != before_first, real_time, "{at}");
            assert_eq!(node(&s, second), before_second, "{at}");
            pointer(&mut s, PointerKind::Drag, grip.x, grip.y + 12.0);
            pointer(&mut s, PointerKind::Up, grip.x, grip.y + 12.0);
            assert_ne!(node(&s, first), before_first, "{at}");
            assert_eq!(node(&s, second), before_second, "{at}");
        }
    }
}

#[test]
fn a_guide_drag_keeps_moving_the_guide_on_the_editable_layer() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, _) = session(real_time);
        s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
        s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
        let layer = NodeId(s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap());
        s.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
        s.execute("guide.select", &json!({"indexes": [0, 1]})).unwrap();
        s.select_tool("selection", view()).unwrap();
        let guides = s.doc().unwrap().doc.ruler_guides();
        let (first, second) = (guides[0].id.unwrap(), guides[1].id.unwrap());
        assert_eq!(guides[1].layer, Some(layer), "{at}");
        let pos = |s: &Session, id| s.doc().unwrap().doc.ruler_guide(id).unwrap().pos;
        pointer(&mut s, PointerKind::Down, 100.0, 150.0);
        pointer(&mut s, PointerKind::Drag, 125.0, 150.0);
        assert_eq!((pos(&s, first), pos(&s, second)), (125.0, 225.0), "{at}");
        let patch = lock_layer_patch(&mut s, layer);
        s.execute("document.patch", &patch).unwrap();
        assert_eq!((pos(&s, first), pos(&s, second)), (125.0, 200.0), "{at}");
        let st = s.doc().unwrap();
        assert_eq!(st.interaction.as_ref().unwrap().selection.guides, [first], "{at}");
        assert_eq!(st.selection.guides, [first], "{at}");
        pointer(&mut s, PointerKind::Up, 125.0, 150.0);
        assert_eq!((pos(&s, first), pos(&s, second)), (125.0, 200.0), "{at}");
    }
}

fn symbol_patch(s: &mut Session, source: NodeId) -> serde_json::Value {
    let art = s.execute("document.node", &json!({"id": source.0})).unwrap();
    let base = s.execute("document.inspect", &json!({})).unwrap();
    json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "symbols": [{"name": "Square", "art": art}]})
}

#[test]
fn a_resize_keeps_its_requested_size_when_a_patch_changes_symbol_bounds() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, larger, smaller) = two_squares(real_time);
        let patch = symbol_patch(&mut s, smaller);
        s.execute("document.patch", &patch).unwrap();
        let placed = s.execute("symbol.place", &json!({"name": "Square", "x": 230, "y": 230})).unwrap();
        let instance = NodeId(placed["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [instance.0]})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        s.select_tool("selection", view()).unwrap();
        let bounds = |s: &Session| s.transform_bounds(&[instance]).unwrap();
        let before = bounds(&s);
        let (x, y) = (before.x1 + 30.0, before.y1 + 15.0);
        let assert_requested_size = |s: &Session| {
            let size = bounds(s);
            assert!((size.width() - before.width() - 30.0).abs() < 1e-6, "{at}: {size:?}");
            assert!((size.height() - before.height() - 15.0).abs() < 1e-6, "{at}: {size:?}");
        };
        pointer(&mut s, PointerKind::Down, before.x1, before.y1);
        pointer(&mut s, PointerKind::Drag, x, y);
        if real_time {
            assert_requested_size(&s);
        }
        let mut unrelated = s.doc().unwrap().doc.node(smaller).unwrap().clone();
        unrelated.visible = false;
        let patch = replace_patch(&mut s, &unrelated);
        let reply = s.execute("document.patch", &patch).unwrap();
        assert_eq!(reply["revision"], s.doc().unwrap().revision, "{at}: the measured box stayed the same");

        let patch = symbol_patch(&mut s, larger);
        let reply = s.execute("document.patch", &patch).unwrap();
        assert_eq!(reply["revision"].as_u64().unwrap() < s.doc().unwrap().revision, real_time, "{at}");
        if real_time {
            assert_requested_size(&s);
        }
        pointer(&mut s, PointerKind::Up, x, y);
        assert_requested_size(&s);
    }
}

#[test]
fn a_resize_with_no_editable_target_ends_without_an_edit() {
    for real_time in [true, false] {
        for previewed in [true, false] {
            let at = format!("real time {real_time}, previewed {previewed}");
            let (mut s, target, _) = two_squares(real_time);
            s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
            s.select_tool("selection", view()).unwrap();
            let before = s.transform_bounds(&[target]).unwrap();
            let (steps, start) = (s.doc().unwrap().history.undo.len(), s.journal.len());
            pointer(&mut s, PointerKind::Down, before.x1, before.y1);
            if previewed {
                pointer(&mut s, PointerKind::Drag, before.x1 + 20.0, before.y1 + 20.0);
                assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview.is_some(), "{at}");
            }
            let layer = s.doc().unwrap().doc.layers[0].id;
            let patch = lock_layer_patch(&mut s, layer);
            let reply = s.execute("document.patch", &patch).unwrap();
            assert!(reply.get("previewWarning").is_none(), "{at}: {reply}");
            assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview.is_none(), "{at}");
            for kind in [PointerKind::Drag, PointerKind::Up] {
                let event = PointerEvent::new(kind, before.x1 + 25.0, before.y1 + 25.0);
                let ui = s.pointer(&event, view()).unwrap();
                assert!(!ui.iter().any(|req| matches!(req, UiRequest::Status(_))), "{at}: {ui:?}");
            }
            assert!(!s.in_interaction(), "{at}");
            assert_eq!(s.transform_bounds(&[target]), Some(before), "{at}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{at}");
            assert!(s.journal.iter().skip(start).all(|(cmd, _)| cmd != "object.setBounds" && cmd != "object.transform"), "{at}");
        }
    }
}

#[test]
fn a_pen_closing_drag_leaves_a_path_open_when_a_patch_locks_it() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, _) = session(real_time);
        s.select_tool("pen", view()).unwrap();
        for (x, y) in [(300.0, 300.0), (350.0, 300.0), (350.0, 350.0)] {
            pointer(&mut s, PointerKind::Down, x, y);
            pointer(&mut s, PointerKind::Up, x, y);
        }
        let path = s.doc().unwrap().selection.objects[0];
        let closed = |s: &Session| s.doc().unwrap().doc.node(path).unwrap().path_data().unwrap().subpaths[0].closed;
        let (steps, start) = (s.doc().unwrap().history.undo.len(), s.journal.len());
        pointer(&mut s, PointerKind::Down, 300.0, 300.0);
        pointer(&mut s, PointerKind::Drag, 290.0, 320.0);
        let preview = &s.doc().unwrap().interaction.as_ref().unwrap().preview;
        assert_eq!(preview.as_ref().unwrap().0, "path.close", "{at}");
        assert_eq!(closed(&s), real_time, "{at}");
        let layer = s.doc().unwrap().doc.layers[0].id;
        let patch = lock_layer_patch(&mut s, layer);
        s.execute("document.patch", &patch).unwrap();
        assert!(!closed(&s), "{at}");
        pointer(&mut s, PointerKind::Drag, 285.0, 325.0);
        pointer(&mut s, PointerKind::Up, 285.0, 325.0);
        assert!(!closed(&s), "{at}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{at}");
        assert!(s.journal.iter().skip(start).all(|(cmd, _)| cmd != "path.close"), "{at}");
    }
}

#[test]
fn a_patch_between_a_resize_press_and_drag_leaves_the_locked_object_unchanged_on_replay() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, first, second, layer) = squares_on_two_layers(real_time);
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        let bounds = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        let before = (bounds(&s, first), bounds(&s, second));
        let corner = s.transform_bounds(&[first, second]).unwrap();
        pointer(&mut s, PointerKind::Down, corner.x1, corner.y1);
        assert!(s.in_interaction(), "{at}: the handle press started the resize");
        let patch = lock_layer_patch(&mut s, layer);
        s.execute("document.patch", &patch).unwrap();
        pointer(&mut s, PointerKind::Drag, corner.x1 + 30.0, corner.y1 + 20.0);
        pointer(&mut s, PointerKind::Up, corner.x1 + 30.0, corner.y1 + 20.0);
        let resized = bounds(&s, first);
        assert!(resized.width() > before.0.width(), "{at}");
        assert_eq!(bounds(&s, second), before.1, "{at}");
        let mut replayed = Session::new();
        replay_from(&s, 0, &mut replayed);
        assert_eq!((bounds(&replayed, first), bounds(&replayed, second)), (resized, before.1), "{at}");
        assert_eq!(replayed.doc().unwrap().selection.objects, [first], "{at}");
    }
}

#[test]
fn a_perspective_drag_keeps_moving_or_copying_the_unlocked_art() {
    use craft_geom::{Point, Vec2};
    use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};

    for real_time in [true, false] {
        for copy in [false, true] {
            let at = format!("real time {real_time}, copy {copy}");
            let (mut s, first) = vectorcraft_engine_test_support::persp_select::persp_session();
            s.prefs.real_time_drawing = real_time;
            let layer = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
            let second = s.execute("shape.rectangle", &json!({"x": 570, "y": 380, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
            s.execute("perspective.attach", &json!({"ids": [second], "plane": "right"})).unwrap();
            s.execute("select.set", &json!({"ids": [first.0, second]})).unwrap();
            s.select_tool("perspectiveSelection", view()).unwrap();

            let doc = &s.doc().unwrap().doc;
            let h = PerspectiveGrid::from_doc(doc).unwrap().homography(Plane::Right).unwrap();
            let inverse = h.inverse().unwrap();
            let first_path = doc.node(first).unwrap().path_data().unwrap().clone();
            let second_path = doc.node(NodeId(second)).unwrap().path_data().unwrap().clone();
            let mut corners = first_path.anchors().map(|(_, _, a)| inverse.apply(a.p).unwrap());
            let a = corners.next().unwrap();
            let center = corners.fold(Rect::from_points(a, a), |b, p| b.union_pt(p)).center();
            let send = |s: &mut Session, kind, dx| {
                let p = h.apply(center + Vec2::new(dx, 0.0)).unwrap();
                s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(Mods { alt: copy, ..Mods::default() }), view()).unwrap()
            };
            send(&mut s, PointerKind::Down, 0.0);
            send(&mut s, PointerKind::Drag, 30.0);
            let preview = |s: &Session| s.doc().unwrap().interaction.as_ref().unwrap().preview.clone().unwrap();
            assert_eq!(preview(&s).1["ids"].as_array().unwrap().len(), 2, "{at}");
            let patch = lock_layer_patch(&mut s, NodeId(layer));
            s.execute("document.patch", &patch).unwrap();
            send(&mut s, PointerKind::Drag, 50.0);
            assert_eq!(preview(&s).1["ids"], json!([first.0]), "{at}");
            let ui = send(&mut s, PointerKind::Up, 80.0);
            assert!(!ui.iter().any(|r| matches!(r, UiRequest::Status(_))), "{at}: {ui:?}");

            let st = s.doc().unwrap();
            assert_eq!(st.doc.node(NodeId(second)).unwrap().path_data(), Some(&second_path), "{at}");
            let ids = &st.selection.objects;
            assert_eq!(ids.len(), 1, "{at}");
            assert_eq!(ids[0] != first, copy, "{at}");
            assert_eq!(st.doc.node(first).unwrap().path_data() == Some(&first_path), copy, "{at}");
            let moved = st.doc.node(ids[0]).unwrap().path_data().unwrap();
            for ((_, _, before), (_, _, after)) in first_path.anchors().zip(moved.anchors()) {
                let offset = |p: Point| inverse.apply(p).unwrap();
                assert!((offset(after.p) - offset(before.p) - Vec2::new(80.0, 0.0)).hypot() < 1e-6, "{at}");
            }
        }
    }
}

#[test]
fn a_guide_drag_keeps_moving_art_after_its_only_guide_is_locked() {
    for real_time in [true, false] {
        let (mut s, art, _) = two_squares(real_time);
        s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
        let layer = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
        s.execute("guide.add", &json!({"vertical": true, "pos": 300})).unwrap();
        s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
        s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
        s.select_tool("selection", view()).unwrap();
        let guide = s.doc().unwrap().doc.ruler_guides()[0].id.unwrap();
        let positions = |s: &Session| {
            let doc = &s.doc().unwrap().doc;
            (doc.node(art).unwrap().geometric_bounds().unwrap().x0, doc.ruler_guide(guide).unwrap().pos)
        };
        pointer(&mut s, PointerKind::Down, 300.0, 150.0);
        pointer(&mut s, PointerKind::Drag, 320.0, 150.0);
        assert_eq!(positions(&s), (120.0, 320.0), "real time {real_time}");
        let patch = lock_layer_patch(&mut s, NodeId(layer));
        s.execute("document.patch", &patch).unwrap();
        assert_eq!(positions(&s), (120.0, 300.0), "real time {real_time}");
        pointer(&mut s, PointerKind::Drag, 335.0, 150.0);
        assert_eq!(positions(&s), (135.0, 300.0), "real time {real_time}");
        pointer(&mut s, PointerKind::Up, 345.0, 150.0);
        assert_eq!(positions(&s), (145.0, 300.0), "real time {real_time}");

        let mut replayed = Session::new();
        replay_from(&s, 0, &mut replayed);
        assert_eq!(positions(&replayed), positions(&s), "real time {real_time}");
        assert_eq!(replayed.doc().unwrap().selection, s.doc().unwrap().selection);
    }
}

#[test]
fn a_resize_refits_a_symbol_with_equal_bounds_and_a_thicker_inset_stroke() {
    use vectorcraft_tools::Action;

    for real_time in [true, false] {
        let (mut s, _) = session(real_time);
        s.execute("shape.rectangle", &json!({"x": 40, "y": 100, "width": 50, "height": 100})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("object.repeat.grid", &json!({"rows": 1, "cols": 2, "hSpacing": 0})).unwrap();
        let grid = s.doc().unwrap().selection.objects[0];
        s.execute("shape.rectangle", &json!({"x": 50, "y": 115, "width": 10, "height": 20})).unwrap();
        let inset = s.doc().unwrap().selection.objects[0];
        s.execute("object.group", &json!({"ids": [grid.0, inset.0]})).unwrap();
        let source = s.doc().unwrap().selection.objects[0];
        let patch = symbol_patch(&mut s, source);
        s.execute("document.patch", &patch).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [inset.0], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [inset.0], "weight": 10})).unwrap();
        let instance = s.execute("symbol.place", &json!({"name": "Square", "x": 230, "y": 230})).unwrap()["id"].as_u64().unwrap();
        let instance = NodeId(instance);
        s.execute("select.set", &json!({"ids": [instance.0]})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();

        let before = s.selection_page_bounds().unwrap();
        let bounds = |doc: &vectorcraft_doc::Document| [false, true].map(|visual| doc.bounds_of(&[instance], visual));
        let baseline_boxes = bounds(&s.doc().unwrap().doc);
        let width = before.width() / 5.0;
        let request = json!({"width": width, "basis": "page", "reference": 0, "proportional": true, "strokes": false});
        s.apply_actions(vec![Action::Begin("Resize".into()), Action::Preview("object.setBounds".into(), request)]).unwrap();
        let patch = symbol_patch(&mut s, source);
        let reply = s.execute("document.patch", &patch).unwrap();
        let st = s.doc().unwrap();
        assert_eq!(reply["revision"].as_u64().unwrap() < st.revision, real_time);
        let patched = &st.interaction.as_ref().unwrap().doc;
        assert_eq!(bounds(patched), baseline_boxes, "the unstretched boxes agree");
        if real_time {
            assert!((s.selection_page_bounds().unwrap().width() - width).abs() < 1e-6);
        } else {
            assert_eq!(s.selection_page_bounds(), Some(before));
        }
        s.apply_actions(vec![Action::Commit]).unwrap();
        let fitted = s.selection_page_bounds().unwrap();
        assert!((fitted.width() - width).abs() < 1e-6, "{fitted:?}");
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
        assert!(s.selection_page_bounds().unwrap().width() < fitted.width(), "the inset stroke sets the width");
    }
}

#[test]
fn a_preview_with_a_nonexistent_handle_path_is_refused() {
    use vectorcraft_tools::Action;

    for real_time in [true, false] {
        let (mut s, path, _) = two_squares(real_time);
        let before = s.doc().unwrap().doc.clone();
        let missing = before.peek_next_id();
        let params = json!({"dx": 5, "dy": 8, "handles": [
            {"id": path.0, "anchor": 0, "which": "out"},
            {"id": missing, "anchor": 0, "which": "out"}
        ]});
        let mut ui = s.apply_actions(vec![Action::Begin("Reshape".into()), Action::Preview("path.moveHandles".into(), params)]).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        ui.extend(s.apply_actions(vec![Action::Commit]).unwrap());
        assert!(ui.iter().any(|r| matches!(r, UiRequest::Status(msg) if msg.contains(&missing.to_string()))), "{ui:?}");
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn the_first_pen_preview_refuses_to_append_to_or_close_a_locked_path() {
    use vectorcraft_tools::Action;

    for real_time in [true, false] {
        for cmd in ["path.appendAnchor", "path.close"] {
            let (mut s, _) = session(real_time);
            let path = s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 150, "y2": 150})).unwrap()["id"].as_u64().unwrap();
            s.execute("object.setProps", &json!({"id": path, "locked": true})).unwrap();
            s.select_tool("pen", view()).unwrap();
            let before = s.doc().unwrap().doc.clone();
            let p = if cmd == "path.close" { json!({"id": path, "subpath": 0}) } else { json!({"id": path, "subpath": 0, "x": 180, "y": 160}) };
            let mut ui = s.apply_actions(vec![Action::Begin("Pen".into()), Action::Preview(cmd.into(), p)]).unwrap();
            assert_eq!(s.doc().unwrap().doc, before, "{cmd}");
            ui.extend(s.apply_actions(vec![Action::Commit]).unwrap());
            assert!(ui.iter().any(|r| matches!(r, UiRequest::Status(msg) if msg.contains("hidden or locked"))), "{cmd}: {ui:?}");
            assert_eq!(s.doc().unwrap().doc, before, "{cmd}");
        }
    }
}

#[test]
fn an_objects_on_path_reorder_is_dropped_when_its_target_is_locked() {
    use vectorcraft_tools::objects_on_path::MemberWidget;

    for real_time in [true, false] {
        let (mut s, member, first) = two_squares(real_time);
        s.execute("shape.rectangle", &json!({"x": 200, "y": 100, "width": 20, "height": 20})).unwrap();
        let target = s.doc().unwrap().selection.objects[0];
        let path = s.execute("shape.line", &json!({"x1": 50, "y1": 300, "x2": 350, "y2": 300})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [first.0, member.0, target.0]})).unwrap();
        let group = s.execute("object.objectsOnPath.attach", &json!({"path": path})).unwrap()["id"].as_u64().unwrap();
        let group = NodeId(group);
        s.execute("object.objectsOnPath.options", &json!({"spacing": 100})).unwrap();
        s.select_tool("selection", view()).unwrap();
        let st = s.doc().unwrap();
        let widgets = MemberWidget::all(&st.doc, &st.selection, view().zoom);
        let from = widgets.iter().find(|w| w.member == member).unwrap().at;
        let to = widgets.iter().find(|w| w.member == target).unwrap().at;
        let order = |s: &Session| {
            let rec = s.doc().unwrap().doc.node(group).unwrap().extras().objects_on_path.as_deref().unwrap();
            rec.members.iter().map(|m| m.id).collect::<Vec<_>>()
        };
        let (before, start) = (order(&s), s.journal.len());
        pointer(&mut s, PointerKind::Down, from.x, from.y);
        pointer(&mut s, PointerKind::Drag, to.x, to.y);
        let preview = s.doc().unwrap().interaction.as_ref().unwrap().preview.as_ref().unwrap();
        assert_eq!(preview.0, "object.objectsOnPath.moveMember");
        assert_eq!(preview.1["target"], target.0);
        assert_eq!(order(&s) != before, real_time);

        // A patch leaves out the target, which the shown reorder moved along the path. A command locks it.
        s.execute("object.setProps", &json!({"id": target.0, "locked": true})).unwrap();
        assert_eq!(order(&s), before);
        assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview.is_none());
        let steps = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Up, to.x, to.y);
        assert_eq!(order(&s), before);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
        assert!(!journaled(&s, start).iter().any(|cmd| cmd == "object.objectsOnPath.moveMember"));
    }
}
