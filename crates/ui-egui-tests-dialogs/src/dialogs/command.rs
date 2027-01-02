use craft::ui::{dialog::DialogId, patterns::form_dialogs::HostedParamDialog};
use serde_json::Value;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use serde_json::json;
    use vectorcraft_doc::{NodeKind, TextFlow, VerticalAlign};
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/command/tests.rs");

    /// The text area of node `$id`.
    macro_rules! area {
        ($app:expr, $id:expr) => {
            match &$app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId($id)).unwrap().kind {
                NodeKind::Text(t) => &t.area,
                _ => panic!("text"),
            }
        };
    }

    /// The top-left pixel of the selected raster.
    fn corner(app: &VectorcraftApp) -> [u8; 4] {
        pixel(app, false)
    }

    #[test]
    fn hosted_commands_keep_actual_keyboard_edits_until_ok() {
        use egui::accesskit::Role;
        use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let type_and_accept = |app: &mut VectorcraftApp, command: &str, name: &str, role: Role, value: &str, preview: bool| {
            let ctx = app.ui_ctx().clone().unwrap();
            let time = std::cell::Cell::new(0.0);
            let frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
                ctx.enable_accesskit();
                time.set(time.get() + 0.1);
                crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time.get()), screen_rect: Some(viewport), ..Default::default() })
            };
            let locate = |app: &mut VectorcraftApp, label: &str, role: Role| {
                frame(app, vec![]);
                let nodes = frame(app, vec![]).platform_output.accesskit_update.unwrap().nodes;
                let node = nodes
                    .iter()
                    .map(|(_, node)| node)
                    .find(|node| {
                        node.role() == role
                            && (node.label() == Some(label)
                                || node.labelled_by().iter().any(|id| nodes.iter().any(|(key, name)| key == id && name.label() == Some(label))))
                    })
                    .unwrap_or_else(|| panic!("{command}: missing {role:?} {label}"));
                let b = node.bounds().unwrap();
                let at = pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
                assert!(viewport.contains(at), "{command}: {label} is reachable");
                at
            };
            let click = |app: &mut VectorcraftApp, at: Pos2| {
                frame(app, vec![Event::PointerMoved(at)]);
                for pressed in [true, false] {
                    frame(app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
                }
                frame(app, vec![]);
            };
            frame(app, vec![]);
            assert_eq!(ctx.content_rect(), viewport);
            crate::menus::invoke(app, command, json!({}));
            let id = id_of(app);
            if preview {
                let toggle = locate(app, "Preview", Role::CheckBox);
                click(app, toggle);
                assert!(app.session.in_interaction(), "{command}: pointer turns Preview on");
            }
            let at = locate(app, name, role);
            click(app, at);
            frame(app, vec![Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
            frame(app, vec![Event::Text(value.to_owned())]);
            frame(app, vec![Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
            frame(app, vec![]);
            let live_columns = preview.then(|| cols(app));
            let ok = locate(app, "OK", Role::Button);
            click(app, ok);
            frame(app, vec![]);
            assert!(app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).is_none()), "{command}: OK closes the dialog");
            live_columns
        };

        let (mut repeat, _) = prepared("object.repeat.options");
        let preview = type_and_accept(&mut repeat, "object.repeat.options", "Columns", Role::SpinButton, "5", true);
        let (mut selection, _) = prepared("select.save");
        type_and_accept(&mut selection, "select.save", "Name", Role::TextInput, "Typed selection", false);
        let saved = &selection.session.active().unwrap().doc.saved_selections;
        assert_eq!((preview, cols(&repeat), saved.last().map(|s| s.name.as_str())), (Some(5), 5, Some("Typed selection")));
    }

    /// Each row of a command's dialog, set as automation sets it and confirmed, reaches the engine under its
    /// own name.
    #[test]
    fn a_parameter_row_sets_its_commands_param() {
        struct Row {
            command: &'static str,
            field: &'static str,
            value: Value,
            effect: fn(&VectorcraftApp, u64) -> bool,
        }
        let rows = [
            Row {
                command: "text.areaOptions",
                field: "verticalAlign",
                value: json!("center"),
                effect: |app, id| area!(app, id).vertical_align == VerticalAlign::Center,
            },
            Row {
                command: "text.areaOptions",
                field: "firstBaseline",
                value: json!("emBoxHeight"),
                effect: |app, id| area!(app, id).first_baseline == vectorcraft_doc::FirstBaseline::EmBoxHeight,
            },
            Row { command: "text.areaOptions", field: "flow", value: json!("rows"), effect: |app, id| area!(app, id).flow == TextFlow::Rows },
            Row { command: "object.rasterize", field: "background", value: json!("white"), effect: |app, _| corner(app) == [255, 255, 255, 255] },
            Row {
                command: "object.mesh.create",
                field: "appearance",
                value: json!("center"),
                effect: |app, _| {
                    let st = app.session.active().unwrap();
                    st.selection.objects.iter().any(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Mesh(_))))
                },
            },
            Row {
                command: "object.repeat.options",
                field: "gridType",
                value: json!("brickByRow"),
                effect: |app, _| crate::panels::pattern_options::repeat_fields(app).unwrap().1["gridType"] == json!("brickByRow"),
            },
        ];
        for row in rows {
            let (mut app, id) = prepared(row.command);
            // A click on the menu row: Create Gradient Mesh… carries the values its dialog opens on.
            let item = crate::menus::menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some(row.command)).expect("a menu row");
            let (cmd, p) = crate::menus::click_target(&item.label, row.command, &item.params);
            crate::menus::invoke(&mut app, &cmd, p);
            set(&mut app, row.field, row.value);
            answer_ok(&mut app);
            assert!((row.effect)(&app, id), "{} {}", row.command, row.field);
            assert!(app.command_dialog_id().is_none(), "{}: OK closed the dialog", row.command);
        }
    }

    /// Area Type Options: a Row Gutter of its own is sent as set, and one left as it opened follows the Gutter.
    #[test]
    fn a_row_gutter_left_as_opened_follows_the_gutter() {
        let (mut app, id) = prepared("text.areaOptions");
        let gutters = |app: &VectorcraftApp| (area!(app, id).gutter, area!(app, id).row_gutter);
        crate::menus::invoke(&mut app, "text.areaOptions", json!({}));
        set(&mut app, "rowGutter", json!(30.0));
        answer_ok(&mut app);
        assert_eq!(gutters(&app), (18.0, Some(30.0)));
        // Rows with a gutter of their own keep it when only the Gutter changes.
        crate::menus::invoke(&mut app, "text.areaOptions", json!({}));
        set(&mut app, "gutter", json!(12.0));
        answer_ok(&mut app);
        assert_eq!(gutters(&app), (12.0, Some(30.0)));
        // Without one, a changed Gutter is the rows' too.
        app.run("text.areaOptions", json!({"gutter": 18})).unwrap();
        crate::menus::invoke(&mut app, "text.areaOptions", json!({}));
        set(&mut app, "gutter", json!(10.0));
        answer_ok(&mut app);
        assert_eq!(gutters(&app), (10.0, None));
    }

    /// #2651: with Preview on, the repeat on the canvas follows the fields while the dialog is open; Cancel puts it
    /// back without a step of history; OK keeps what was previewed as one step.
    #[test]
    fn grid_repeat_options_preview_on_the_canvas() {
        let (mut app, _) = prepared("object.repeat.options");
        let steps = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(3));
        assert_eq!(cols(&app), 3, "the canvas shows 3 columns while the dialog is open");
        assert!(app.session.in_interaction());
        set(&mut app, "cols", json!(4));
        assert_eq!(cols(&app), 4, "and follows the next edit");
        answer_cancel(&mut app);
        assert_eq!(cols(&app), 2, "Cancel restores the original repeat");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "and adds no undo step");
        assert!(!app.session.in_interaction());
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(5));
        answer_ok(&mut app);
        assert_eq!(cols(&app), 5);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(cols(&app), 2, "one Undo takes the whole change back");
    }

    /// Once File > Revert replaced the document's content, Grid Repeat Options neither previews its values on the
    /// restored repeat nor applies them on OK, which stays open with the reason; a dialog opened after the revert
    /// applies its values.
    #[test]
    fn grid_repeat_options_refuse_values_from_before_file_revert() {
        let (mut app, id) = prepared("object.repeat.options");
        let dir = vectorcraft_testkit::TempDir::new("grid-repeat-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(3));
        assert_eq!(cols(&app), 3);

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(cols(&app), 2, "the restored repeat");
        set(&mut app, "cols", json!(4));
        assert_eq!(cols(&app), 2, "no preview on the restored repeat");
        assert!(!app.session.in_interaction());
        let undo = app.session.active().unwrap().history.undo.len();
        let dialog = id_of(&app);
        answer_ok(&mut app);
        assert_eq!(cols(&app), 2, "OK leaves the restored repeat as it was");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));

        answer_cancel(&mut app);
        assert_eq!(cols(&app), 2, "Cancel rolls nothing back on the restored repeat");
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(5));
        answer_ok(&mut app);
        assert_eq!(cols(&app), 5, "a dialog opened after the revert applies its values");
    }

    /// Cancel in the Repeat Options that a make opened undoes nothing once File > Revert replaced the document's
    /// content: the restored document and its history stay as the revert left them.
    #[test]
    fn repeat_make_cancel_after_file_revert_leaves_the_restored_document() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("repeat-make-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.command_dialog_label(), Some("Repeat Options"));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let st = app.session.doc().unwrap();
        let (restored, undo, redo) = (st.doc.clone(), st.history.undo.len(), st.history.redo.len());
        answer_cancel(&mut app);
        let st = app.session.doc().unwrap();
        assert!(app.command_dialog_id().is_none());
        assert_eq!(st.doc, restored, "Cancel leaves the restored document");
        assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, redo), "Cancel leaves the history");
    }

    /// Radial and Mirror Repeat Options have a Preview checkbox that starts off: a field then applies on OK only. With it
    /// on they preview as Grid Repeat Options does: the canvas follows the field, and Cancel puts the repeat back
    /// without a step.
    #[test]
    fn radial_and_mirror_repeat_options_preview_once_the_box_is_on() {
        for (make, key, first, next, last) in [
            ("object.repeat.radial", "instances", json!(4), json!(7), json!(9)),
            ("object.repeat.mirror", "angle", json!(90.0), json!(45.0), json!(30.0)),
        ] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            app.run(make, json!({"ids": [id], key: first})).unwrap();
            let value = |app: &VectorcraftApp| crate::panels::pattern_options::repeat_fields(app).unwrap().1[key].clone();
            assert_eq!(value(&app), first, "{make}");
            let steps = app.session.doc().unwrap().history.undo.len();

            crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
            set(&mut app, key, next.clone());
            assert_eq!(value(&app), first, "{make}: nothing previews while the box is off");
            assert!(!app.session.in_interaction(), "{make}");
            set(&mut app, "preview", json!(true));
            assert_eq!(value(&app), next, "{make}: the canvas follows the field");
            assert!(app.session.in_interaction(), "{make}");
            answer_cancel(&mut app);
            assert_eq!(value(&app), first, "{make}: Cancel puts the repeat back");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "{make}: without a step");

            for (preview, wanted, made) in [(true, &next, 1), (false, &last, 2)] {
                crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
                set(&mut app, "preview", json!(preview));
                set(&mut app, key, wanted.clone());
                answer_ok(&mut app);
                assert_eq!(&value(&app), wanted, "{make}: OK applies the field with Preview {preview}");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + made, "{make}: OK is one step with Preview {preview}");
                assert!(!app.session.in_interaction(), "{make}");
            }
        }
    }

    /// Object › Repeat › Radial, Grid and Mirror make the repeat at once. With Preferences › General › Repeat › Open
    /// Repeat Options After Making a Repeat on, Repeat Options then opens on the new repeat: OK applies its values
    /// after the make, and Cancel takes the repeat back when the make was a standalone edit.
    #[test]
    fn repeat_options_open_after_making_a_repeat_with_the_preference() {
        for (make, key, next) in [
            ("object.repeat.radial", "instances", json!(5)),
            ("object.repeat.grid", "cols", json!(4)),
            ("object.repeat.mirror", "angle", json!(30.0)),
        ] {
            for on in [false, true] {
                let mut app = windowed();
                app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
                app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": on})).unwrap();
                let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
                app.run("select.set", json!({"ids": [id]})).unwrap();
                let (before, steps) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.undo.len());
                crate::menus::invoke(&mut app, make, json!({}));
                assert!(repeat_value(&app, key).is_some(), "{make}: the repeat is made");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "{make}");
                if !on {
                    assert!(app.command_dialog_id().is_none(), "{make}: no dialog while the preference is off");
                    continue;
                }
                assert_eq!(app.command_dialog_label(), Some("Repeat Options"), "{make}");
                answer_cancel(&mut app);
                assert!(app.command_dialog_id().is_none());
                assert!(repeat_value(&app, key).is_none(), "{make}: Cancel takes the repeat back");
                assert_eq!(app.session.doc().unwrap().doc, before, "{make}: the document is as it was");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "{make}");

                app.run("select.set", json!({"ids": [id]})).unwrap();
                crate::menus::invoke(&mut app, make, json!({}));
                set(&mut app, "preview", json!(true));
                set(&mut app, key, next.clone());
                assert_eq!(repeat_value(&app, key), Some(next.clone()), "{make}: the canvas follows the field");
                answer_cancel(&mut app);
                assert!(!app.session.in_interaction(), "{make}");
                assert_eq!(app.session.doc().unwrap().doc, before, "{make}: Cancel takes back the preview and the make");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "{make}");

                app.run("select.set", json!({"ids": [id]})).unwrap();
                crate::menus::invoke(&mut app, make, json!({}));
                set(&mut app, key, next.clone());
                answer_ok(&mut app);
                assert_eq!(repeat_value(&app, key), Some(next.clone()), "{make}: OK applies the dialog's value");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 2, "{make}: the make and the options");
            }
        }
    }

    /// A make inside an open undo group joins the group's step: Cancel in the Repeat Options it opens undoes nothing,
    /// so the group's earlier edits stay.
    #[test]
    fn cancel_repeat_options_keeps_earlier_edits_in_an_open_group() {
        for make in ["object.repeat.radial", "object.repeat.grid", "object.repeat.mirror"] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
            let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            app.run("edit.undoGroup.begin", json!({})).unwrap();
            let earlier = app.run("shape.rectangle", json!({"x": 80, "y": 80, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            let steps = app.session.doc().unwrap().history.undo.len();
            app.run("select.set", json!({"ids": [source]})).unwrap();
            crate::menus::invoke(&mut app, make, json!({}));
            assert_eq!(app.command_dialog_label(), Some("Repeat Options"), "{make}");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "{make}: the make joined the group");
            let made = app.session.doc().unwrap().doc.clone();

            answer_cancel(&mut app);
            let st = app.session.doc().unwrap();
            assert!(app.command_dialog_id().is_none());
            assert_eq!(st.doc, made, "{make}: the repeat stays");
            assert!(st.doc.node(vectorcraft_doc::NodeId(earlier)).is_some(), "{make}: the earlier edit stays");
            assert_eq!(st.history.undo.len(), steps, "{make}: the group's undo step stays");
            app.run("edit.undoGroup.end", json!({})).unwrap();
        }
    }

    /// Inside an open undo group, the make and the values OK applies are the group's one undo step.
    #[test]
    fn repeat_options_ok_after_a_make_joins_the_open_group() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let (before, steps) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.undo.len());
        app.run("edit.undoGroup.begin", json!({})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        set(&mut app, "cols", json!(5));
        answer_ok(&mut app);
        app.run("edit.undoGroup.end", json!({})).unwrap();
        assert_eq!(cols(&app), 5);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "one step for the group");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, before);
    }

    /// An undo group opened after the make keeps Cancel from undoing it, and the status bar says why.
    #[test]
    fn cancel_repeat_options_reports_an_undo_group_opened_after_the_make() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.command_dialog_label(), Some("Repeat Options"));
        let made = app.session.active().unwrap().history.step();
        assert!(repeat_value(&app, "cols").is_some(), "the repeat was made before the group opened");
        app.run("edit.undoGroup.begin", json!({})).unwrap();

        answer_cancel(&mut app);

        assert!(app.command_dialog_id().is_none());
        assert!(repeat_value(&app, "cols").is_some(), "the repeat stays");
        assert_eq!(app.session.active().unwrap().history.step(), made);
        assert_eq!(app.ui.status, "Cancel did not undo the repeat because another edit is in progress.");
        app.run("edit.undoGroup.end", json!({})).unwrap();
    }

    /// A Shape Builder merge still computed on another thread when Cancel runs is applied and kept, and the repeat
    /// stays.
    #[test]
    fn cancel_repeat_options_keeps_a_merge_on_another_thread() {
        use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
        let mut app = windowed();
        app.run("file.new", json!({"width": 800, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let shapes: Vec<Value> =
            (0..40).map(|k| app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone()).collect();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        let steps = app.session.doc().unwrap().history.undo.len();
        app.run("select.set", json!({"ids": shapes})).unwrap();
        app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
        let view = app.view_info();
        let at =
            |kind| PointerEvent { kind, pos: craft_geom::Point::new(15.0, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
        crate::canvas::dispatch(&mut app, &at(PointerKind::Move), view);
        app.session.tool_poll(view, true).unwrap();
        crate::canvas::dispatch(&mut app, &at(PointerKind::Down), view);
        crate::canvas::dispatch(&mut app, &at(PointerKind::Up), view);
        assert!(app.session.tool_editing(), "the merge is being computed");

        answer_cancel(&mut app);
        let history = &app.session.doc().unwrap().history;
        assert_eq!(history.undo.len(), steps + 1, "the merge is a step after the make");
        assert_eq!(history.undo.last().unwrap().label, "Shape Builder");
        assert_eq!(app.ui.status, "Cancel did not undo the repeat because the history changed after it was made.");
    }

    #[test]
    fn cancel_repeat_options_reports_an_interaction_opened_after_the_make() {
        let mut app = windowed();
        app.run("file.new", json!({})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert!(repeat_value(&app, "cols").is_some());
        let made = app.session.active().unwrap().history.step();
        app.session.begin_interaction("Another edit").unwrap();
        assert!(app.session.active().unwrap().undo_group.is_none());

        answer_cancel(&mut app);

        assert!(app.command_dialog_id().is_none());
        assert!(app.session.in_interaction());
        assert!(repeat_value(&app, "cols").is_some());
        assert_eq!(app.session.active().unwrap().history.step(), made);
        assert_eq!(app.ui.status, "Cancel did not undo the repeat because another edit is in progress.");
    }

    #[test]
    fn repeat_options_records_a_selection_based_action_step() {
        let (mut app, _) = prepared("object.repeat.options");
        let start = app.session.journal.len();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(5));
        answer_ok(&mut app);

        let steps = app.session.journal_for_action(start);
        let options: Vec<_> = steps.iter().filter(|(command, _)| command == "object.repeat.options").collect();
        assert_eq!(options.len(), 1, "the action records only the confirmed options");
        assert_eq!(options[0].1["cols"], json!(5));
        assert!(options[0].1.get("ids").is_none(), "the action follows the playback selection");
    }

    #[test]
    fn post_make_repeat_options_refuse_to_edit_a_reused_id() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [source]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        let made = app.session.active().unwrap().selection.objects[0];
        let dialog = id_of(&app);

        app.run("edit.undo", json!({})).unwrap();
        let replacement = app.run("object.repeat.grid", json!({"ids": [source], "cols": 3})).unwrap();
        assert_eq!(replacement["id"].as_u64(), Some(made.0), "the replacement reused the target ID");
        set(&mut app, "cols", json!(5));
        set(&mut app, "preview", json!(true));
        assert_eq!(cols(&app), 3, "Preview leaves the replacement alone");
        answer_ok(&mut app);
        assert_eq!(cols(&app), 3, "OK leaves the replacement alone");
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Refused(_))));
    }

    #[test]
    fn cancel_repeat_options_keeps_the_make_when_another_document_is_active() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [source]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert!(repeat_value(&app, "cols").is_some());
        let opening = app.session.active().unwrap();
        let (opening_uid, opening_doc, opening_step) = (opening.uid, opening.doc.clone(), opening.history.step());

        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let other = app.session.active().unwrap();
        let (other_uid, other_doc, other_step) = (other.uid, other.doc.clone(), other.history.step());
        let start = app.session.journal.len();
        answer_cancel(&mut app);

        let opening = app.session.documents().iter().find(|st| st.uid == opening_uid).unwrap();
        assert_eq!(opening.doc, opening_doc);
        assert_eq!(opening.history.step(), opening_step);
        let other = app.session.active().unwrap();
        assert_eq!(other.uid, other_uid);
        assert_eq!(other.doc, other_doc);
        assert_eq!(other.history.step(), other_step);
        assert_eq!(app.ui.status, "Cancel did not undo the repeat because another document is active.");
        assert!(app.session.journal_for_action(start).iter().all(|(command, _)| command != "edit.undo"));
    }

    /// Cancel takes the new repeat back only while the make is still the document's last edit: an edit made while
    /// the dialog is open stays, and so does the repeat. An edit made after the make was undone stays too, though it
    /// leaves as many undo steps as the make did.
    #[test]
    fn cancel_after_another_edit_keeps_that_edit() {
        for undo_first in [false, true] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            crate::menus::invoke(&mut app, "object.repeat.radial", json!({}));
            assert!(app.command_dialog_id().is_some());
            let made = app.session.doc().unwrap().history.undo.len();
            if undo_first {
                app.run("edit.undo", json!({})).unwrap();
            }
            let other = app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            let steps = app.session.doc().unwrap().history.undo.len();
            assert_eq!(steps == made, undo_first, "the other edit leaves the make's depth only after an undo");
            app.run("select.set", json!({"ids": [id]})).unwrap();
            answer_cancel(&mut app);
            assert_eq!(app.ui.status, "Cancel did not undo the repeat because the history changed after it was made.");
            assert_eq!(repeat_value(&app, "instances").is_some(), !undo_first, "the repeat stays unless it was undone");
            assert!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(other)).is_some(), "the other edit stays");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "nothing is undone");
        }
    }

    /// With the history at its limit, a make trims the oldest step and leaves as many steps as before; Repeat Options
    /// still opens on the new repeat, and Cancel takes it back.
    #[test]
    fn repeat_options_open_after_making_with_a_full_history() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "historyStates", "value": 5})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let mut id = 0;
        for x in 0..6 {
            id = app.run("shape.rectangle", json!({"x": 10 + 30 * x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        }
        let steps = app.session.doc().unwrap().history.undo.len();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "the history was full");
        assert_eq!(app.command_dialog_label(), Some("Repeat Options"));
        answer_cancel(&mut app);
        assert!(repeat_value(&app, "cols").is_none(), "Cancel takes the repeat back");
    }

    /// With Open Repeat Options After Making a Repeat on, a make that fails shows its error and opens no dialog.
    #[test]
    fn repeat_make_with_the_preference_reports_a_failed_make() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": []})).unwrap();
        app.ui.status.clear();
        let (before, steps) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.undo.len());
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert!(app.command_dialog_id().is_none(), "no dialog opens");
        assert!(!app.ui.status.is_empty(), "the status bar shows the error");
        assert_eq!(app.session.doc().unwrap().doc, before, "no repeat is made");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps);
    }

    /// Params that are not an object are refused with Open Repeat Options After Making a Repeat on as they are with
    /// it off: no repeat is made and no dialog opens.
    #[test]
    fn repeat_make_with_params_that_are_not_an_object_is_refused() {
        let run = |on: bool| {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400, "created": null})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": on})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            crate::menus::invoke(&mut app, "object.repeat.grid", json!([]));
            let st = app.session.doc().unwrap();
            (app.command_dialog_id().is_some(), st.doc.clone(), st.history.undo.len())
        };
        let (off, on) = (run(false), run(true));
        assert!(!on.0, "no dialog opens");
        assert_eq!(on.2, 1, "the rectangle is the only undo step: no repeat is made");
        assert_eq!(on, off, "the call does what it does with the preference off");
    }

    /// Repeat Options refuses to open for a document that is not the active one.
    #[test]
    fn repeat_options_refuse_an_inactive_target_document() {
        let (mut app, _) = prepared("object.repeat.options");
        let inactive = app.session.active().unwrap().uid;
        app.run("file.new", json!({})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("object.repeat.grid", json!({"ids": [source["id"]]})).unwrap();

        let error = app.run("ui.paramDialog", json!({"command": "object.repeat.options", "params": {"__doc": inactive, "cols": 4}})).unwrap_err();
        assert!(error.contains("Activate the target document before opening this dialog."));
        assert!(app.command_dialog_id().is_none());
    }

    #[test]
    fn repeat_options_refuse_a_selection_that_includes_a_repeater() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let boundary = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("select.set", json!({"ids": [boundary["id"], source["id"]]})).unwrap();
        let repeater_id = app.run("object.repeater.make", json!({})).unwrap()["id"].clone();
        let rect = app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 20, "height": 20})).unwrap();
        let grid = app.run("object.repeat.grid", json!({"ids": [rect["id"]]})).unwrap();
        app.run("select.set", json!({"ids": [grid["id"], repeater_id]})).unwrap();

        let error = app.run("ui.paramDialog", json!({"command": "object.repeat.options", "params": {"cols": 3}})).unwrap_err();
        assert!(error.contains("Select a repeat to open Repeat Options."));
        assert!(app.command_dialog_id().is_none());
    }

    /// Typing in progress that a make ends is an undo step of its own, and so is the make when it changes the document.
    /// Cancel takes back the make and its journal entry and leaves the typing in place, also when the make changed
    /// nothing and the typing is the newest step.
    #[test]
    fn repeat_make_cancel_keeps_typing_the_make_ended() {
        // The selected repeat is a Mirror with the default values: Grid changes it, and Mirror leaves it as it is.
        for (make, make_steps) in [("object.repeat.grid", 1), ("object.repeat.mirror", 0)] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
            let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            let mirror = app.run("object.repeat.mirror", json!({"ids": [source["id"]]})).unwrap();
            app.run("select.set", json!({"ids": [mirror["id"]]})).unwrap();
            let steps = app.session.doc().unwrap().history.undo.len();
            let start = app.session.journal.len();
            // The engine ends only a typing interaction before another edit; what it previews does not matter here.
            app.session.begin_interaction("Typing").unwrap();
            app.session.preview("artboard.rename", &json!({"index": 0, "name": "Typed"})).unwrap();
            let typed = app.session.doc().unwrap().doc.clone();

            crate::menus::invoke(&mut app, make, json!({}));
            assert_eq!(app.command_dialog_label(), Some("Repeat Options"));
            let made = app.session.doc().unwrap().history.undo.len();
            assert_eq!(made, steps + 1 + make_steps, "{make}: a step for the typing and one for a make that changes the repeat");
            answer_cancel(&mut app);
            assert_eq!(app.session.doc().unwrap().doc, typed, "{make}: Cancel keeps the typing");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "{make}");
            let journaled = app.session.journal.since(start).iter().filter(|(id, _)| id == make || id == "edit.undo").count();
            assert_eq!(journaled, 0, "{make}: neither the make nor Cancel's Undo stays in the journal");
        }
    }

    /// Cancel after a make that changed nothing leaves the earlier steps and their Redo alone, and takes the make out
    /// of the journal while it is the last entry. The status bar tells when a recording keeps the make.
    #[test]
    fn repeat_make_cancel_after_an_unchanged_make_keeps_the_earlier_steps() {
        use crate::panels::actions::{START_RECORDING, STOP_RECORDING};

        let kept = "Cancel did not undo the repeat because an Action has recorded it.";
        // Whether a recording runs during the make, the command run after it, how many makes stay in the journal and
        // what the status bar shows.
        let cases = [
            (false, None, 0, ""),
            (true, None, 0, ""),
            (false, Some(START_RECORDING), 1, ""),
            (true, Some(STOP_RECORDING), 1, kept),
            (true, Some("select.none"), 1, kept),
            (false, Some("select.none"), 1, ""),
        ];
        for (recording, after_make, makes, status) in cases {
            let case = format!("recording: {recording}, then {after_make:?}");
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
            let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            let mirror = app.run("object.repeat.mirror", json!({"ids": [source["id"]]})).unwrap();
            app.run("select.set", json!({"ids": [mirror["id"]]})).unwrap();
            app.run("object.nudge", json!({"dx": 3, "dy": 0})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            let before = app.session.doc().unwrap().doc.clone();
            let step = app.session.active().unwrap().history.step();
            let start = app.session.journal.len();
            if recording {
                app.run(START_RECORDING, json!({})).unwrap();
            }

            crate::menus::invoke(&mut app, "object.repeat.mirror", json!({}));
            assert_eq!(app.command_dialog_label(), Some("Repeat Options"));
            if let Some(command) = after_make {
                app.run(command, json!({})).unwrap();
            }
            app.ui.status.clear();
            answer_cancel(&mut app);

            assert_eq!(app.session.doc().unwrap().doc, before, "{case}");
            assert_eq!(app.session.active().unwrap().history.step(), step, "{case}");
            let journaled = app.session.journal.since(start).iter().filter(|(id, _)| id == "object.repeat.mirror").count();
            assert_eq!((journaled, app.ui.status.as_str()), (makes, status), "{case}");
        }
    }

    /// A make while another dialog previews takes that preview off first, so the repeat stays when Repeat Options
    /// replaces the dialog.
    #[test]
    fn a_repeat_made_while_another_dialog_previews_is_kept() {
        let command = crate::addons::pathtools::BOUNDING_RECTANGLE;
        let (mut app, _) = prepared(command);
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        app.run("ui.paramDialog", json!({"command": command, "params": {"offset": 5}})).unwrap();
        set(&mut app, "preview", json!(true));
        assert!(app.session.in_interaction(), "the other dialog previews");

        crate::menus::invoke(&mut app, "object.repeat.radial", json!({}));
        assert_eq!(app.command_dialog_label(), Some("Repeat Options"));
        assert!(!app.session.in_interaction());
        assert!(repeat_value(&app, "instances").is_some(), "the repeat stays");
        answer_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, before, "Cancel undoes the make, and the preview is gone");
    }

    /// A dialog opened over the Repeat Options of a make replaces it and keeps the repeat.
    #[test]
    fn a_dialog_that_replaces_post_make_repeat_options_keeps_the_repeat() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        let made = app.session.doc().unwrap().doc.clone();

        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        answer_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, made);
    }

    /// Once the recording that holds the make has stopped, its Action keeps the make: Cancel leaves the repeat in the
    /// document and the status bar says why, also while another recording is in progress.
    #[test]
    fn repeat_make_cancel_keeps_a_repeat_whose_recording_stopped() {
        use crate::panels::actions::{START_RECORDING, STOP_RECORDING};

        for record_again in [false, true] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
            let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
            let recording = app.run(START_RECORDING, json!({})).unwrap();
            crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
            app.run(STOP_RECORDING, json!({})).unwrap();
            if record_again {
                app.run(START_RECORDING, json!({})).unwrap();
            }
            let made = app.session.doc().unwrap().doc.clone();
            let journal = app.session.journal.clone();

            answer_cancel(&mut app);

            assert!(app.command_dialog_id().is_none());
            assert_eq!(app.session.doc().unwrap().doc, made, "the repeat stays");
            assert_eq!(app.session.journal, journal);
            assert_eq!(app.ui.status, "Cancel did not undo the repeat because an Action has recorded it.");
            let name = recording["name"].as_str().unwrap();
            let action = app.ui.actions.actions().iter().find(|action| action.name == name).unwrap();
            let commands: Vec<&str> = action.steps.iter().map(|step| step.command.as_str()).collect();
            assert_eq!(commands, ["object.repeat.grid"]);
        }
    }

    /// Deleting the set being recorded into drops the recording and its steps, so no Action holds the make: Cancel
    /// still undoes it.
    #[test]
    fn repeat_make_cancel_undoes_a_repeat_whose_recording_was_dropped() {
        use crate::panels::actions::{DELETE_SETS, START_RECORDING};

        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        app.run(START_RECORDING, json!({})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        app.run(DELETE_SETS, json!({})).unwrap();
        assert!(app.ui.recording.is_none(), "the recording is dropped");

        answer_cancel(&mut app);

        assert_eq!(app.session.doc().unwrap().doc, before, "Cancel undoes the make");
    }

    /// A canceled undo group in another document takes its entries out of the journal and numbers the make's entry
    /// down. Cancel then undoes the make and takes no entry out, so a repeat made in the other document since stays in
    /// the journal.
    #[test]
    fn repeat_make_cancel_keeps_journal_entries_numbered_down_since_the_make() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let other = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let start = app.session.journal.len();
        app.session.begin_undo_group();
        app.run("shape.rectangle", json!({"x": 80, "y": 80, "width": 20, "height": 20})).unwrap();

        // A click on a document's tab switches to it without a journal entry.
        assert!(app.session.set_active(0));
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        let end = app.session.journal.len();
        app.session.end_undo_group(true);
        assert!(app.session.set_active(1));
        app.run("object.repeat.grid", json!({"ids": [other["id"]]})).unwrap();
        assert!(app.session.set_active(0));
        let commands = |app: &VectorcraftApp| app.session.journal.since(start).iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
        assert_eq!(commands(&app), ["object.repeat.grid", "object.repeat.grid"]);
        assert_eq!(app.session.journal.len(), end, "the journal is as long as it was after the make");

        answer_cancel(&mut app);

        assert_eq!(app.session.doc().unwrap().doc, before, "Cancel undoes the make");
        assert_eq!(commands(&app), ["object.repeat.grid", "object.repeat.grid", "edit.undo"], "both makes stay in the journal");
        assert_eq!(app.session.doc().unwrap().history.redo.len(), 1, "the make can be redone");
    }

    /// After an Undo and a Redo of another edit while Grid Repeat Options is open, Preview and OK leave the document as
    /// it is and the dialog asks to be reopened.
    #[test]
    fn grid_repeat_options_refuse_after_undo_and_redo_of_another_edit() {
        let (mut app, id) = prepared("object.repeat.options");
        app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        let dialog = id_of(&app);

        app.run("edit.undo", json!({})).unwrap();
        app.run("edit.redo", json!({})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        assert_eq!(cols(&app), 2);
        set(&mut app, "cols", json!(4));
        set(&mut app, "preview", json!(true));
        assert_eq!(app.session.doc().unwrap().doc, before, "Preview leaves the restored document unchanged");
        answer_ok(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, before, "OK leaves the restored document unchanged");
        assert_eq!(id_of(&app), dialog, "the dialog stays open");
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog after Undo, Redo or a canceled edit")
        ));
    }

    /// After a canceled undo group restored the document while Grid Repeat Options is open, Preview and OK leave the
    /// document as it is and the dialog asks to be reopened.
    #[test]
    fn grid_repeat_options_refuse_after_a_canceled_undo_group() {
        let (mut app, id) = prepared("object.repeat.options");
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        let dialog = id_of(&app);
        app.run("edit.undoGroup.begin", json!({})).unwrap();
        app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
        app.run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let restored = app.session.doc().unwrap().doc.clone();

        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(4));
        assert_eq!(app.session.doc().unwrap().doc, restored, "Preview leaves the restored document unchanged");
        answer_ok(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, restored, "OK leaves the restored document unchanged");
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog after Undo, Redo or a canceled edit")
        ));
    }

    /// An edit made outside the dialog while Preview is on keeps its own undo step and survives Cancel.
    #[test]
    fn repeat_options_preview_keeps_an_outside_edit_on_cancel() {
        let (mut app, _) = prepared("object.repeat.options");
        let steps = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(3));
        assert_eq!(cols(&app), 3);

        app.run("object.repeat.options", json!({"cols": 6})).unwrap();
        set(&mut app, "cols", json!(7));
        assert_eq!(cols(&app), 7, "Preview goes on after the outside edit");
        answer_cancel(&mut app);
        assert_eq!(cols(&app), 6, "Cancel keeps the outside edit");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1);
    }

    /// Cancel removes the repeat and its redo entry when it leaves no Action step. OK records the make and the options.
    #[test]
    fn repeat_make_records_action_steps_only_when_confirmed() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();

        let start = app.session.journal.len();
        let st = app.session.doc().unwrap();
        let before = st.doc.clone();
        let redo_len = st.history.redo.len();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        answer_cancel(&mut app);
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc, before, "Cancel removes the repeat");
        assert_eq!(st.history.redo.len(), redo_len, "the canceled make cannot be redone");
        let canceled = app.session.journal_for_action(start);

        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let start = app.session.journal.len();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        set(&mut app, "cols", json!(4));
        answer_ok(&mut app);
        let confirmed = app.session.journal_for_action(start);

        assert!(canceled.iter().all(|(id, _)| !matches!(id.as_str(), "object.repeat.grid" | "edit.undo")));
        let commands: Vec<_> = confirmed.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(commands, ["object.repeat.grid", "object.repeat.options"]);
    }

    /// A selection change journaled between the make and Cancel keeps both commands in the journal: Cancel undoes the
    /// make and leaves it available to redo.
    #[test]
    fn repeat_make_cancel_after_a_selection_change_keeps_the_journal_and_the_redo_entry() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let (before, redo_len) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.redo.len());
        let start = app.session.journal.len();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        app.run("select.set", json!({"ids": []})).unwrap();
        answer_cancel(&mut app);

        let st = app.session.doc().unwrap();
        assert_eq!(st.doc, before, "Cancel undoes the make");
        assert_eq!(st.history.redo.len(), redo_len + 1, "the make can be redone");
        let journal: Vec<_> = app.session.journal.since(start).iter().map(|(id, _)| id.clone()).collect();
        assert_eq!(journal, ["object.repeat.grid", "select.set", "edit.undo"]);
    }

    /// A recording that starts after the make keeps its own steps when Cancel undoes the make, records Cancel's Undo
    /// as it records Edit > Undo, and leaves the make available to redo.
    #[test]
    fn repeat_make_cancel_keeps_steps_in_a_recording_started_after_the_make() {
        use crate::panels::actions::{START_RECORDING, STOP_RECORDING};

        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));

        let recording = app.run(START_RECORDING, json!({})).unwrap();
        let redo_len = app.session.doc().unwrap().history.redo.len();
        answer_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().history.redo.len(), redo_len + 1, "the make can be redone");
        app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
        app.run(STOP_RECORDING, json!({})).unwrap();

        let name = recording["name"].as_str().unwrap();
        let action = app.ui.actions.actions().iter().find(|action| action.name == name).unwrap();
        let commands: Vec<&str> = action.steps.iter().map(|step| step.command.as_str()).collect();
        assert_eq!(commands, ["edit.undo", "shape.rectangle"], "the Action records Cancel's Undo as it records Edit > Undo");
    }

    /// Cancel removes the make and its Undo even when the make filled an existing recording.
    #[test]
    fn repeat_make_cancel_with_a_full_recording() {
        use crate::panels::actions::{START_RECORDING, STOP_RECORDING};
        use vectorcraft_engine::script::actions::MAX_ACTION_STEPS;

        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();

        let recording = app.run(START_RECORDING, json!({})).unwrap();
        let start = app.session.journal.len();
        for _ in 0..MAX_ACTION_STEPS - 1 {
            app.session.journal.push(("object.group".to_string(), json!({})));
        }
        let before = app.session.doc().unwrap().doc.clone();
        let redo_len = app.session.doc().unwrap().history.redo.len();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.session.journal.since(start).len(), MAX_ACTION_STEPS);
        answer_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, before);
        assert_eq!(app.session.doc().unwrap().history.redo.len(), redo_len);
        app.run(STOP_RECORDING, json!({})).unwrap();

        let name = recording["name"].as_str().unwrap();
        let action = app.ui.actions.actions().iter().find(|action| action.name == name).unwrap();
        assert_eq!(action.steps.len(), MAX_ACTION_STEPS - 1);
        assert!(action.steps.iter().all(|step| step.command == "object.group"));
    }

    /// With a full recording and a command journaled after the make, Cancel cannot take the make out of the recording:
    /// its Undo meets the recording's limit, the repeat stays, and the journal is left as it was.
    #[test]
    fn repeat_make_cancel_with_a_full_recording_after_a_selection_change() {
        use crate::panels::actions::START_RECORDING;
        use vectorcraft_engine::script::actions::MAX_ACTION_STEPS;

        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();

        app.run(START_RECORDING, json!({})).unwrap();
        let start = app.session.journal.len();
        for _ in 0..MAX_ACTION_STEPS - 1 {
            app.session.journal.push(("object.group".to_string(), json!({})));
        }
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.session.journal.since(start).len(), MAX_ACTION_STEPS);
        assert!(repeat_value(&app, "cols").is_some());
        let step = app.session.doc().unwrap().history.step();
        // Run through the session because the UI refuses another recorded command when the recording is full.
        app.session.execute("select.set", &json!({"ids": []})).unwrap();
        assert_eq!(app.session.doc().unwrap().history.step(), step);
        assert_eq!(app.session.journal.since(start).len(), MAX_ACTION_STEPS + 1);
        let before = app.session.doc().unwrap().doc.clone();
        let journal = app.session.journal.clone();
        app.ui.status.clear();

        answer_cancel(&mut app);
        assert!(!app.ui.status.is_empty(), "the status bar shows the recording limit error");
        assert_eq!(app.session.doc().unwrap().doc, before, "Cancel leaves the repeat in the document");
        assert_eq!(app.session.journal, journal);
    }

    /// The Repeat Options a make opens and Radial Repeat Options with Preview edit the document they opened on: with
    /// another document active, OK closes the dialog and changes neither document.
    #[test]
    fn repeat_dialogs_stay_on_their_opening_document() {
        for (opens, field) in [("object.repeat.grid", "cols"), ("object.repeat.radial", "instances")] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": opens == "object.repeat.grid"})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            if opens == "object.repeat.radial" {
                app.run(opens, json!({"instances": 4})).unwrap();
                crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
                set(&mut app, "preview", json!(true));
            } else {
                crate::menus::invoke(&mut app, opens, json!({}));
            }
            assert!(app.command_dialog_id().is_some(), "{opens}");
            let first = app.session.doc().unwrap().doc.clone();
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            app.run("object.repeat.radial", json!({"ids": [id], "instances": 4})).unwrap();
            let other = app.session.doc().unwrap().doc.clone();
            set(&mut app, field, json!(3));
            answer_ok(&mut app);
            assert!(app.command_dialog_id().is_none(), "{opens}: OK closes the dialog");
            assert_eq!(app.session.doc().unwrap().doc, other, "{opens}: the other document is unchanged");
            assert_eq!(app.session.documents()[0].doc, first, "{opens}: the opening document is unchanged");
        }
    }

    use crate::addons::packaging::{SET_FOLD_ANGLE, SET_ROLE};

    /// Set Fold Angle…'s OK changes the lines the dialog opened on, even when the selection changes while it is open
    /// (a remote command can change it): the other crease keeps its angle.
    #[test]
    fn set_fold_angle_s_ok_changes_the_lines_the_dialog_opened_on() {
        let (mut app, a, b) = fold_lines();
        app.run(SET_ROLE, json!({"role": "crease", "ids": [b]})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        crate::menus::invoke(&mut app, SET_FOLD_ANGLE, json!({}));
        pump(&mut app);
        app.run("select.set", json!({"ids": [b]})).unwrap();
        set(&mut app, "angle", json!(30.0));
        answer_ok(&mut app);
        assert!(app.command_dialog_id().is_none(), "OK closes the dialog");
        assert_eq!(fold_angle(&mut app, a), Some(30.0), "the line the dialog opened on");
        assert_eq!(fold_angle(&mut app, b), Some(90.0), "the line selected later keeps its role's angle");
    }

    /// Set Fold Angle…'s OK changes nothing once another document is the active one, even a line there with the same
    /// id as the line the dialog opened on.
    #[test]
    fn set_fold_angle_s_ok_changes_nothing_in_another_document() {
        let (mut app, a, _) = fold_lines();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        crate::menus::invoke(&mut app, SET_FOLD_ANGLE, json!({}));
        pump(&mut app);
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let other = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(other, a, "the same id in the other document");
        app.run(SET_ROLE, json!({"role": "crease", "ids": [other]})).unwrap();
        set(&mut app, "angle", json!(30.0));
        answer_ok(&mut app);
        assert!(app.command_dialog_id().is_none(), "OK closes the dialog");
        assert_eq!(fold_angle(&mut app, other), Some(90.0), "the other document's line keeps its role's angle");
        assert!(app.session.set_active(0));
        assert_eq!(fold_angle(&mut app, a), Some(90.0), "the first document's line is left as it was");
    }

    /// Set Fold Angle…'s OK changes nothing once File > Revert replaced the document's content, and the dialog stays
    /// open with the reason: the line it opened on is gone, even when the restored file has a line with its id.
    #[test]
    fn set_fold_angle_s_ok_refuses_the_lines_file_revert_restored() {
        let (mut app, a, _) = fold_lines();
        let dir = vectorcraft_testkit::TempDir::new("fold-angle-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        crate::menus::invoke(&mut app, SET_FOLD_ANGLE, json!({}));
        pump(&mut app);
        set(&mut app, "angle", json!(30.0));

        app.run("shape.rectangle", json!({"x": 200, "y": 120, "width": 20, "height": 20})).unwrap();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let id = id_of(&app);
        answer_ok(&mut app);
        assert_eq!(fold_angle(&mut app, a), Some(90.0), "the restored line keeps its role's angle");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(id)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));

        answer_cancel(&mut app);
        crate::menus::invoke(&mut app, SET_FOLD_ANGLE, json!({}));
        pump(&mut app);
        set(&mut app, "angle", json!(30.0));
        answer_ok(&mut app);
        assert_eq!(fold_angle(&mut app, a), Some(30.0), "a dialog opened after the revert sets the angle");
    }

    /// A dialog with a preview, opened on the selection, changes nothing in another document that became active.
    #[test]
    fn a_previewing_dialog_s_ok_changes_nothing_in_another_document() {
        let command = crate::addons::pathtools::BOUNDING_RECTANGLE;
        for previewed in [false, true] {
            let (mut app, _) = prepared(command);
            let first = app.session.doc().unwrap().doc.clone();
            app.run("ui.paramDialog", json!({"command": command, "params": {"offset": 5}})).unwrap();
            set(&mut app, "preview", json!(previewed));
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
            let (other, undo) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.undo.len());
            answer_ok(&mut app);
            assert!(app.command_dialog_id().is_none(), "OK closes the dialog");
            assert_eq!(app.session.doc().unwrap().doc, other, "previewed: {previewed}");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
            assert!(app.session.set_active(0));
            assert_eq!(app.session.doc().unwrap().doc, first, "previewed: {previewed}");
            assert!(!app.session.in_interaction(), "previewed: {previewed}");
        }
    }

    /// `ui.paramDialog` opens on a command that only a panel's menu lists.
    #[test]
    fn param_dialog_knows_the_commands_of_panel_menus() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("ui.paramDialog", json!({"command": "ui.artboards.duplicate", "label": "Duplicate Artboards"})).unwrap();
        assert_eq!(app.command_dialog_label(), Some("Duplicate Artboards"));
    }

    /// The dialogs `ui.inspect` lists, by id and key.
    fn inspected_kinds(app: &VectorcraftApp) -> Vec<Value> {
        let dialogs = app.dialogs().unwrap().with(|host| craft::automation::dialogs::inspect(host));
        dialogs.as_array().unwrap().iter().map(|d| json!([d["id"], d["key"]])).collect()
    }

    /// `ui.paramDialog` without a command it can open, or with a label or params of the wrong type, is an error that
    /// opens no dialog and leaves the dialog already open in place.
    #[test]
    fn param_dialog_refuses_a_missing_empty_or_unknown_command() {
        let mut app = windowed();
        let refused = [
            (json!({}), "missing `command`"),
            (json!({"command": null, "params": {}}), "missing `command`"),
            (json!({"command": "", "params": {}}), "`command` must name a command"),
            (json!({"command": 5, "params": {}}), "`command` must be a string"),
            (json!({"command": "no.such", "params": {}}), "unknown command `no.such`"),
            (json!({"command": "gradient.presets.save", "label": 7, "params": {"name": "a"}}), "`label` must be a string"),
            (json!({"command": "gradient.presets.save", "params": ["a"]}), "`params` must be an object"),
            (json!({"command": "gradient.presets.save", "params": {"__params": ["a"]}}), "`__params` must be an object"),
            (json!({"command": "edit.findReplace", "params": "a"}), "`params` must be an object"),
        ];
        for (params, want) in &refused {
            let e = app.run("ui.paramDialog", params.clone()).unwrap_err();
            assert!(e.contains(want), "{params}: {e}");
            assert!(app.command_dialog_id().is_none(), "{params}: no dialog opens");
            assert_eq!(inspected_kinds(&app), Vec::<Value>::new(), "{params}: ui.inspect lists no dialog");
        }
        app.run("ui.paramDialog", json!({"command": "gradient.presets.save", "label": "Gradient Preset", "params": {"name": "a"}})).unwrap();
        pump(&mut app);
        let (id, kinds) = (id_of(&app), inspected_kinds(&app));
        // Which opening of the dialog shows: the host numbers every open, so a dialog opened again has a new number.
        let shown_serial = |app: &VectorcraftApp, id: DialogId| app.dialogs().unwrap().with(|host| host.open_serial(id));
        let serial = shown_serial(&app, id);
        assert_eq!(kinds.len(), 1, "{kinds:?}");
        assert!(serial.is_some());
        for (params, want) in &refused {
            let e = app.run("ui.paramDialog", params.clone()).unwrap_err();
            assert!(e.contains(want), "{params}: {e}");
            assert_eq!(id_of(&app), id, "{params}: the open dialog stays");
            assert_eq!(shown_serial(&app, id), serial, "{params}: the same opening of the dialog stays");
            assert_eq!(inspected_kinds(&app), kinds, "{params}: ui.inspect lists the same dialog");
        }
    }

    /// `ui.paramDialog` on the command of a plug-in still loading in the background waits for the plug-in to install and
    /// opens its dialog, as running the command waits for it.
    #[test]
    fn param_dialog_waits_for_a_plug_in_still_loading() {
        use vectorcraft_plugins::wat as tpl;
        let id = "test.ui.paramdialogloading";
        let dir = std::env::temp_dir().join(format!("vectorcraft-ui-param-dialog-loading-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"filter","commands":[{{"id":"look","label":"Look"}}]}}"#);
        std::fs::write(dir.join(format!("{id}.wasm")), wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap()).unwrap();
        let mut app = windowed();
        app.session.load_plugins_in_background(true);
        app.session.attach_plugin_store(dir.clone());
        let command = format!("plugin.{id}.look");
        let loading = app.session.plugins_loading();
        let before = vectorcraft_engine::find_command(&command).is_some();
        let opened = app.run("ui.paramDialog", json!({"command": command, "params": {}}));
        let (after, shown) = (vectorcraft_engine::find_command(&command).is_some(), app.command_dialog_id().is_some());
        vectorcraft_plugins::registry::remove(id);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(loading, "the store loads in the background");
        assert!(!before, "the plug-in's command is not registered while it loads");
        opened.unwrap();
        assert!(after, "the plug-in installed before the dialog opened");
        assert!(shown, "the plug-in's dialog opens");
    }

    /// `tool.options` without a tool, or with one that is not a string, is an error that names the parameter.
    #[test]
    fn tool_options_refuses_a_missing_or_wrongly_typed_tool() {
        let mut app = windowed();
        for (params, want) in
            [(json!({}), "missing `tool`"), (json!({"tool": null}), "missing `tool`"), (json!({"tool": 3}), "`tool` must be a string")]
        {
            let e = app.run("tool.options", params.clone()).unwrap_err();
            assert!(e.contains(want), "{params}: {e}");
            assert_eq!(inspected_kinds(&app), Vec::<Value>::new(), "{params}: ui.inspect lists no dialog");
        }
    }

    /// Rotate Bounding Box opens with `{"angle": 0}`, shows the interactive Rotate + B note, resets an edited angle
    /// back to 0 via `ui.dialogReset`, and accepts a typed fractional angle (22.5) on OK.
    #[test]
    fn rotate_bounding_box_shows_note_resets_and_accepts_fraction() {
        use craft::ui::dialog::StackDialog;
        use egui::accesskit::Role;
        use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

        const NOTE: &str =
            "To rotate the bounding box interactively, start rotating with the Rotate tool and press B while holding the mouse button.";

        let mut app = windowed();
        app.run("file.new", json!({})).unwrap();
        let rect_id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [rect_id]})).unwrap();

        let ctx = app.ui_ctx().clone().unwrap();
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let time = std::cell::Cell::new(0.0);
        let frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
            ctx.enable_accesskit();
            time.set(time.get() + 0.1);
            crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time.get()), screen_rect: Some(viewport), ..Default::default() })
        };
        let locate = |app: &mut VectorcraftApp, label: &str, role: Role| {
            frame(app, vec![]);
            let nodes = frame(app, vec![]).platform_output.accesskit_update.unwrap().nodes;
            let node = nodes
                .iter()
                .map(|(_, node)| node)
                .find(|node| {
                    node.role() == role
                        && (node.label() == Some(label)
                            || node.labelled_by().iter().any(|id| nodes.iter().any(|(key, name)| key == id && name.label() == Some(label))))
                })
                .unwrap_or_else(|| panic!("missing {role:?} {label}"));
            let b = node.bounds().unwrap();
            (pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5), b)
        };
        let click = |app: &mut VectorcraftApp, at: Pos2| {
            frame(app, vec![Event::PointerMoved(at)]);
            for pressed in [true, false] {
                frame(app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
            }
            frame(app, vec![]);
        };

        frame(&mut app, vec![]);
        app.run("ui.paramDialog", json!({"command": "object.rotateBoundingBox", "params": {"angle": 0}})).unwrap();
        let id = id_of(&app);
        let (_, note_bounds) = locate(&mut app, NOTE, Role::Label);
        let (_, ok_bounds) = locate(&mut app, "OK", Role::Button);
        assert!(note_bounds.width() > 0.0 && note_bounds.height() > 0.0, "note should be visible: {note_bounds:?}");
        assert!(note_bounds.y1 <= ok_bounds.y0, "note ({note_bounds:?}) should sit above OK ({ok_bounds:?})");

        // Changing Angle and running Reset restores 0.
        set(&mut app, "angle", json!(30));
        frame(&mut app, vec![]);
        let edited = app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).unwrap().json_fields().unwrap());
        assert_eq!(edited["angle"], json!(30.0));
        app.run("ui.dialogReset", json!({})).unwrap();
        frame(&mut app, vec![]);
        let reset = app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).unwrap().json_fields().unwrap());
        assert_eq!(reset["angle"], json!(0.0));

        // Reopen with {"angle": 0}, type 22.5 directly into the focused Angle field, and press OK.
        answer_cancel(&mut app);
        frame(&mut app, vec![]);
        app.run("ui.paramDialog", json!({"command": "object.rotateBoundingBox", "params": {"angle": 0}})).unwrap();
        let id = id_of(&app);
        frame(&mut app, vec![]);
        frame(&mut app, vec![Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
        frame(&mut app, vec![Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND }]);
        frame(&mut app, vec![Event::Text(crate::testing::regional_text("22.5"))]);
        frame(&mut app, vec![Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        frame(&mut app, vec![Event::Key { key: Key::Tab, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE }]);
        let nodes = frame(&mut app, vec![]).platform_output.accesskit_update.unwrap().nodes;
        let shown_angle = nodes
            .iter()
            .map(|(_, node)| node)
            .filter(|node| node.role() == Role::SpinButton && node.label() == Some("Angle"))
            .filter_map(|node| node.bounds().filter(|b| b.y1 <= note_bounds.y0).map(|b| (b.y0, node.value())))
            .max_by(|(a, _), (b, _)| a.total_cmp(b))
            .and_then(|(_, v)| v.map(str::to_owned));
        let want = crate::testing::regional_text("22.5");
        assert_eq!(shown_angle.as_deref(), Some(want.as_str()), "expected dialog Angle field to show {want:?}");
        let (ok_pos, _) = locate(&mut app, "OK", Role::Button);
        click(&mut app, ok_pos);
        frame(&mut app, vec![]);
        assert!(app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).is_none()), "OK closes the dialog");

        let angle = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(rect_id)).unwrap().bbox_angle;
        assert!((angle - 22.5).abs() < 1e-6, "expected box angle 22.5, got {angle}");
    }
}
