use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::text_import::*;

pub(crate) mod test_support {
    use craft::ui::dialog::{HeldOk, OpenDialog};
    use serde_json::Value;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use crate::VectorcraftApp;

    include!("../../../ui-egui/src/tests/support/dialogs/text_import/test_support.rs");
}

mod tests {
    use super::test_support as host;
    use super::*;
    use vectorcraft_engine::doc::NodeKind;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/text_import/tests.rs");

    #[test]
    fn refused_text_import_does_not_change_the_next_files_options() {
        use craft::ui::dialog::HeldOk;
        use egui::accesskit::{Role, TreeUpdate};
        use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

        fn control(tree: &TreeUpdate, source: &str, role: Role, scope: Option<Rect>) -> Rect {
            fn plain(label: &str) -> &str {
                label.trim_end().trim_end_matches([':', '：']).trim_end()
            }
            let caption = crate::i18n::t(source);
            tree.nodes
                .iter()
                .map(|(_, node)| node)
                .filter(|node| node.role() == role && node.label().is_some_and(|label| plain(label) == plain(caption)))
                .filter_map(|node| {
                    let b = node.bounds()?;
                    Some(Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
                })
                .find(|rect| scope.is_none_or(|modal| modal.contains(rect.center())))
                .unwrap_or_else(|| panic!("missing {role:?} {caption:?} in {scope:?}"))
        }

        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let mut app = host::app();
        app.session.prefs.interface_language = "en".into();
        app.set_place_off_the_ui_thread(true);
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [rect]})).unwrap();
        let prior = json!({"platform": "windows", "characterSet": "unicode", "removeLineReturns": false, "removeParagraphReturns": false});
        app.ui.text_import = prior.clone();

        let ctx = app.ui_ctx().clone().unwrap();
        let mut time = 0.0;
        let mut frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
            time += 0.1;
            let raw = RawInput { events, time: Some(time), screen_rect: Some(screen), focused: true, ..Default::default() };
            crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.unwrap()
        };
        let settle = |app: &mut VectorcraftApp, frame: &mut dyn FnMut(&mut VectorcraftApp, Vec<Event>) -> TreeUpdate| {
            for _ in 0..5 {
                frame(app, vec![]);
            }
            frame(app, vec![])
        };
        let click = |app: &mut VectorcraftApp, frame: &mut dyn FnMut(&mut VectorcraftApp, Vec<Event>) -> TreeUpdate, pos| {
            frame(app, vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(app, vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
            }
            frame(app, vec![]);
        };
        let press = |app: &mut VectorcraftApp, frame: &mut dyn FnMut(&mut VectorcraftApp, Vec<Event>) -> TreeUpdate, key, modifiers| {
            for pressed in [true, false] {
                frame(app, vec![Event::ModifiersChanged(modifiers), Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
            }
        };

        let file = json!({"name": "notes.txt", "dataBase64": vectorcraft_format::base64_encode(b"one    two")});
        let mut replace = file.clone();
        replace["replace"] = json!(true);
        settle(&mut app, &mut frame);
        assert_eq!(app.run("file.place", replace).unwrap()["dialog"], KIND);
        let tree = settle(&mut app, &mut frame);
        let modal = control(&tree, "Text Import Options", Role::Dialog, None);
        assert!(screen.expand(0.5).contains_rect(modal));
        let checkbox = control(&tree, "Replace", Role::CheckBox, Some(modal));
        click(&mut app, &mut frame, checkbox.center());
        let tree = settle(&mut app, &mut frame);
        let number = control(&tree, "or more spaces with a tab", Role::SpinButton, Some(modal));
        let ok = control(&tree, "OK", Role::Button, Some(modal));
        click(&mut app, &mut frame, number.center());
        press(&mut app, &mut frame, Key::A, Modifiers::COMMAND);
        frame(&mut app, vec![Event::ModifiersChanged(Modifiers::NONE), Event::Text("4".into())]);
        press(&mut app, &mut frame, Key::Tab, Modifiers::NONE);
        settle(&mut app, &mut frame);
        let fields = host::fields(&app, KIND);
        assert_eq!(fields["replaceSpaces"], true, "actual toggle");
        assert_eq!(fields["spaces"].as_f64(), Some(4.0), "actual focused text");

        // The original drawing is still open, but an automation command removed the Replace target.
        app.run("select.set", json!({"ids": []})).unwrap();
        let history = app.session.doc().unwrap().history.undo.len();
        click(&mut app, &mut frame, ok.center());
        let tree = settle(&mut app, &mut frame);
        let opened = host::open_dialog(&app, KIND).expect("the refusal kept the dialog open");
        let refusal = app.dialogs().unwrap().with(|h| h.held_state(opened.id));
        assert!(
            matches!(refusal, Some(HeldOk::Refused(reason)) if reason.as_str().contains("select the one object")),
            "expected Replace target refusal"
        );
        assert_eq!(app.session.doc().unwrap().history.undo.len(), history, "refused import did not edit the document");
        let modal = control(&tree, "Text Import Options", Role::Dialog, None);
        let cancel = control(&tree, "Cancel", Role::Button, Some(modal));
        click(&mut app, &mut frame, cancel.center());
        settle(&mut app, &mut frame);
        assert!(!host::is_open(&app, KIND), "Cancel closed the refusal");
        assert_eq!(app.run("file.place", file).unwrap()["dialog"], KIND);
        let fields = host::fields(&app, KIND);
        assert_eq!((fields["replaceSpaces"].as_bool(), fields["spaces"].as_f64()), (Some(false), Some(3.0)));
        assert_eq!(app.ui.text_import, prior, "only accepted settings are remembered");
    }

    #[test]
    fn placing_a_text_file_asks_for_the_import_options_then_places_area_type() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let text = b"one\r\ntwo\r\n\r\nthree\r\n";
        let file = json!({"name": "notes.txt", "dataBase64": vectorcraft_format::base64_encode(text)});
        let r = app.run("file.place", file).unwrap();
        assert_eq!(r["dialog"], KIND);
        let fields = host::fields(&app, KIND);
        assert_eq!((&fields["characterSet"], &fields["replaceSpaces"]), (&json!("unicode"), &json!(false)));
        host::set(&app, KIND, "removeLineReturns", json!(true));
        host::set(&app, KIND, "removeParagraphReturns", json!(true));
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        assert_eq!(placed_text(&app).as_deref(), Some("one two\nthree"), "one paragraph per block");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), 1);
        assert_eq!(app.ui.text_import["removeLineReturns"], true, "remembered for the next file");
    }

    #[test]
    fn normal_text_place_options_wait_for_the_original_drawing() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let file = json!({"name": "notes.txt", "dataBase64": vectorcraft_format::base64_encode(b"one\r\ntwo")});
        assert_eq!(app.run("file.place", file).unwrap()["dialog"], KIND);
        host::set(&app, KIND, "removeLineReturns", json!(true));
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let error = host::confirm(&mut app, KIND).expect_err("the other drawing must not receive the file");
        assert!(error.contains("original drawing"), "{error}");
        assert!(placed_text(&app).is_none());
        assert_eq!(host::fields(&app, KIND)["removeLineReturns"], true);
        app.run("document.activate", json!({"index": 0})).unwrap();
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(placed_text(&app).as_deref(), Some("one two"));
    }

    /// Every character set is a choice: one confirmed last comes back on the next text file and
    /// decodes it, an unknown remembered value falls back to Unicode, and with Show Import Options
    /// off the remembered set is the one the file is placed with.
    #[test]
    fn a_remembered_character_set_comes_back_and_places_the_file() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let file = json!({"name": "notes.txt", "dataBase64": vectorcraft_format::base64_encode(&[0x93, 0xFA, 0x96, 0x7B])});
        app.ui.text_import = json!({"characterSet": "shiftJis", "platform": "windows"});
        app.run("file.place", file.clone()).unwrap();
        assert_eq!(host::fields(&app, KIND)["characterSet"], "shiftJis");
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(placed_text(&app).as_deref(), Some("日本"));
        assert_eq!(last_options(&app)["characterSet"], "shiftJis", "remembered for Show Import Options off");
        app.ui.text_import = json!({"characterSet": "latin9"});
        app.run("file.place", file).unwrap();
        assert_eq!(host::fields(&app, KIND)["characterSet"], "unicode");
    }

    /// A text file dropped on a canvas is placed by the dialog's OK in the document it was dropped
    /// on, even when another document became active meanwhile.
    #[test]
    fn a_dropped_text_files_ok_places_in_the_document_it_was_dropped_on() {
        use crate::place::{DropAt, DropTarget};
        let mut app = host::app();
        for _ in 0..2 {
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        }
        app.session.set_active(0);
        let st = app.session.doc().unwrap();
        let target = DropTarget::Place(DropAt { doc: st.uid, reverts: st.reverts, at: craft_geom::Point::new(100.0, 100.0), embed: true });
        crate::place::drop_files(&mut app, vec![(target, ("notes.txt".into(), None, b"one".to_vec()))]);
        assert!(host::is_open(&app, KIND));
        app.session.set_active(1);
        host::confirm(&mut app, KIND).unwrap();
        let objects = |i: usize| app.session.documents()[i].doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum::<usize>();
        assert_eq!((objects(0), objects(1)), (1, 0), "placed in the document it was dropped on");
        assert_eq!(app.session.active_index(), Some(0));
    }

    /// File › Open of a text file asks for its import options, starting from the ones confirmed
    /// last, and opens nothing until OK: OK opens a new document of its text read with them and
    /// remembers them, and Cancel opens nothing. Text files opened together are asked about one at
    /// a time. An RTF file opens without asking.
    #[test]
    fn opening_a_text_file_asks_for_the_import_options_then_opens_a_document() {
        let mut app = host::app();
        app.ui.text_import = json!({"characterSet": "shiftJis", "platform": "windows"});
        let text = [b"\x93\xFA\x96\x7B\r\n".as_slice(), b"one\r\n\r\ntwo"].concat();
        assert_eq!(crate::io::open_bytes(&mut app, "notes.txt", &text, None).unwrap(), Value::Null);
        assert!(app.session.documents().is_empty(), "nothing opens before OK");
        assert_eq!(host::fields(&app, KIND)["characterSet"], "shiftJis");
        host::set(&app, KIND, "removeParagraphReturns", json!(true));
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(placed_text(&app).as_deref(), Some("日本\none\ntwo"), "decoded as Shift JIS, the blank line dropped");
        assert_eq!(app.ui.text_import["removeParagraphReturns"], true, "remembered for the next file");
        assert_eq!(app.session.doc().unwrap().title(), "notes.txt");

        // Two text files opened together are asked about in turn: Cancel on the first opens
        // nothing, and the second is asked about next.
        crate::io::open_bytes(&mut app, "other.txt", b"three", None).unwrap();
        crate::io::open_bytes(&mut app, "last.txt", b"four", None).unwrap();
        assert!(host::is_open(&app, KIND));
        host::cancel(&app, KIND);
        let ctx = app.ui_ctx().clone().unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.documents().len(), 1, "Cancel opens nothing");
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!((app.session.documents().len(), placed_text(&app).as_deref()), (2, Some("four")));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(!host::is_open(&app, KIND), "no file is left to ask about");

        let rtf = br"{\rtf1 Rich {\b words}}";
        crate::io::open_bytes(&mut app, "rich.rtf", rtf, None).unwrap();
        assert!(!host::is_open(&app, KIND));
        assert_eq!((app.session.documents().len(), placed_text(&app).as_deref()), (3, Some("Rich words")));
    }
}
