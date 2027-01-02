use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, SVG_EVENTS};
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::panels::svg_interactivity::caption};

pub(crate) use vectorcraft_ui_egui::panels::svg_interactivity::*;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/panels/svg_interactivity/tests.rs");

    #[test]
    fn script_draft_does_not_follow_the_editor_to_other_artwork() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        for name in ["First", "Second"] {
            app.run("file.new", json!({ "name": name, "width": 100, "height": 100 })).unwrap();
            run(&mut app, "shape.rectangle", json!({ "x": 0, "y": 0, "width": 50, "height": 50 }));
        }
        let mut panel = Panel::new(app, show);
        let field = caption("JavaScript:");
        let multiline = craft::ui::contract::Role::MULTILINE_TEXT_INPUT;
        let doc = panel.app().session.active().unwrap().uid;
        panel.click_role(field, multiline);
        panel.type_text("1;");
        assert_eq!(panel.value_role(field, multiline).as_deref(), Some("1;"));

        panel.app().run("window.nextDocument", json!({})).unwrap();
        panel.frame();
        assert_ne!(panel.app().session.active().unwrap().uid, doc);
        assert_eq!(panel.value_role(field, multiline).as_deref(), Some(""));
        assert_eq!(run(&mut panel.app(), "svgInteractivity.info", json!({}))["events"], json!([]));

        panel.click_role(field, multiline);
        panel.type_text("2;");
        let first = panel.app().session.active().unwrap().selection.objects[0].0;
        let second = run(&mut panel.app(), "shape.ellipse", json!({ "x": 0, "y": 0, "width": 10, "height": 20 }))["id"].clone();
        panel.frame();
        assert_eq!(panel.value_role(field, multiline).as_deref(), Some(""));
        assert_eq!(run(&mut panel.app(), "svgInteractivity.info", json!({}))["events"], json!([]));

        run(&mut panel.app(), "select.set", json!({ "ids": [first, second] }));
        panel.frame();
        panel.click_role(field, multiline);
        panel.type_text("3;");
        run(&mut panel.app(), "select.set", json!({ "ids": [second, first] }));
        panel.frame();
        assert_eq!(panel.value_role(field, multiline).as_deref(), Some("3;"));
    }

    /// Revert retires an unsubmitted script even when the saved event and object id are unchanged.
    #[test]
    fn native_file_revert_discards_the_unsubmitted_script_draft() {
        struct SavedDrawing(std::path::PathBuf);
        impl Drop for SavedDrawing {
            fn drop(&mut self) {
                // Clean the task-owned file on both a red baseline unwind and a successful test.
                let _ = std::fs::remove_file(self.0.join("saved.vectorcraft"));
                let _ = std::fs::remove_dir(&self.0);
            }
        }
        for frame_without_selection in [false, true] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
            let saved_script = "saved();\nreturn true;";
            app.run("svgInteractivity.setEvent", json!({"event": SVG_EVENTS[0], "script": saved_script})).unwrap();
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("vectorcraft-svg-revert-{}-{stamp}-{frame_without_selection}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let saved_file = SavedDrawing(dir);
            let path = saved_file.0.join("saved.vectorcraft");
            app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
            app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
            app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
            app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
            let mut panel = Panel::new(app, show);
            let field = caption("JavaScript:");
            let multiline = craft::ui::contract::Role::MULTILINE_TEXT_INPUT;
            let events = |panel: &Panel| run(&mut panel.app(), "svgInteractivity.info", json!({}))["events"].clone();
            let saved_events = json!([{"event": SVG_EVENTS[0], "script": saved_script}]);
            let discarded = "discarded();\npending();";
            panel.click_role(field, multiline);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(discarded);
            assert!(panel.focused_nth(multiline, 0));
            assert_eq!(panel.value_role(field, multiline).as_deref(), Some(discarded));
            assert_eq!(events(&panel), saved_events, "the text remains an unsubmitted draft");

            let uid = panel.app().session.active().unwrap().uid;
            let reverts = panel.app().session.active().unwrap().reverts;
            panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
            {
                let app = panel.app();
                let state = app.session.active().unwrap();
                assert_eq!(state.uid, uid);
                assert_eq!(state.reverts, reverts + 1, "the native Revert replaced the drawing contents");
                assert!(state.doc.node(NodeId(id)).is_some(), "the saved object keeps its node id");
                assert!(state.selection.objects.is_empty());
            }
            if frame_without_selection {
                panel.frame();
            }
            panel.app().run("select.set", json!({"ids": [id]})).unwrap();
            panel.frame();
            assert_eq!(events(&panel), saved_events);
            let shown_after_revert = panel.value_role(field, multiline);
            let original = panel.app().session.active().unwrap().doc.clone();
            let revision = panel.app().session.active().unwrap().revision;
            let undo = panel.app().session.active().unwrap().history.undo.len();
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            assert_eq!(events(&panel), saved_events, "Enter must not submit the retired draft");
            assert_eq!(shown_after_revert.as_deref(), Some(saved_script), "the discarded script leaves the editor");
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            assert_eq!(panel.app().session.active().unwrap().revision, revision);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

            panel.click_role(field, multiline);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("fresh();");
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            assert_eq!(events(&panel), json!([{"event": SVG_EVENTS[0], "script": "fresh();"}]));
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1, "a fresh edit still submits normally");
        }
    }

    /// A script typed and not yet entered is dropped when Undo takes its object away and a new
    /// object takes the undone object's id: Enter then gives the new object no event.
    #[test]
    fn an_unfinished_script_does_not_reach_an_object_that_takes_an_undone_objects_id() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let id = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
        let mut panel = Panel::new(app, show);
        let field = caption("JavaScript:");
        let multiline = craft::ui::contract::Role::MULTILINE_TEXT_INPUT;
        panel.click_role(field, multiline);
        panel.type_text("stale();");
        {
            let mut app = panel.app();
            let restores = app.session.active().unwrap().history_restores;
            app.run("edit.undo", json!({})).unwrap();
            assert!(app.session.active().unwrap().history_restores > restores, "Undo advances the history restore count");
            let again = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
            assert_eq!(again, id, "the new object takes the undone object's id");
            run(&mut app, "select.set", json!({"ids": [again]}));
        }
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(
            run(&mut panel.app(), "svgInteractivity.info", json!({}))["events"],
            json!([]),
            "stale(); typed before Undo, entered for the new object"
        );
    }

    /// A script typed for an object duplicated in a preview and not yet entered is dropped when
    /// canceling the preview takes the copy away and a new copy takes its id: Enter then gives the
    /// new copy no event.
    #[test]
    fn an_unfinished_script_does_not_reach_a_copy_that_takes_a_canceled_previews_copy_id() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let id = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
        app.session.begin_interaction("Duplicate").unwrap();
        app.session.preview("edit.duplicate", &json!({})).unwrap();
        let copy = app.session.active().unwrap().selection.objects.clone();
        assert!(copy.len() == 1 && copy[0].0 != id, "the preview selects the copy");
        let mut panel = Panel::new(app, show);
        let field = caption("JavaScript:");
        let multiline = craft::ui::contract::Role::MULTILINE_TEXT_INPUT;
        panel.click_role(field, multiline);
        panel.type_text("stale();");
        {
            let mut app = panel.app();
            let rollbacks = app.session.active().unwrap().rollbacks;
            app.session.cancel_interaction().unwrap();
            assert!(app.session.active().unwrap().rollbacks > rollbacks, "canceling the preview advances the rollback count");
            app.run("edit.duplicate", json!({})).unwrap();
            assert_eq!(app.session.active().unwrap().selection.objects, copy, "the new copy takes the canceled copy's id");
        }
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(
            run(&mut panel.app(), "svgInteractivity.info", json!({}))["events"],
            json!([]),
            "stale(); typed before the preview was canceled, entered for the new copy"
        );
    }

    #[test]
    fn enter_applies_the_event_script_and_shift_enter_adds_a_line() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
        let mut panel = Panel::new(app, show);

        panel.click_role(caption("JavaScript:"), craft::ui::contract::Role::MULTILINE_TEXT_INPUT);
        panel.type_text("1;");
        panel.key(egui::Key::Enter, egui::Modifiers::SHIFT);
        panel.type_text("2;");
        let events = |app: &mut VectorcraftApp| run(app, "svgInteractivity.info", json!({}))["events"].clone();
        assert_eq!(events(&mut panel.app()), json!([]), "the script is still a draft");

        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(events(&mut panel.app()), json!([{"event": SVG_EVENTS[0], "script": "1;\n2;"}]));
    }

    /// With an object of a dynamic symbol instance's art selected, the panel lists the instance's events, and the
    /// JavaScript field, Remove Event and Clear Events change them, each in one undo step.
    #[test]
    fn a_selected_object_of_a_symbol_instance_shows_and_edits_the_instances_events() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let left = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let right = run(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let instance = run(&mut app, "symbol.new", json!({"name": "Pair", "ids": [left, right], "type": "dynamic"}))["id"].as_u64().unwrap();
        for (event, script) in [("onclick", "1;"), ("onmouseover", "2;")] {
            run(&mut app, "svgInteractivity.setEvent", json!({"ids": [instance], "event": event, "script": script}));
        }
        run(&mut app, "symbol.instance.selectPart", json!({"id": instance, "path": [0]}));
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(panel.shows("onclick: 1;") && panel.shows("onmouseover: 2;"), "the instance's events are listed");
        let (field, multiline) = (caption("JavaScript:"), craft::ui::contract::Role::MULTILINE_TEXT_INPUT);
        assert!(panel.enabled_role(field, multiline), "a script can be typed");

        let events = |panel: &Panel| run(&mut panel.app(), "svgInteractivity.info", json!({"ids": [instance]}))["events"].clone();
        let undo = undo_len(&panel);
        panel.click_role(field, multiline);
        panel.type_text("3;");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        let added = json!([
            {"event": "onclick", "script": "1;"},
            {"event": "onmouseover", "script": "2;"},
            {"event": SVG_EVENTS[0], "script": "3;"},
        ]);
        assert_eq!((events(&panel), undo_len(&panel)), (added, undo + 1), "the typed script goes on the instance");

        panel.secondary_click("onclick: 1;");
        panel.click_menu_item(tl!("Remove Event"));
        panel.frame();
        let kept = json!([{"event": "onmouseover", "script": "2;"}, {"event": SVG_EVENTS[0], "script": "3;"}]);
        assert_eq!((events(&panel), undo_len(&panel)), (kept, undo + 2), "Remove Event removes the instance's event");

        panel.secondary_click("onmouseover: 2;");
        panel.click_menu_item(tl!("Clear Events"));
        panel.frame();
        assert_eq!((events(&panel), undo_len(&panel)), (json!([]), undo + 3), "Clear Events removes the rest");
        assert!(!panel.shows("onmouseover: 2;"), "the list is empty");
        assert!(panel.app().session.active().unwrap().selection.symbol_part.is_some(), "the object stays selected");
    }

    #[test]
    fn keyboard_selection_edits_and_removes_the_chosen_event() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
        run(&mut app, "svgInteractivity.setEvent", json!({"event": "onclick", "script": "1;"}));
        run(&mut app, "svgInteractivity.setEvent", json!({"event": "onmouseover", "script": "2;"}));
        let mut panel = Panel::new(app, show);

        panel.click("onclick: 1;");
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some("1;"));
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some("2;"));

        panel.click(caption("Event:"));
        panel.click("onclick");
        panel.focus(tl!("Events"));
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some("2;"));

        panel.key(egui::Key::ArrowUp, egui::Modifiers::SHIFT);
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some("2;"));
        let delete =
            |pressed| egui::Event::Key { key: egui::Key::Delete, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        panel.frame_with(vec![delete(true)]);
        let removed = crate::i18n::fmt(tl!("Removed SVG event {event}"), &[("event", "onmouseover")]);
        assert!(panel.announces(&removed), "the removal is announced");
        panel.frame_with(vec![delete(false)]);
        panel.frame();
        assert!(panel.shows("onclick: 1;"));
        assert!(!panel.shows("onmouseover: 2;"));
        assert_eq!(panel.app().session.active().unwrap().selection.objects.len(), 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some("2;"));
        panel.key(egui::Key::Delete, egui::Modifiers::NONE);
        assert!(!panel.shows("onmouseover: 2;"));
        panel.key(egui::Key::Delete, egui::Modifiers::NONE);
        assert!(panel.shows("onclick: 1;"), "Delete must leave an unselected event alone");
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some("1;"));
        panel.click("Remove Selected Entry");
        assert!(!panel.shows("onclick: 1;"));
    }

    #[test]
    fn picking_an_event_reveals_its_row_in_a_short_panel() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 100, "height": 100 }));
        run(&mut app, "shape.rectangle", json!({ "x": 0, "y": 0, "width": 50, "height": 50 }));
        for (i, event) in SVG_EVENTS.into_iter().enumerate() {
            run(&mut app, "svgInteractivity.setEvent", json!({ "event": event, "script": i.to_string() }));
        }
        let script = (SVG_EVENTS.len() - 1).to_string();
        let last = format!("{}: {script}", SVG_EVENTS.last().unwrap());
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(300.0, 220.0));
        panel.frame();
        assert!(!panel.shows(&last) || !panel.in_view(&last));

        panel.click(caption("Event:"));
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some(script.as_str()));
        assert!(panel.in_view(&last), "the picker scrolls the selected event into view");
    }

    #[test]
    fn row_menu_picks_its_row_and_removes_that_event_in_one_undo_step() {
        let mut panel = two_events();
        panel.click("onclick: 1;");
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some("1;"));

        panel.secondary_click("onmouseover: 2;");
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some("2;"), "the right-clicked row is picked");
        let undo = undo_len(&panel);
        panel.click_menu_item(tl!("Remove Event"));
        panel.frame();
        assert!(!panel.shows("onmouseover: 2;"), "the right-clicked event is removed");
        assert!(panel.shows("onclick: 1;"), "the event picked before the right-click stays");
        assert_eq!(undo_len(&panel), undo + 1);

        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert!(panel.shows("onmouseover: 2;"), "one undo brings it back");
    }

    #[test]
    fn keyboard_row_menu_opens_on_the_focused_row_and_escape_returns_focus() {
        let mut panel = two_events();
        panel.click("onclick: 1;");
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::F10, egui::Modifiers::SHIFT);
        panel.frame();
        assert!(panel.menu_item_enabled(tl!("Remove Event")));
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        panel.frame();
        assert!(!panel.shows_role(tl!("Remove Event"), craft::ui::contract::Role::MENU_ITEM));
        assert!(panel.focused("onmouseover: 2;"), "Escape gives focus back to the row");

        // Enter runs the menu's first row, Remove Event, announced in that frame like the footer's.
        panel.key(egui::Key::F10, egui::Modifiers::SHIFT);
        panel.frame();
        let enter =
            |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        panel.frame_with(vec![enter(true)]);
        let removed = crate::i18n::fmt(tl!("Removed SVG event {event}"), &[("event", "onmouseover")]);
        let announced = panel.announces(&removed);
        panel.frame_with(vec![enter(false)]);
        panel.frame();
        assert!(announced, "the removal is announced like the footer's");
        assert!(!panel.shows("onmouseover: 2;"));
        assert!(panel.shows("onclick: 1;"));
    }

    #[test]
    fn row_menu_closes_when_artwork_selection_changes_in_the_same_document() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let ids = [0, 20, 40, 60].map(|x| run(&mut app, "shape.rectangle", json!({"x": x, "y": 0, "width": 10, "height": 10}))["id"].clone());
        run(&mut app, "svgInteractivity.setEvent", json!({"ids": ids, "event": "onclick", "script": "1;"}));
        let first = json!({"ids": [ids[0], ids[1], ids[3]]});
        let second = json!({"ids": [ids[0], ids[2], ids[3]]});
        run(&mut app, "select.set", first.clone());
        let mut panel = Panel::new(app, show);
        let item = tl!("Remove Event");
        let role = craft::ui::contract::Role::MENU_ITEM;
        panel.secondary_click("onclick: 1;");
        assert!(panel.menu_item_enabled(item));

        // Only the middle object changes, and both selections display the exact same row.
        run(&mut panel.app(), "select.set", second);
        panel.frame();
        assert!(panel.shows("onclick: 1;"));
        assert!(!panel.shows_role(item, role));

        run(&mut panel.app(), "select.set", first);
        panel.frame();
        assert!(!panel.shows_role(item, role), "the old menu stays closed on return");
        panel.secondary_click("onclick: 1;");
        assert!(panel.menu_item_enabled(item), "the row can open a fresh menu");
    }

    /// A row menu open when Undo takes its object away closes when a new object with the same id
    /// and the same event takes its place.
    #[test]
    fn row_menu_closes_when_a_new_object_takes_an_undone_objects_id() {
        let item = tl!("Remove Event");
        let role = craft::ui::contract::Role::MENU_ITEM;
        let rectangle = json!({"x": 0, "y": 0, "width": 50, "height": 50});
        let onclick = json!({"event": "onclick", "script": "1;"});
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let id = run(&mut app, "shape.rectangle", rectangle.clone())["id"].clone();
        run(&mut app, "svgInteractivity.setEvent", onclick.clone());
        let mut panel = Panel::new(app, show);
        panel.secondary_click("onclick: 1;");
        assert!(panel.menu_item_enabled(item));
        {
            let mut app = panel.app();
            app.run("edit.undo", json!({})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(run(&mut app, "shape.rectangle", rectangle)["id"], id, "the new object takes the undone object's id");
            run(&mut app, "svgInteractivity.setEvent", onclick);
        }
        panel.frame();
        assert!(panel.shows("onclick: 1;"));
        assert!(!panel.shows_role(item, role), "the menu opened for the undone object closes");
        panel.secondary_click("onclick: 1;");
        assert!(panel.menu_item_enabled(item), "the row can open a fresh menu");
    }

    /// A row menu open for a copy made in a preview closes when canceling the preview takes the copy
    /// away and a new copy with the same id and the same event takes its place.
    #[test]
    fn row_menu_closes_when_a_new_copy_takes_a_canceled_previews_copy_id() {
        let item = tl!("Remove Event");
        let role = craft::ui::contract::Role::MENU_ITEM;
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
        run(&mut app, "svgInteractivity.setEvent", json!({"event": "onclick", "script": "1;"}));
        app.session.begin_interaction("Duplicate").unwrap();
        app.session.preview("edit.duplicate", &json!({})).unwrap();
        let copy = app.session.active().unwrap().selection.objects.clone();
        let mut panel = Panel::new(app, show);
        panel.secondary_click("onclick: 1;");
        assert!(panel.menu_item_enabled(item));
        {
            let mut app = panel.app();
            app.session.cancel_interaction().unwrap();
            app.run("edit.duplicate", json!({})).unwrap();
            assert_eq!(app.session.active().unwrap().selection.objects, copy, "the new copy takes the canceled copy's id");
        }
        panel.frame();
        assert!(panel.shows("onclick: 1;"));
        assert!(!panel.shows_role(item, role), "the menu opened for the canceled copy closes");
        panel.secondary_click("onclick: 1;");
        assert!(panel.menu_item_enabled(item), "the row can open a fresh menu");
    }

    #[test]
    fn row_menu_closes_when_its_row_disappears_or_the_document_changes() {
        let mut panel = two_events();
        panel.secondary_click("onmouseover: 2;");
        assert!(panel.menu_item_enabled(tl!("Remove Event")));
        run(&mut panel.app(), "svgInteractivity.removeEvent", json!({"event": "onmouseover"}));
        panel.frame();
        assert!(!panel.shows_role(tl!("Remove Event"), craft::ui::contract::Role::MENU_ITEM));

        // A second document whose object has the same event: switching to it shows a row of the same
        // name, which the menu must not carry over to.
        {
            let mut app = panel.app();
            run(&mut app, "file.new", json!({"width": 100, "height": 100}));
            run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
            run(&mut app, "svgInteractivity.setEvent", json!({"event": "onclick", "script": "1;"}));
            app.run("window.nextDocument", json!({})).unwrap();
        }
        panel.frame();
        panel.secondary_click("onclick: 1;");
        assert!(panel.menu_item_enabled(tl!("Remove Event")));
        panel.app().run("window.nextDocument", json!({})).unwrap();
        panel.frame();
        assert!(panel.shows("onclick: 1;"), "the other document lists the same event");
        assert!(!panel.shows_role(tl!("Remove Event"), craft::ui::contract::Role::MENU_ITEM));
    }
}
