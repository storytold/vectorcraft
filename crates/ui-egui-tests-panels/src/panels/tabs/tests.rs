use super::*;
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/panels/tabs/tests.rs");

#[test]
fn reset_panels_keep_a_tabs_x_wheel_as_a_separate_undo_step() {
    for panel_name in ["character", "paragraph"] {
        let (mut panel, id) = stops_panel(&[30.0], 0);
        panel.app().run("text.setFormat", json!({"id": id, "underline": true, "spaceBefore": 8})).unwrap();
        let before = panel.app().session.active().unwrap().doc.clone();
        let steps = undo_steps(&panel.app());
        panel.wheel_field("X:", 1);
        assert_eq!(led_stops(&panel, id), led(&[(31.0, "a")]));
        assert_eq!(undo_steps(&panel.app()), steps);
        let moved = panel.app().session.active().unwrap().doc.clone();

        panel.app().run(&format!("ui.{panel_name}.reset"), json!({})).unwrap();
        assert_eq!(undo_steps(&panel.app()), steps + 2, "{panel_name}: the tab move and reset have separate undo steps");
        let reset = panel.app().session.active().unwrap().doc.clone();
        panel.end_wheel();
        assert_eq!(panel.app().session.active().unwrap().doc, reset, "{panel_name}: the wheel's release leaves the reset in place");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc, moved);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc, before);
    }
}

/// A wheel run over X moves the picked stop at each notch, past a neighbor that keeps its place, also after the two met.
/// The panel shows the moving stop, which stays picked after the run, and the run is one undo step.
#[test]
fn a_wheel_run_on_x_moves_the_picked_stop_past_its_neighbor_as_it_turns() {
    use craft::ui::contract::Role;
    let (mut panel, id) = stops_panel(&[30.0, 32.0], 0);
    let before = undo_steps(&panel.app());
    panel.wheel_field("X:", 1);
    assert_eq!(led_stops(&panel, id), led(&[(31.0, "a"), (32.0, "b")]), "the first notch shows");
    panel.wheel_on("X:", 1);
    assert_eq!(led_stops(&panel, id).len(), 1, "the two stops meet at 32 pt");
    panel.wheel_on("X:", 2);
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (34.0, "a")]), "the neighbor is back in its place");
    assert_eq!(panel.value_role("Leader:", Role::TEXT_INPUT).as_deref(), Some("a"), "the panel shows the moving stop");
    let revision = panel.app().session.active().unwrap().revision;
    panel.frame();
    panel.frame();
    assert_eq!(panel.app().session.active().unwrap().revision, revision, "a still pointer changes nothing");
    assert_eq!(undo_steps(&panel.app()), before, "the run is not over");
    panel.end_wheel();
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (34.0, "a")]));
    let finished = {
        let app = panel.app();
        (undo_steps(&app), app.ui.tabs_stop())
    };
    assert_eq!(finished, (before + 1, 1), "one undo step, the moved stop picked");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(led_stops(&panel, id), led(&[(30.0, "a"), (32.0, "b")]));
}

/// The text follows a value as it is typed in X. Escape and an emptied field put the stop back with no undo step and keep
/// it picked, and Enter keeps the typed position as one undo step.
#[test]
fn typing_in_x_moves_the_picked_stop_as_it_is_typed() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut panel, id) = stops_panel(&[30.0, 50.0], 0);
    let before = undo_steps(&panel.app());
    let at_first = led(&[(30.0, "a"), (50.0, "b")]);
    let moved = led(&[(50.0, "b"), (70.0, "a")]);
    for (clears, end, stops, steps, picked) in
        [(false, Key::Escape, &at_first, before, 0), (true, Key::Enter, &at_first, before, 0), (false, Key::Enter, &moved, before + 1, 1)]
    {
        draft(&mut panel, "X:", Role::SPIN_BUTTON, "70");
        assert_eq!((led_stops(&panel, id), undo_steps(&panel.app())), (moved.clone(), before), "the typed position shows");
        if clears {
            panel.key(Key::A, Modifiers::COMMAND);
            panel.key(Key::Backspace, Modifiers::NONE);
        }
        panel.key(end, Modifiers::NONE);
        assert_eq!((&led_stops(&panel, id), undo_steps(&panel.app())), (stops, steps), "{end:?}, emptied: {clears}");
        assert_eq!(panel.app().ui.tabs_stop(), picked, "{end:?}, emptied: {clears}");
        assert!(!panel.app().session.in_interaction(), "{end:?}, emptied: {clears}: no preview is open");
    }
}

/// A format command changes the stops during the X preview and shares its Undo step. The old draft cannot overwrite the new stops.
#[test]
fn an_x_draft_does_not_replace_stops_changed_by_a_format_command() {
    use craft::ui::contract::Role;
    let (app, ids) = decimal_stops_app(2, &[40.0]);
    let before = stops_of(&app, ids[1]);
    let depth = undo_steps(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    draft(&mut panel, "X:", Role::SPIN_BUTTON, "70");
    let mut previewed = before.clone();
    previewed[0].0 = 70.0;
    assert_eq!(stops_of(&panel.app(), ids[0]), previewed, "X previews on input");
    assert_eq!(stops_of(&panel.app(), ids[1]), before);
    panel.app().run("text.tabs.set", json!({"stops": [{"position": 80, "align": "decimal", "leader": "-"}]})).unwrap();
    let changed = stops_of(&panel.app(), ids[0]);
    assert_eq!(changed, vec![(80.0, "-".to_string(), '.')]);
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(stops_of(&panel.app(), ids[0]), changed, "the stale X draft does not replace the command");
    assert_eq!(stops_of(&panel.app(), ids[1]), before);
    assert_eq!(undo_steps(&panel.app()), depth + 1, "the preview and format command share one Undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(stops_of(&panel.app(), ids[0]), before, "Undo restores the original target's stops");
    assert_eq!(stops_of(&panel.app(), ids[1]), before, "Undo leaves the other target's stops at their original values");

    let mut fresh = before.clone();
    fresh[0].0 = 60.0;
    draft(&mut panel, "X:", Role::SPIN_BUTTON, "60");
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(stops_of(&panel.app(), ids[0]), fresh, "a fresh X edit applies after Undo");
    assert_eq!(stops_of(&panel.app(), ids[1]), before);
}

/// A wheel run over X in a paragraph with no stops adds one stop at its first notch and moves it.
#[test]
fn a_wheel_run_on_x_without_stops_adds_one_stop() {
    let (mut panel, id) = stops_panel(&[], 0);
    let before = undo_steps(&panel.app());
    panel.wheel_field("X:", 2);
    let shown = led_stops(&panel, id);
    assert!(shown.len() == 1 && shown[0].0 > 0.0, "the stop shows before the run ends: {shown:?}");
    panel.end_wheel();
    assert_eq!((led_stops(&panel, id), undo_steps(&panel.app())), (shown, before + 1));
}

/// A wheel run over X ends where another command changes the stops, and leaves that command's stops alone. One whose text
/// is no longer selected keeps what it set there and leaves the newly selected text alone.
#[test]
fn a_wheel_run_on_x_ends_with_the_stops_it_moves() {
    let (mut panel, id) = stops_panel(&[30.0, 50.0], 0);
    panel.wheel_field("X:", 1);
    panel.app().run("text.tabs.set", json!({"stops": [{"position": 80, "leader": "c"}, {"position": 90, "leader": "d"}]})).unwrap();
    panel.wheel_on("X:", 2);
    panel.end_wheel();
    assert_eq!(led_stops(&panel, id), led(&[(80.0, "c"), (90.0, "d")]), "the command's stops stay");

    let (app, ids) = decimal_stops_app(2, &[40.0]);
    let other = stops_of(&app, ids[1]);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.wheel_field("X:", 1);
    panel.app().run("select.set", json!({"ids": [ids[1]]})).unwrap();
    panel.frame();
    panel.wheel_on("X:", 2);
    panel.end_wheel();
    assert_eq!(stops_of(&panel.app(), ids[0])[0].0, 41.0, "the first text keeps the notch it took");
    assert_eq!(stops_of(&panel.app(), ids[1]), other, "the second takes none");
}

/// A value typed in the X, Leader or Align On field and not yet entered is dropped when the
/// selection moves to another text whose stop holds the same values. X keeps its original preview;
/// Enter leaves the new target untouched. A fresh edit for the newly selected text still sets its stop.
#[test]
fn a_field_value_typed_before_the_selection_changes_does_not_reach_the_new_text() {
    use craft::ui::contract::Role;
    for (label, role, typed) in [("X:", Role::SPIN_BUTTON, "70"), ("Leader:", Role::TEXT_INPUT, "-"), ("Align On:", Role::TEXT_INPUT, ",")] {
        let (app, ids) = decimal_stops_app(2, &[40.0]);
        let (a, b) = (ids[0], ids[1]);
        let before = stops_of(&app, a);
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        draft(&mut panel, label, role, typed);
        let original = stops_of(&panel.app(), a);
        let mut expected = before.clone();
        if label == "X:" {
            expected[0].0 = 70.0;
        }
        assert_eq!(original, expected, "{label}: input frame changes only X");
        assert_eq!(stops_of(&panel.app(), b), before, "the new target is untouched on input");
        panel.app().run("select.set", json!({"ids": [b]})).unwrap();
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        for id in [a, b] {
            assert_eq!(
                &stops_of(&panel.app(), id),
                if id == a { &original } else { &before },
                "{label} {typed:?} typed for text {a}, entered after selecting text {b}: text {id}"
            );
        }
        draft(&mut panel, label, role, typed);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(stops_of(&panel.app(), a), original, "{label} {typed:?} typed for text {b}: text {a}");
        assert_ne!(stops_of(&panel.app(), b), before, "{label} {typed:?} typed for text {b} sets its stop");
    }
}

/// A value typed in the X, Leader or Align On field and not yet entered is dropped when Undo takes its text away
/// and new text whose stop holds the same values takes the undone text's id: Enter then leaves the new text's stops
/// as they were.
#[test]
fn a_field_value_typed_before_undo_does_not_reach_text_that_takes_the_undone_texts_id() {
    use craft::ui::contract::Role;
    for (label, role, typed) in [("X:", Role::SPIN_BUTTON, "70"), ("Leader:", Role::TEXT_INPUT, "-"), ("Align On:", Role::TEXT_INPUT, ",")] {
        let (app, ids) = decimal_stops_app(1, &[40.0]);
        let before = stops_of(&app, ids[0]);
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        draft(&mut panel, label, role, typed);
        let again = {
            let mut app = panel.app();
            if label == "X:" {
                assert_eq!(stops_of(&app, ids[0])[0].0, 70.0, "X previews on the input frame");
                app.run("edit.undo", json!({})).unwrap();
                assert_eq!(stops_of(&app, ids[0]), before, "Undo restores the preview before removing the text");
            }
            // Undo the stops, then the text itself.
            app.run("edit.undo", json!({})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            let id = app.run("text.create", json!({"x": 10, "y": 20, "text": "a\t1.5", "area": {"width": 300, "height": 60}})).unwrap()["id"]
                .as_u64()
                .unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            app.run("text.tabs.set", json!({"stops": [{"position": 40.0, "align": "decimal"}]})).unwrap();
            id
        };
        assert_eq!(again, ids[0], "the new text takes the undone text's id");
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(stops_of(&panel.app(), again), before, "{label} {typed:?} typed before Undo, entered for the new text");
    }
}

/// A value typed in the X, Leader or Align On field for text duplicated in a preview and not yet entered is dropped
/// when canceling the preview takes the copy away and a new copy takes its id: Enter then leaves the new copy's
/// stops as they were. Typing leaves the original Duplicate and the temporary copy's stops intact.
#[test]
fn a_field_value_typed_before_a_canceled_preview_does_not_reach_text_that_takes_the_copys_id() {
    use craft::ui::contract::Role;
    for (label, role, typed) in [("X:", Role::SPIN_BUTTON, "70"), ("Leader:", Role::TEXT_INPUT, "-"), ("Align On:", Role::TEXT_INPUT, ",")] {
        let (mut app, ids) = decimal_stops_app(1, &[40.0]);
        let before = stops_of(&app, ids[0]);
        app.session.begin_interaction("Duplicate").unwrap();
        app.session.preview("edit.duplicate", &json!({})).unwrap();
        let duplicate = app.session.active().unwrap().interaction.as_ref().unwrap().id;
        let copy = app.session.active().unwrap().selection.objects.clone();
        assert!(copy.len() == 1 && copy[0].0 != ids[0], "the preview selects the copy");
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        draft(&mut panel, label, role, typed);
        {
            let mut app = panel.app();
            assert_eq!(
                app.session.active().unwrap().interaction.as_ref().map(|it| (it.id, it.label.as_str())),
                Some((duplicate, "Duplicate")),
                "{label}: typing leaves the external Duplicate alive"
            );
            assert_eq!(stops_of(&app, copy[0].0), before, "{label}: typing leaves the temporary copy's stops unchanged");
            let rollbacks = app.session.active().unwrap().rollbacks;
            app.session.cancel_interaction().unwrap();
            assert!(app.session.active().unwrap().rollbacks > rollbacks, "canceling the preview advances the rollback count");
            app.run("edit.duplicate", json!({})).unwrap();
            assert_eq!(app.session.active().unwrap().selection.objects, copy, "the new copy takes the canceled copy's id");
        }
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(stops_of(&panel.app(), copy[0].0), before, "{label} {typed:?} typed before the preview was canceled, entered for the new copy");
    }
}

/// A Leader value typed with two texts selected and not yet entered is dropped when the selection
/// changes to the first text and a third one: the panel still shows the first text, but Enter
/// would set every selected text's stops.
#[test]
fn a_field_value_typed_before_other_texts_join_the_selection_does_not_reach_them() {
    let (app, ids) = decimal_stops_app(3, &[40.0]);
    let before = stops_of(&app, ids[0]);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.app().run("select.set", json!({"ids": [ids[0], ids[1]]})).unwrap();
    draft(&mut panel, "Leader:", craft::ui::contract::Role::TEXT_INPUT, "-");
    panel.app().run("select.set", json!({"ids": [ids[0], ids[2]]})).unwrap();
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    for &id in &ids {
        assert_eq!(
            stops_of(&panel.app(), id),
            before,
            "Leader typed for texts {} and {}, entered after selecting {} and {}: text {id}",
            ids[0],
            ids[1],
            ids[0],
            ids[2]
        );
    }
}

/// A Leader or Align On value typed for one stop and not yet entered is dropped when the ruler
/// picks another stop of the paragraph with the same leader and alignment character.
#[test]
fn a_field_value_typed_before_another_stop_is_picked_does_not_reach_that_stop() {
    use craft::ui::contract::Role;
    for (label, typed) in [("Leader:", "-"), ("Align On:", ",")] {
        let (app, ids) = decimal_stops_app(1, &[30.0, 60.0]);
        let before = stops_of(&app, ids[0]);
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        panel.app().ui.set_tabs_stop(0);
        draft(&mut panel, label, Role::TEXT_INPUT, typed);
        panel.app().ui.set_tabs_stop(1);
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(stops_of(&panel.app(), ids[0]), before, "{label} {typed:?} typed for the first stop, entered after picking the second");
    }
}

/// An X value typed in one document and not yet entered is dropped when another document becomes
/// active, also when the text selected there has the same id and the same stops.
#[test]
fn an_x_value_typed_before_another_document_is_activated_does_not_reach_it() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ids: Vec<u64> = (0..2)
        .map(|_| {
            app.run("file.new", json!({})).unwrap();
            let id = app.run("text.create", json!({"x": 10, "y": 20, "text": "a\t1.5", "area": {"width": 300, "height": 60}})).unwrap();
            let id = id["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            app.run("text.tabs.set", json!({"stops": [{"position": 40, "align": "decimal"}]})).unwrap();
            id
        })
        .collect();
    assert_eq!(ids[0], ids[1], "the two documents' texts have the same id");
    let id = ids[0];
    let before = stops_of(&app, id);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    draft(&mut panel, "X:", craft::ui::contract::Role::SPIN_BUTTON, "70");
    let mut previewed = before.clone();
    previewed[0].0 = 70.0;
    assert_eq!(stops_of(&panel.app(), id), previewed, "the original document previews on the input frame");
    panel.app().run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(stops_of(&panel.app(), id), before, "activation leaves the new document untouched");
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    for index in [0, 1] {
        panel.app().run("document.activate", json!({"index": index})).unwrap();
        assert_eq!(
            &stops_of(&panel.app(), id),
            if index == 1 { &previewed } else { &before },
            "X typed in the second document, entered after activating the first: document {index}"
        );
    }
}

/// An X value typed with the Type tool's insertion point in the first paragraph and not yet
/// entered is dropped when the insertion point moves to the second paragraph, or the selection
/// grows over both, though both paragraphs hold the same stops.
#[test]
fn an_x_value_typed_before_the_type_tool_selection_changes_does_not_reach_other_paragraphs() {
    for (anchor, caret) in [(6, 6), (0, 9)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let id = app.run("text.create", json!({"x": 10, "y": 20, "text": "a\t1.5\nb\t2.5", "area": {"width": 300, "height": 80}})).unwrap();
        let id = id["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("text.tabs.set", json!({"stops": [{"position": 40, "align": "decimal"}]})).unwrap();
        let before = paragraph_stops(&app, id);
        assert_eq!(before.len(), 2);
        assert_eq!(before[0], before[1], "both paragraphs hold the same stops");
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        draft(&mut panel, "X:", craft::ui::contract::Role::SPIN_BUTTON, "70");
        let mut previewed = before.clone();
        previewed[0][0].0 = 70.0;
        assert_eq!(paragraph_stops(&panel.app(), id), previewed, "only the original paragraph previews on input");
        panel.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(
            paragraph_stops(&panel.app(), id),
            previewed,
            "X typed at the start of the text, entered with the Type tool's selection at {anchor}..{caret}"
        );
    }
}

/// An X value typed and not yet entered is dropped when File › Revert restores the document, also
/// when the restored text is selected again and holds the same stops.
#[test]
fn an_x_value_typed_before_file_revert_does_not_reach_the_restored_text() {
    struct SavedFile(std::path::PathBuf);
    impl Drop for SavedFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    let (mut app, ids) = decimal_stops_app(1, &[40.0]);
    let id = ids[0];
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let path = SavedFile(std::env::temp_dir().join(format!("vc-ui-tabs-draft-revert-{}.vectorcraft", std::process::id())));
    app.run("file.saveAs", json!({"path": path.0})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 40, "height": 40})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let before = stops_of(&app, id);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    draft(&mut panel, "X:", craft::ui::contract::Role::SPIN_BUTTON, "70");
    let mut previewed = before.clone();
    previewed[0].0 = 70.0;
    assert_eq!(stops_of(&panel.app(), id), previewed, "X previews before Revert");
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    assert_eq!(stops_of(&panel.app(), id), before, "Revert restores the previewed stop immediately");
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(stops_of(&panel.app(), id), before, "X typed before File › Revert, entered after selecting the restored text");
}
