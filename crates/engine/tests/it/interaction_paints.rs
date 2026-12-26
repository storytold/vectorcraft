//! Paint rollback for direct commands inside panel interactions.

use serde_json::json;
use std::sync::Arc;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

/// A new document with no creation date, so documents from separate sessions compare equal
/// whenever each was created.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600, "created": null})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

/// Defaults changed while typing are journaled independently of its replaceable text preview.
#[test]
fn new_art_during_typing_replays_in_order() {
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};

    for real_time in [true, false] {
        let mut s = session();
        s.prefs.real_time_drawing = real_time;
        s.prefs.placeholder_text = false;
        let view = ViewInfo::default();
        s.select_tool("type", view).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 100.0, 100.0), view).unwrap();
        }
        let text = s.doc().unwrap().selection.objects[0];
        s.tool_text("Pending text", view).unwrap();
        let start = s.journal.len();
        let preview = s.doc().unwrap().interaction.as_ref().unwrap().preview.as_ref().unwrap().0.clone();
        s.execute("select.all", &json!({})).unwrap();
        assert_eq!(s.journal.len(), start, "text selection is not a replayable artwork selection");
        assert!(s.in_interaction(), "Select All keeps typing pending");
        s.execute("appearance.setNewArt", &json!({"fill": {"color": "#ff0000"}})).unwrap();
        s.execute("appearance.setNewArt", &json!({"stroke": {"color": "#0000ff"}, "weight": 3})).unwrap();
        assert!(s.in_interaction(), "defaults leave typing pending");
        assert_eq!(s.journal.len(), start + 2, "both accepted default edits are journaled immediately");
        s.keep_typing().unwrap();
        let vectorcraft_doc::NodeKind::Text(typed) = &s.doc().unwrap().doc.node(text).unwrap().kind else { panic!("expected text") };
        assert_eq!(typed.plain_text(), "Pending text", "real time {real_time}: the typing is kept");

        let mut replay = Session::new();
        for (id, params) in &s.journal {
            replay.replay(id, params).unwrap();
        }
        assert_eq!(replay.new_art(), s.new_art(), "real time {real_time}: replay keeps the new-art defaults");
        assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "real time {real_time}: replay keeps the typed artwork");
        let commands: Vec<_> = s.journal.iter().skip(start).map(|(id, _)| id.as_str()).collect();
        assert_eq!(commands, ["appearance.setNewArt", "appearance.setNewArt", preview.as_str()], "accepted defaults precede the typing commit");

        // Find Objects is journaled only when it selects. It must also keep the typing in progress.
        s.tool_text("More text", view).unwrap();
        let start = s.journal.len();
        let found = s.execute("document.find", &json!({"kind": "type", "select": true})).unwrap();
        assert_eq!(found["selected"], 1, "the query selects the type object");
        s.keep_typing().unwrap();
        let commands: Vec<_> = s.journal.iter().skip(start).map(|(id, _)| id.as_str()).collect();
        assert_eq!(commands, ["document.find", preview.as_str()], "a selecting query precedes the typing commit");
        let mut replay = Session::new();
        for (id, params) in &s.journal {
            replay.replay(id, params).unwrap();
        }
        assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "real time {real_time}: a selecting query keeps typed artwork");
        assert_eq!(replay.doc().unwrap().selection, s.doc().unwrap().selection, "the selecting query replays its selection");
    }
}

/// Direct paint edits belong to the interaction even before its first preview.
#[test]
fn direct_interaction_defaults_restore_on_rollback() {
    for basic in [true, false] {
        for selected in [false, true] {
            for ending in ["cancel", "replace", "failed preview", "commit"] {
                let mut s = session();
                s.prefs.new_art_basic = basic;
                if selected {
                    rect(&mut s, 10.0, 10.0, 40.0, 40.0);
                }
                s.execute("paint.setFill", &json!({"color": "#0000ff", "defaultsOnly": true})).unwrap();
                let before = s.paint.clone();
                s.begin_interaction("Fill").unwrap();
                s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
                let changed = s.paint.fill.clone();
                assert_ne!(changed, before.fill);
                assert!(s.execute("paint.setFill", &json!({"color": "invalid", "defaultsOnly": true})).is_err());
                assert_eq!(s.paint.fill, changed, "a refused direct edit preserves the preceding edit");
                match ending {
                    "replace" => {
                        s.preview("paint.setStroke", &json!({"color": "#00ff00", "defaultsOnly": true})).unwrap();
                        assert_eq!(s.paint.fill, before.fill, "replacement discards the direct fill");
                        s.cancel_interaction().unwrap();
                    }
                    "failed preview" => {
                        assert!(s.preview("object.move", &json!({"dx": "invalid"})).is_err());
                        assert_eq!(s.paint.fill, before.fill, "a failed replacement discards the direct fill");
                        s.commit_interaction().unwrap();
                    }
                    "commit" => s.commit_interaction().unwrap(),
                    _ => s.cancel_interaction().unwrap(),
                }
                assert_eq!(s.paint.fill, if ending == "commit" { changed } else { before.fill }, "{basic} {selected} {ending}");
            }
        }
    }
}

/// Selection inheritance after a direct command is tentative when the interaction began empty.
#[test]
fn direct_interaction_inherited_paints_restore_on_rollback() {
    for basic in [true, false] {
        for ending in ["cancel", "replace", "failed preview", "commit"] {
            let mut s = session();
            s.prefs.new_art_basic = basic;
            s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
            let red = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
            s.execute("select.none", &json!({})).unwrap();
            s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
            let before = s.paint.clone();
            s.begin_interaction("Select").unwrap();
            s.execute("select.set", &json!({"ids": [red.0]})).unwrap();
            let changed = s.paint.fill.clone();
            assert_ne!(changed, before.fill);
            match ending {
                "replace" => {
                    s.preview("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
                    assert_eq!(s.paint.fill, if basic { changed.clone() } else { before.fill.clone() }, "replacement follows the preference");
                    s.cancel_interaction().unwrap();
                }
                "failed preview" => {
                    assert!(s.preview("paint.setStroke", &json!({"color": "invalid"})).is_err());
                    assert_eq!(s.paint.fill, if basic { changed.clone() } else { before.fill.clone() }, "failure follows the preference");
                    s.commit_interaction().unwrap();
                }
                "commit" => s.commit_interaction().unwrap(),
                _ => s.cancel_interaction().unwrap(),
            }
            assert_eq!(s.paint.fill, if ending == "commit" || basic { changed } else { before.fill }, "{basic} {ending}");
        }
    }
}

/// A failed preview's inherited-paint marker must not erase a later accepted direct edit.
#[test]
fn direct_interaction_after_failed_inherited_preview_keeps_paints() {
    for (cancel, direct) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut s = session();
        s.prefs.new_art_basic = false;
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let red = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
        s.execute("select.none", &json!({})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        let before = s.paint.clone();
        s.begin_interaction("Fill").unwrap();
        s.preview("select.set", &json!({"ids": [red.0]})).unwrap();
        assert_ne!(s.paint.fill, before.fill, "the preview inherits the selected paint");
        assert!(s.preview("object.move", &json!({"dx": "invalid"})).is_err());
        assert_eq!(s.paint.fill, before.fill, "failure restores the baseline paints");
        if direct {
            s.execute("paint.setFill", &json!({"color": "#00ff00", "defaultsOnly": true})).unwrap();
        }
        let changed = s.paint.fill.clone();
        if direct {
            assert_ne!(changed, before.fill);
        }
        if cancel {
            s.cancel_interaction().unwrap();
        } else {
            s.commit_interaction().unwrap();
        }
        assert_eq!(s.paint.fill, if cancel { before.fill } else { changed }, "the terminal event decides the direct edit's fate");
    }
}

/// Scope rollback restores tentative defaults without bringing back the preview's obsolete document.
#[test]
fn direct_interaction_scope_restores_tentative_paints() {
    for joined in [false, true] {
        for ending in ["cancel", "accept", "failed preview"] {
            let mut s = session();
            s.prefs.new_art_basic = true;
            rect(&mut s, 10.0, 10.0, 40.0, 40.0);
            let original = s.doc().unwrap().doc.clone();
            let paint = s.paint.clone();
            if joined {
                s.begin_undo_group();
            }
            let scope = s.begin_undo_scope().unwrap();
            s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
            s.begin_interaction("Fill").unwrap();
            s.execute("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
            assert_ne!(s.paint.fill, paint.fill, "the preview changes the new-art fill");
            if ending == "failed preview" {
                assert!(s.preview("paint.setFill", &json!({"color": "invalid", "defaultsOnly": true})).is_err());
            }
            let identity = Arc::downgrade(&s.doc().unwrap().interaction.as_ref().unwrap().selection);
            s.end_undo_scope(scope, ending != "accept");
            if ending == "accept" {
                assert!(s.in_interaction(), "accepting the scope leaves the preview open");
                assert!(!s.doc().unwrap().was_canceled(&identity), "accepting records no cancellation");
                assert_ne!(s.paint.fill, paint.fill, "accepting keeps its tentative paint");
            } else {
                assert!(!s.in_interaction(), "canceling the scope discards its obsolete preview");
                let state = s.doc().unwrap();
                assert!(state.was_canceled(&identity), "scope rollback records the discarded preview's cancellation");
                assert_eq!(state.canceled_paints(&identity), Some((&paint.fill, &paint.stroke)), "the record retains the starting paints");
                assert_eq!(s.doc().unwrap().doc, original, "the scope baseline stays restored");
                assert_eq!(s.paint.fill, paint.fill, "scope cancellation restores the tentative fill");
            }
            s.cancel_interaction().unwrap();
            assert!(s.doc().unwrap().was_canceled(&identity), "the final cancel keeps the cancellation identity");
            assert_eq!(s.paint.fill, paint.fill, "a late cancel keeps the original fill");
            if joined {
                s.end_undo_group(false);
            }
        }
    }
}

/// Direct-only color-mode edits must accept the same new-art conversion as their replay.
#[test]
fn direct_interaction_color_mode_converts_on_commit_only() {
    for command in ["file.documentColorMode", "object.convertDocumentColorMode"] {
        for ending in ["commit", "cancel", "replace", "failed preview", "mode only"] {
            let setup = || {
                let mut s = session();
                s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
                s.execute("paint.setStroke", &json!({"color": "#123456"})).unwrap();
                let mut appearance = s.new_art();
                appearance.effects.push(vectorcraft_doc::Effect {
                    id: "stylize.dropShadow".into(),
                    params: json!({"color": "#d37a42"}),
                    visible: true,
                });
                s.paint.appearance = Some(appearance);
                s
            };
            let mut s = setup();
            let before = s.paint.clone();
            let depth = s.doc().unwrap().history.undo.len();
            let params = json!({"mode": "cmyk", "grays": "black", "convert": ending != "mode only"});
            let mut expected = setup();
            expected.execute(command, &params).unwrap();
            let after = expected.paint.clone();
            let journal = s.journal_for_action(0).len();
            s.begin_interaction("Document Color Mode").unwrap();
            s.execute(command, &params).unwrap();
            assert_eq!(s.paint, before, "direct conversion remains deferred until commit");
            match ending {
                "cancel" => s.cancel_interaction().unwrap(),
                "replace" => {
                    s.preview(command, &json!({"mode": "rgb"})).unwrap();
                    s.commit_interaction().unwrap();
                }
                "failed preview" => {
                    assert!(s.preview(command, &json!({"mode": "invalid"})).is_err());
                    s.commit_interaction().unwrap();
                }
                _ => s.commit_interaction().unwrap(),
            }
            let kept = matches!(ending, "commit" | "mode only");
            assert_eq!(s.paint, if kept { after.clone() } else { before.clone() }, "{command}: {ending}");
            assert_eq!(s.doc().unwrap().doc.color_mode, if kept { vectorcraft_doc::ColorMode::Cmyk } else { vectorcraft_doc::ColorMode::Rgb });
            assert_eq!(s.doc().unwrap().history.undo.len(), depth + usize::from(kept));
            if kept {
                let mut replay = setup();
                for (id, params) in s.journal_for_action(journal) {
                    replay.replay(&id, &params).unwrap();
                }
                assert_eq!(s.paint, replay.paint, "committed new-art paints match journal replay");
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(s.paint, before, "Undo restores the exact original paints");
                s.execute("edit.redo", &json!({})).unwrap();
                assert_eq!(s.paint, after, "Redo restores converted paints");
                s.commit_interaction().unwrap();
                assert_eq!(s.paint, after, "a second commit cannot convert twice");
            }
        }
    }
}

/// Standalone replay clears a preceding command's defaults-only inheritance guard.
#[test]
fn standalone_batch_paints_reset_defaults_only_per_step() {
    for basic in [false, true] {
        for paint in ["paint.setFill", "paint.setStroke"] {
            for moved in [false, true] {
                let setup = || {
                    let mut s = session();
                    s.prefs.new_art_basic = basic;
                    s.execute(paint, &json!({"color": "#ff0000"})).unwrap();
                    rect(&mut s, 10.0, 10.0, 40.0, 40.0);
                    s
                };
                let mut steps = vec![json!({"command": paint, "params": {"color": "#0000ff", "defaultsOnly": true}, "standalonePaints": true})];
                if moved {
                    steps.push(json!({"command": "object.move", "params": {"dx": 10, "dy": 0}, "standalonePaints": true}));
                }
                let mut expected = setup();
                for step in &steps {
                    expected.execute(step["command"].as_str().unwrap(), &step["params"]).unwrap();
                }
                let mut actual = setup();
                actual.execute("command.batch", &json!({"commands": steps})).unwrap();
                assert_eq!(actual.paint, expected.paint, "{basic} {paint} moved={moved}: defaults before drawing");
                rect(&mut actual, 100.0, 10.0, 40.0, 40.0);
                rect(&mut expected, 100.0, 10.0, 40.0, 40.0);
                assert_eq!(actual.doc().unwrap().doc, expected.doc().unwrap().doc, "standalone replay creates the same artwork");

                // Ordinary batch steps keep their shared defaults-only guard across the move.
                let mut ordinary = setup();
                for step in &mut steps {
                    step["standalonePaints"] = json!(false);
                }
                ordinary.execute("command.batch", &json!({"commands": steps})).unwrap();
                let mut defaults = setup();
                defaults.execute(paint, &json!({"color": "#0000ff", "defaultsOnly": true})).unwrap();
                assert_eq!(ordinary.paint, defaults.paint, "ordinary batch preserves explicit defaults");

                // A failed marked step restores both the artwork and paint defaults.
                let mut failed = setup();
                let before_doc = failed.doc().unwrap().doc.clone();
                let before_paint = failed.paint.clone();
                for step in &mut steps {
                    step["standalonePaints"] = json!(true);
                }
                steps.push(json!({"command": "object.move", "params": {"dx": "invalid"}, "standalonePaints": true}));
                assert!(failed.execute("command.batch", &json!({"commands": steps})).is_err());
                assert_eq!(failed.doc().unwrap().doc, before_doc);
                assert_eq!(failed.paint, before_paint);
                failed.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
                let mut recovered = setup();
                recovered.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
                assert_eq!(failed.paint, recovered.paint, "a failed batch cannot suppress later inheritance");
            }
        }
    }
}
