//! A command run from outside the tool (a panel, a menu item, an automation client) while a tool's drag is
//! in progress is a step of its own, before the drag's: the drag's next preview, its release and
//! Escape keep the command's edit, and the release still draws what the drag drew, with Real-time
//! Drawing on and off.

use serde_json::json;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

include!("support/interaction_commands.rs");

/// A drag that settles typing whose preview left the document as it was still owns the interaction
/// it begins: a command run during the drag is a step of its own, and the drag's next preview keeps
/// its edit.
#[test]
fn a_command_during_a_drag_that_settled_unchanged_typing_is_a_step_of_its_own() {
    for real_time in [true, false] {
        let at = format!("real time {real_time}");
        let (mut s, other) = session(real_time);
        s.begin_interaction("Typing").unwrap();
        // A preview that fails when settling applies it, so settling leaves the document as it was.
        s.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("test.noSuchCommand".into(), json!({})));
        assert!(crate::cmd::typing_in_progress(&s), "{at}: typing is in progress");
        let (steps, start) = (s.doc().unwrap().history.undo.len(), s.journal.len());
        pointer(&mut s, PointerKind::Down, 100.0, 100.0);
        pointer(&mut s, PointerKind::Drag, 150.0, 150.0);
        assert!(!crate::cmd::typing_in_progress(&s), "{at}: the drag settles the typing");
        s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        pointer(&mut s, PointerKind::Drag, 200.0, 180.0);
        assert!(!visible(&s, other), "{at}: the drag's next preview keeps the command's edit");
        pointer(&mut s, PointerKind::Up, 200.0, 180.0);
        assert!(!visible(&s, other), "{at}: the release keeps the command's edit");
        assert_eq!(objects(&s), 2, "{at}: the release draws the rectangle");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "{at}: the command and the drag are a step each");
        assert_eq!(journaled(&s, start), ["object.hide", "shape.rectangle"], "{at}");
    }
}

/// A command run while a panel field previews as a dialog does is a step of its own: the field's preview shows again on
/// top of it at once, without counting as another caller's preview, and a dialog's preview waits for its next pass. A
/// dialog's preview that a panel's live drag joined (which keeps it on a document switch) is still a dialog's preview.
#[test]
fn a_panel_fields_preview_shows_again_after_a_command_from_outside_it() {
    for field in [true, false] {
        let (mut s, target, other) = two_squares(true);
        let steps = s.doc().unwrap().history.undo.len();
        let x = |s: &Session| s.doc().unwrap().doc.bounds_of(&[target], false).unwrap().x0;
        s.begin_interaction("Move").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        it.dialog = true;
        it.keep_on_switch = true;
        it.field_preview = field;
        s.preview("object.move", &json!({"ids": [target.0], "dx": 5, "dy": 0})).unwrap();
        assert_eq!(s.field_preview_open(), field, "field {field}: only a field's gesture is a field preview");
        let count = s.preview_count();
        s.execute("object.hide", &json!({"ids": [other.0]})).unwrap();
        assert!(!visible(&s, other), "field {field}: the command hides the object");
        assert!((x(&s) - if field { 105.0 } else { 100.0 }).abs() < 1e-9, "field {field}: the square is at {}", x(&s));
        assert_eq!(s.preview_count(), count, "field {field}");
        s.cancel_interaction().unwrap();
        assert!((x(&s) - 100.0).abs() < 1e-9, "field {field}: the cancel takes the move back");
        assert!(!visible(&s, other), "field {field}: and leaves the command's edit");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "field {field}");
    }
}

#[test]
fn replaying_a_committed_transform_keeps_its_direct_perspective_repeat() {
    use super::persp_select::{persp_session, plane_pts};
    use vectorcraft_tools::distort::perspective::Plane;

    let (mut session, projected) = persp_session();
    let loose = session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].clone();
    let params = json!({"ids": [projected.0], "matrix": [1, 0, 0, 1, 7, 0]});
    let mut batch = json!({"commands": [
        {"command": "object.transform", "params": {"ids": [loose], "matrix": [1, 0, 0, 1, 20, 0]}},
        {"command": "perspective.transform", "params": params}
    ]});
    batch[crate::cmd::fileio::REPEAT_COMMITTED_TRANSFORM] = json!(true);
    session.replay("command.batch", &batch).unwrap();

    session.execute("select.set", &json!({"ids": [projected.0]})).unwrap();
    let before = plane_pts(&session, projected, Plane::Right, 0.0);
    session.execute("object.transformAgain", &json!({})).unwrap();
    for (old, new) in before.iter().zip(plane_pts(&session, projected, Plane::Right, 0.0)) {
        let moved = new - *old;
        assert!((moved.x - 7.0).abs() < 1e-6 && moved.y.abs() < 1e-6, "{moved:?}");
    }
}

/// Selecting symbol instances during a Character field preview ends the Type edit when its frame is deselected.
#[test]
fn selecting_symbol_instances_during_a_panel_fields_preview_ends_the_type_edit() {
    let (mut s, rect) = session(true);
    let instance = s.execute("symbol.new", &json!({"name": "Dot", "ids": [rect.0]})).unwrap()["id"].as_u64().unwrap();
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.select_tool("type", view()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
    s.begin_interaction("Character").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    it.dialog = true;
    it.keep_on_switch = true;
    it.field_preview = true;
    s.preview("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 2, "size": 20})).unwrap();
    assert_eq!(s.tool_options()["editing"], json!(id));

    s.execute("symbol.selectInstances", &json!({"name": "Dot"})).unwrap();
    assert!(s.field_preview_open());
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [NodeId(instance)]);
    assert_eq!(s.tool_options()["editing"], serde_json::Value::Null);
}

/// Saving during an unmarked preview writes the confirmed art and keeps both tentative moves on show.
/// Cancel restores the saved snapshot, and a replay writes the same bytes and restores the same document.
#[test]
fn saving_an_unmarked_preview_keeps_the_edits_made_inside_it_until_cancel() {
    let dir = vectorcraft_testkit::TempDir::new("live-preview-save-inside-edit");
    let path = dir.join("drawing.vectorcraft");
    let (mut s, target, other) = two_squares(true);
    let original = s.doc().unwrap().doc.clone();
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();

    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
    s.execute("object.move", &json!({"ids": [other.0], "dx": 10, "dy": 5})).unwrap();
    let shown = s.doc().unwrap().doc.clone();
    let buffered = s.doc().unwrap().interaction.as_ref().unwrap().preview_commands.clone();
    assert_ne!(shown.node(target), original.node(target));
    assert_ne!(shown.node(other), original.node(other));
    let params = json!({"path": path.to_string_lossy(), "modified": 2_000_000_100, "pdfCompatible": false, "preview": false});
    s.execute("file.saveAs", &params).unwrap();

    let bytes = std::fs::read(&path).unwrap();
    let written = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(written.node(target), original.node(target));
    assert_eq!(written.node(other), original.node(other));
    assert_eq!(written.metadata.modified, Some(2_000_000_100));
    let st = s.doc().unwrap();
    assert_eq!(st.doc.node(target), shown.node(target));
    assert_eq!(st.doc.node(other), shown.node(other));
    assert_eq!(st.doc.metadata, written.metadata);
    assert_eq!(st.interaction.as_ref().unwrap().preview_commands, buffered);

    s.discard_dialog_preview().unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.doc.node(target), original.node(target));
    assert_eq!(st.doc.node(other), original.node(other));
    assert_eq!(st.doc.metadata, written.metadata);
    assert!(!st.is_dirty());
    std::fs::remove_file(&path).unwrap();
    replay_from(&s, start, &mut replayed);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(replayed.doc().unwrap().doc, st.doc);
    assert!(!replayed.doc().unwrap().is_dirty());
}

/// A committed preview records the export destination in its action while journal replay writes the export before the save.
#[test]
fn a_committed_preview_keeps_the_export_step_in_its_action() {
    let dir = vectorcraft_testkit::TempDir::new("preview-action-export");
    let path = dir.join("drawing.svg");
    let (mut s, target, _) = two_squares(true);
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();

    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
    s.execute("document.exportSelection", &json!({"path": path})).unwrap();
    let exported = std::fs::read(&path).unwrap();
    s.execute("file.saveAs", &json!({"path": path, "modified": 2_000_000_100})).unwrap();
    let saved = std::fs::read(&path).unwrap();
    assert_ne!(exported, saved);
    s.commit_interaction().unwrap();

    let action = s.journal_for_action(start);
    let (_, batch) = action.iter().find(|(id, _)| id == "command.batch").unwrap();
    let step = batch["commands"].as_array().unwrap().iter().find(|step| step["command"] == "document.exportSelection").unwrap();
    assert_eq!(step["params"]["path"], json!(path));
    assert!(step.get(crate::cmd::fileio::PREVIEW_OUTPUT_RECORDED).is_none());

    std::fs::remove_file(&path).unwrap();
    let (id, params) = s.journal.get(start).unwrap();
    replayed.replay(id, params).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), exported);
    replay_from(&s, start + 1, &mut replayed);
    assert_eq!(std::fs::read(&path).unwrap(), saved);
}

/// A committed preview keeps export settings and records the destination for action playback.
/// Journal replay writes the exported file before the later save.
#[test]
fn a_save_replays_after_a_screen_export_and_keeps_its_settings_on_commit() {
    let dir = vectorcraft_testkit::TempDir::new("preview-screen-export-before-save");
    let (mut s, target, _) = two_squares(true);
    let mut replayed = Session::new();
    replay_from(&s, 0, &mut replayed);
    let start = s.journal.len();

    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"ids": [target.0], "dx": 37, "dy": 0})).unwrap();
    let folder = dir.join("export");
    let exported = s.execute("document.exportForScreens", &json!({"folder": folder, "formats": [{"format": "svg"}]})).unwrap();
    let path = exported["files"][0].as_str().unwrap();
    let exported_bytes = std::fs::read(path).unwrap();
    s.execute("file.saveAs", &json!({"path": path, "modified": 2_000_000_100})).unwrap();
    let saved = std::fs::read(path).unwrap();
    assert_ne!(exported_bytes, saved);
    s.commit_interaction().unwrap();

    let action = s.journal_for_action(start);
    let (_, batch) = action.iter().find(|(id, _)| id == "command.batch").unwrap();
    let step = batch["commands"].as_array().unwrap().iter().find(|step| step["command"] == "document.exportForScreens").unwrap();
    assert_eq!(step["params"]["folder"], json!(folder));
    assert!(step["params"].get(crate::cmd::fileio::SCREEN_EXPORT_REMEMBER_ONLY).is_none());

    std::fs::remove_file(path).unwrap();
    replay_from(&s, start, &mut replayed);
    assert_eq!(std::fs::read(path).unwrap(), saved);
    assert_eq!(replayed.doc().unwrap().doc.export_settings, s.doc().unwrap().doc.export_settings);
}

/// A click that took off a preview and started no edit, followed by choosing the Type tool, leaves later typing
/// available for the next dialog to keep.
#[test]
fn a_click_without_an_edit_does_not_suspend_the_next_dialog_during_typing() {
    let (mut s, _, _) = two_squares(true);
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Hello", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.select_tool("selection", view()).unwrap();
    s.begin_interaction("Fill Color").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    assert!(s.preview("paint.setFill", &json!({"color": true})).is_err());

    pointer(&mut s, PointerKind::Down, 200.0, 200.0);
    assert!(s.dialog_preview_suspended());
    pointer(&mut s, PointerKind::Up, 200.0, 200.0);
    assert!(!s.in_interaction());

    s.select_tool("type", view()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 5, "caret": 5}));
    s.tool_text("!", view()).unwrap();
    assert!(crate::cmd::typing_in_progress(&s));
    assert!(!s.dialog_preview_suspended(), "the next dialog can keep the typing before it previews");
}

#[test]
fn typing_after_an_outside_edit_uses_the_caret_from_before_the_preview() {
    let (mut s, a, b) = long_two_frame_story();
    let other = s.execute("shape.rectangle", &json!({"x": 10, "y": 350, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    let mut expected = plain_text(&s, a) + &plain_text(&s, b);
    expected.insert(plain_text(&s, a).len() + 1, 'X');
    edit_frame_at(&mut s, b, 1);
    s.begin_interaction("Format").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview) = (true, true);
    s.preview("text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap();
    assert!(text_place(&s).2 > 1, "the preview moves the caret within its frame");

    // A rename leaves the selection, so the Type tool still edits its frame.
    s.execute("layer.setProps", &json!({"id": other, "name": "Other"})).unwrap();
    let it = s.doc().unwrap().interaction.as_ref().unwrap();
    assert!(it.dialog && it.preview.is_none());
    assert!(it.text_place.is_none());
    assert_eq!(text_place(&s), (b, 1, 1));

    s.tool_typed_text("X", view()).unwrap();
    s.keep_typing().unwrap();
    assert_eq!(plain_text(&s, a) + &plain_text(&s, b), expected);
}

#[test]
fn an_outside_no_op_keeps_a_shown_range_that_spans_two_base_frames() {
    let (mut s, a, b) = two_frame_story();
    edit_frame_at(&mut s, a, 2);
    preview_tight_leading(&mut s, a, b, 20);
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.set_tool_option("select", &json!({"start": 8, "end": 2}));
    let story = s.preview_text_place().unwrap();

    s.outside_interaction("layer.setProps", &json!({}), |_| Ok(json!({}))).unwrap();
    assert_eq!(s.preview_text_place(), Some(story));
    assert_eq!(text_place(&s), (a, 8, 2));
}

#[test]
fn an_outside_command_that_moves_the_range_uses_its_own_document() {
    let (mut s, a, b) = dialog_fill_selection();
    s.begin_interaction("Format").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (it.dialog, it.dialog_preview) = (true, true);
    s.preview("text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap();
    assert!(text_place(&s).1 > 1);

    s.outside_interaction("layer.setProps", &json!({}), |s| {
        s.edit("Rename", |doc, _| {
            doc.node_mut(NodeId(b)).unwrap().name = Some("Second".into());
            Ok(())
        })?;
        s.set_tool_option("select", &json!({"start": 2, "end": 3}));
        Ok(json!({}))
    })
    .unwrap();
    assert_eq!(text_place(&s), (b, 2, 3));
}

#[test]
fn a_grid_change_during_an_interaction_advances_its_baseline_revision() {
    let (mut s, _) = session(true);
    s.begin_interaction("Grid").unwrap();
    let revision = s.doc().unwrap().interaction.as_ref().unwrap().revision;
    crate::cmd::distortcmds::silent(&mut s, |grid| grid.visible = !grid.visible).unwrap();
    let st = s.doc().unwrap();
    let it = st.interaction.as_ref().unwrap();
    assert!(it.revision > revision, "a direct baseline change advances its revision");
    let shown = |d: &vectorcraft_doc::Document| crate::cmd::distortcmds::grid_of(d).unwrap().visible;
    assert_eq!(shown(&it.doc), shown(&st.doc));
}

/// Locking the grid while another cell size is previewed: Cancel keeps the lock and brings back the cell size.
#[test]
fn canceling_a_previewed_grid_keeps_only_the_view_change() {
    let (mut s, _) = session(true);
    let grid = |s: &Session| crate::cmd::distortcmds::grid_of(&s.doc().unwrap().doc).unwrap();
    let before = grid(&s);
    s.begin_interaction("Grid").unwrap();
    s.preview("perspective.grid.set", &json!({"cell": before.cell + 10.0})).unwrap();
    crate::cmd::distortcmds::silent(&mut s, |grid| grid.locked = !before.locked).unwrap();
    s.cancel_interaction().unwrap();
    let after = grid(&s);
    assert_eq!((after.cell, after.locked), (before.cell, !before.locked));
}

/// A view change while a new grid is previewed leaves the grid that can't be read in the document that
/// Cancel goes back to.
#[test]
fn canceling_a_previewed_grid_brings_back_one_that_cannot_be_read() {
    use vectorcraft_tools::distort::perspective::DOC_KEY;

    let (mut s, _) = session(true);
    let stored = json!({"plane": "ceiling"});
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).unknown.insert(DOC_KEY.into(), stored.clone());
    s.begin_interaction("Grid").unwrap();
    s.preview("perspective.grid.preset", &json!({"kind": 1})).unwrap();
    crate::cmd::distortcmds::silent(&mut s, |grid| grid.locked = true).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(s.doc().unwrap().doc.unknown[DOC_KEY], stored);
}

#[test]
fn leaving_perspective_type_editing_during_an_interaction_advances_its_baseline_revision() {
    let (mut s, _) = crate::tests_persp_select::persp_session();
    let r = s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    s.execute("perspective.editText", &json!({"id": id.0})).unwrap();
    s.begin_interaction("Edit").unwrap();
    let it = s.doc().unwrap().interaction.as_ref().unwrap();
    let revision = it.revision;
    let text = it.doc.node(id).unwrap();
    assert!(text.extras().perspective.as_deref().unwrap().editing, "the baseline starts in Edit Text mode");
    assert!(text.projection().is_none(), "the baseline text is flat while editing");
    crate::cmd::distortcmds::finish_edit_text(s.doc_mut().unwrap(), id);
    let st = s.doc().unwrap();
    let it = st.interaction.as_ref().unwrap();
    let text = it.doc.node(id).unwrap();
    assert!(!text.extras().perspective.as_deref().unwrap().editing, "the baseline leaves Edit Text mode");
    assert!(text.projection().is_some(), "the baseline text is projected again");
    assert!(it.revision > revision, "leaving Edit Text advances the baseline revision");
    assert_eq!(it.revision, st.revision, "the baseline revision is the document's new revision");
}
