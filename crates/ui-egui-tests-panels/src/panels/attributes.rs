use craft::behavior::Mixed;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::attributes::*;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/panels/attributes/tests.rs");

    /// The Overprint boxes show a dash only where the selected objects differ. With nothing selected they are unchecked
    /// and dimmed, so selecting an object that does not overprint leaves their mark alone, and the Image Map menu shows
    /// None. A box whose object has nothing to overprint is unchecked.
    #[test]
    fn overprint_boxes_are_unchecked_with_nothing_to_overprint_and_mixed_only_where_objects_differ() {
        let shown = |panel: &Panel| ["Overprint Fill", "Overprint Stroke"].map(|name| panel.toggled(name));
        let (app, a, b) = twins();
        let mut panel = Panel::new(app, show);
        run(&mut panel.app(), "select.set", json!({"ids": []}));
        panel.frame();
        assert_eq!(shown(&panel), [Some(Mixed::Same(false)); 2], "nothing is selected");
        assert!(!panel.enabled("Overprint Fill") && !panel.enabled("Overprint Stroke"));
        assert_eq!(panel.value("Image Map").as_deref(), Some("None"));

        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        panel.frame();
        assert_eq!(shown(&panel), [Some(Mixed::Same(false)); 2], "the object does not overprint");
        assert!(panel.enabled("Overprint Fill") && panel.enabled("Overprint Stroke"));

        run(&mut panel.app(), "attributes.set", json!({"overprintFill": true, "imageMap": "polygon", "ids": [a]}));
        run(&mut panel.app(), "select.set", json!({"ids": [a, b]}));
        panel.frame();
        assert_eq!(shown(&panel), [Some(Mixed::Mixed), Some(Mixed::Same(false))], "only the fills differ");
        assert_ne!(panel.value("Image Map").as_deref(), Some("None"), "the image maps differ");

        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        let items = panel.app().session.active().unwrap().doc.node(NodeId(a)).unwrap().appearance.items.clone();
        let stroke = items.iter().position(|i| !i.is_fill()).unwrap();
        run(&mut panel.app(), "appearance.removeItem", json!({"index": stroke, "ids": [a]}));
        panel.frame();
        assert_eq!(shown(&panel), [Some(Mixed::Same(true)), Some(Mixed::Same(false))], "the object has no stroke");
    }

    /// With an object of a dynamic symbol instance's art selected, the Note, URL and Image Map fields show the
    /// instance's values and a note typed there changes the instance's note in one undo step. Overprint, Show Center,
    /// the path direction and the fill rule belong to the selected object and are dimmed.
    #[test]
    fn a_selected_object_of_a_symbol_instance_shows_and_edits_the_instances_note() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let left = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let right = run(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let instance = run(&mut app, "symbol.new", json!({"name": "Pair", "ids": [left, right], "type": "dynamic"}))["id"].as_u64().unwrap();
        let attrs = json!({"ids": [instance], "note": "instance note", "url": "https://example.com/instance", "imageMap": "rectangle"});
        run(&mut app, "attributes.set", attrs);
        run(&mut app, "select.set", json!({"ids": [instance]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        assert!(panel.enabled_role("Overprint Fill", Role::CHECK_BOX), "the instance selected whole takes overprinting");
        run(&mut panel.app(), "symbol.instance.selectPart", json!({"id": instance, "path": [0]}));
        settle(&mut panel);
        let fields = [("Note", Role::MULTILINE_TEXT_INPUT), ("URL", Role::COMBO_BOX), ("Image Map", Role::COMBO_BOX)];
        assert_eq!(
            fields.map(|(f, r)| panel.value_role(f, r)).each_ref().map(Option::as_deref),
            [Some("instance note"), Some("https://example.com/instance"), Some("Rectangle")],
            "the fields show the instance's note, URL and image map"
        );
        assert!(fields.iter().all(|(f, r)| panel.enabled_role(f, *r)), "the instance's note, URL and image map can change");
        let dimmed = [
            ("Overprint Fill", Role::CHECK_BOX),
            ("Overprint Stroke", Role::CHECK_BOX),
            ("Show Center", Role::RADIO_BUTTON),
            ("Don't Show Center", Role::RADIO_BUTTON),
            ("Reverse Path Direction On", Role::RADIO_BUTTON),
            ("Use Even-Odd Fill Rule", Role::RADIO_BUTTON),
        ];
        let enabled: Vec<&str> = dimmed.iter().filter(|(f, r)| panel.enabled_role(f, *r)).map(|(f, _)| *f).collect();
        assert_eq!(enabled, Vec::<&str>::new(), "the selected object's own attributes are dimmed");
        let boxes = ["Overprint Fill", "Overprint Stroke"].map(|name| panel.toggled(name));
        assert_eq!(boxes, [Some(Mixed::Same(false)); 2], "the dimmed overprint boxes show no dash");

        unfinished(&mut panel, "Note", "typed note");
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(url_and_note(&panel, instance).1.as_deref(), Some("typed note"), "the note changes on the instance");
        assert!(panel.app().session.active().unwrap().selection.symbol_part.is_some(), "the object stays selected");
        run(&mut panel.app(), "edit.undo", json!({}));
        assert_eq!(url_and_note(&panel, instance).1.as_deref(), Some("instance note"), "one undo brings the note back");
    }

    /// Two rectangles with the same URL and note, the first selected: the app and both ids.
    fn twins() -> (VectorcraftApp, u64, u64) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let a = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].as_u64().unwrap();
        let b = run(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].as_u64().unwrap();
        run(&mut app, "attributes.set", json!({"ids": [a, b], "url": "https://example.com/same", "note": "same note"}));
        run(&mut app, "select.set", json!({"ids": [a]}));
        (app, a, b)
    }

    /// The URL and note of the object `id`.
    fn url_and_note(panel: &Panel, id: u64) -> (Option<String>, Option<String>) {
        let info = panel.app().session.execute("attributes.info", &json!({"ids": [id]})).unwrap();
        (info["url"].as_str().map(str::to_owned), info["note"].as_str().map(str::to_owned))
    }

    /// Selects `field` and types `text` over its value, leaving it unfinished.
    fn unfinished(panel: &mut Panel, field: &str, text: &str) {
        panel.focus(field);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
        assert_eq!(panel.value(field).as_deref(), Some(text), "the {field} field shows the unfinished text");
    }

    /// Two frames: the fields' nodes read the values of a new edit target from the second frame after it changes.
    fn settle(panel: &mut Panel) {
        panel.frame();
        panel.frame();
    }

    /// A point of the panel below its fields, where a click only takes the focus away.
    fn below(panel: &Panel) -> egui::Pos2 {
        panel.rect("Note").center_bottom() + egui::vec2(0.0, 40.0)
    }

    const SAME: (Option<&str>, Option<&str>) = (Some("https://example.com/same"), Some("same note"));

    fn same(v: &(Option<String>, Option<String>)) -> (Option<&str>, Option<&str>) {
        (v.0.as_deref(), v.1.as_deref())
    }

    /// An unfinished URL or note belongs to the object it was typed for: after the selection moves to an object with
    /// the same URL and note, the field shows that object's value, and Enter or a click elsewhere changes neither
    /// object. Typed for the object still selected, the text applies and the field keeps the focus until it is left.
    #[test]
    fn unfinished_url_and_note_stay_with_the_objects_they_were_typed_for() {
        let (app, a, b) = twins();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();

        unfinished(&mut panel, "URL", "https://example.com/typed");
        run(&mut panel.app(), "select.set", json!({"ids": [b]}));
        settle(&mut panel);
        assert_eq!(panel.value("URL").as_deref(), Some("https://example.com/same"), "the URL field shows the new object's URL");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!((same(&url_and_note(&panel, a)), same(&url_and_note(&panel, b))), (SAME, SAME), "Enter commits the old URL to neither object");

        unfinished(&mut panel, "Note", "typed note");
        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        settle(&mut panel);
        assert_eq!(panel.value("Note").as_deref(), Some("same note"), "the Note field shows the new object's note");
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(
            (same(&url_and_note(&panel, a)), same(&url_and_note(&panel, b))),
            (SAME, SAME),
            "a click elsewhere commits the old note to neither object"
        );

        // Typed for the object that stays selected, the text applies.
        unfinished(&mut panel, "Note", "kept note");
        panel.frame();
        assert!(panel.focused("Note"), "the field keeps the focus while the selection stays");
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(url_and_note(&panel, a).1.as_deref(), Some("kept note"));
        unfinished(&mut panel, "URL", "https://example.com/kept");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(url_and_note(&panel, a).0.as_deref(), Some("https://example.com/kept"));
        assert_eq!(same(&url_and_note(&panel, b)), SAME);
    }

    /// File › Revert drops an unfinished note: the restored object keeps its id, URL and note, and a click elsewhere
    /// leaves the note as the file has it.
    #[test]
    fn file_revert_drops_an_unfinished_note() {
        let (mut app, a, _) = twins();
        let dir = vectorcraft_testkit::TempDir::new("attributes-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        run(&mut app, "shape.ellipse", json!({"x": 0, "y": 50, "width": 30, "height": 30}));
        run(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "Note", "typed note");
        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        settle(&mut panel);
        assert_eq!(panel.value("Note").as_deref(), Some("same note"), "the Note field shows the restored note");
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(same(&url_and_note(&panel, a)), SAME, "the reverted object keeps the file's note");
    }

    /// Undo drops an unfinished URL, though the object it takes away and the object made and selected after it have
    /// the same id and no URL: Enter leaves the new object without one.
    #[test]
    fn undo_drops_an_unfinished_url() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let a = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].as_u64().unwrap();
        run(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "URL", "https://example.com/typed");
        run(&mut panel.app(), "edit.undo", json!({}));
        let b = run(&mut panel.app(), "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].as_u64().unwrap();
        assert_eq!(b, a, "the new rectangle has the undone rectangle's id");
        run(&mut panel.app(), "select.set", json!({"ids": [b]}));
        settle(&mut panel);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(url_and_note(&panel, b).0.as_deref(), Some(""), "Enter leaves the new rectangle without a URL");
    }

    /// Redo drops an unfinished note, though the object keeps its id and the step Redo restores leaves its note as it
    /// was: a click elsewhere leaves that note.
    #[test]
    fn redo_drops_an_unfinished_note() {
        let (mut app, a, _) = twins();
        run(&mut app, "attributes.set", json!({"ids": [a], "url": "https://example.com/redone"}));
        run(&mut app, "edit.undo", json!({}));
        run(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "Note", "typed note");
        run(&mut panel.app(), "edit.redo", json!({}));
        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        settle(&mut panel);
        assert_eq!(panel.value("Note").as_deref(), Some("same note"), "the Note field shows the object's note");
        let at = below(&panel);
        panel.click_at(at);
        let (url, note) = url_and_note(&panel, a);
        assert_eq!(
            (url.as_deref(), note.as_deref()),
            (Some("https://example.com/redone"), Some("same note")),
            "Redo restores the URL and a click elsewhere keeps the note"
        );
    }

    /// The same objects selected in another order keep an unfinished note, and a click elsewhere gives it to both.
    #[test]
    fn an_unfinished_note_stays_when_the_same_objects_are_selected_in_another_order() {
        let (mut app, a, b) = twins();
        run(&mut app, "select.set", json!({"ids": [a, b]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "Note", "typed note");
        run(&mut panel.app(), "select.set", json!({"ids": [b, a]}));
        settle(&mut panel);
        assert_eq!(panel.value("Note").as_deref(), Some("typed note"), "the Note field keeps the unfinished note");
        let at = below(&panel);
        panel.click_at(at);
        let notes = (url_and_note(&panel, a).1, url_and_note(&panel, b).1);
        assert_eq!((notes.0.as_deref(), notes.1.as_deref()), (Some("typed note"), Some("typed note")), "both objects take the note");
    }

    /// Selecting a part of a symbol instance drops an unfinished note: a selected part takes no note, so selecting the
    /// instance again and clicking elsewhere leaves the instance's note.
    #[test]
    fn selecting_a_part_of_the_instance_drops_an_unfinished_note() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let left = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let right = run(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let instance = run(&mut app, "symbol.new", json!({"name": "Pair", "ids": [left, right], "type": "dynamic"}))["id"].as_u64().unwrap();
        run(&mut app, "attributes.set", json!({"ids": [instance], "note": "instance note"}));
        run(&mut app, "select.set", json!({"ids": [instance]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "Note", "typed note");
        run(&mut panel.app(), "symbol.instance.selectPart", json!({"id": instance, "path": [0]}));
        settle(&mut panel);
        assert_ne!(panel.value("Note").as_deref(), Some("typed note"), "the Note field drops the unfinished note");
        run(&mut panel.app(), "select.set", json!({"ids": [instance]}));
        settle(&mut panel);
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(url_and_note(&panel, instance).1.as_deref(), Some("instance note"), "the instance keeps its note");
    }
}
