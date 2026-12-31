use craft::ui::dialog::DialogId;
use serde_json::{Value, json};
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::dialogs::rearrange_artboards::CMD};

mod tests {
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/rearrange_artboards/tests.rs");

    /// #681: the menu item opens the dialog; each setting reaches `artboard.rearrange`, as one undo step; a
    /// setting the layout makes meaningless is refused.
    #[test]
    fn rearrange_fields_reach_the_command() {
        type Settings<'a> = &'a [(&'a str, Value)];
        type Positions<'a> = &'a [(f64, f64)];
        let cases: [(u32, Settings<'_>, Positions<'_>); 2] = [
            (3, &[("layout", json!("row")), ("order", json!("rightToLeft")), ("spacing", json!(10))], &[(0.0, 0.0), (-110.0, 0.0), (-220.0, 0.0)]),
            (
                4,
                &[("layout", json!("gridByColumn")), ("order", json!("rightToLeft")), ("columns", json!(2))],
                &[(0.0, 0.0), (0.0, 70.0), (-120.0, 0.0), (-120.0, 70.0)],
            ),
        ];
        for (artboards, edits, want) in cases {
            let mut app = app(artboards);
            open_from_menu(&mut app);
            set(&app, edits).unwrap();
            let undo = app.session.doc().unwrap().history.undo.len();
            ok(&mut app);
            assert!(!app.any_dialog_open());
            assert_eq!(origins(&app), want);
            assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
        }
        let mut app = app(3);
        open_from_menu(&mut app);
        assert!(set(&app, &[("layout", json!("column")), ("order", json!("rightToLeft"))]).is_err(), "one column has no left or right");
        assert!(set(&app, &[("layout", json!("row")), ("order", json!("bottomToTop"))]).is_err(), "one row has no top or bottom");
        assert!(set(&app, &[("layout", json!("column")), ("columns", json!(2))]).is_err(), "one column has no count");
        assert!(set(&app, &[("layout", json!("row")), ("columns", json!(2))]).is_err(), "one row has no count");
        assert!(set(&app, &[("layout", json!("gridByRow")), ("columns", json!(2))]).is_ok());
        for columns in [json!(0), json!(4), json!(1.5)] {
            let refusal = set(&app, &[("columns", columns)]).unwrap_err();
            assert!(refusal.contains("from 1 to 3"), "{refusal}");
        }
    }

    /// The spacing confirmed last is the one the dialog opens with next time (#4558).
    #[test]
    fn keeps_spacing_when_reopening_after_rearranging() {
        let mut app = app(3);
        app.run("ui.menuDialog", json!({"command": CMD})).unwrap();
        set(&app, &[("spacing", json!(37))]).unwrap();
        ok(&mut app);

        app.run("ui.menuDialog", json!({"command": CMD})).unwrap();
        assert_eq!(fields(&app)["spacing"].as_f64(), Some(37.0));
    }

    /// #14244: Layout Order is enabled for Arrange by Column with default preferences, and OK on its
    /// first choice stacks the artboards down from the first one.
    #[test]
    fn arrange_by_column_starts_from_the_top() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut panel = Panel::new(app(3), crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        open_from_menu(&mut panel.app());
        panel.frame();
        panel.click_role("Arrange by Column", Role::RADIO_BUTTON);
        assert!(panel.enabled_role("Top to Bottom", Role::RADIO_BUTTON));
        assert!(panel.enabled_role("Bottom to Top", Role::RADIO_BUTTON));
        ok(&mut panel.app());
        assert_eq!(origins(&panel.app()), [(0.0, 0.0), (0.0, 70.0), (0.0, 140.0)]);
    }

    /// #14244: with Arrange by Column, Layout Order offers Top to Bottom, chosen first, and Bottom to Top,
    /// which puts the first artboard at the bottom. The other layouts keep their own order.
    #[test]
    fn arrange_by_column_orders_from_top_or_bottom() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut panel = Panel::new(app(3), crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        open_from_menu(&mut panel.app());
        panel.frame();
        panel.click_role("Change to Right-to-Left Layout", Role::RADIO_BUTTON);
        assert_eq!(fields(&panel.app())["order"], "rightToLeft");
        panel.click_role("Arrange by Column", Role::RADIO_BUTTON);
        assert_eq!(fields(&panel.app())["order"], "topToBottom");
        assert!(panel.enabled_role("Top to Bottom", Role::RADIO_BUTTON));
        panel.click_role("Bottom to Top", Role::RADIO_BUTTON);
        assert_eq!(fields(&panel.app())["order"], "bottomToTop");
        panel.click_role("Arrange by Row", Role::RADIO_BUTTON);
        assert_eq!(fields(&panel.app())["order"], "rightToLeft", "a row keeps its own order");
        panel.click_role("Arrange by Column", Role::RADIO_BUTTON);
        assert_eq!(fields(&panel.app())["order"], "bottomToTop", "a column keeps its own order");
        let undo = panel.app().session.doc().unwrap().history.undo.len();
        ok(&mut panel.app());
        assert_eq!(origins(&panel.app()), [(0.0, 0.0), (0.0, -70.0), (0.0, -140.0)]);
        assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    }

    /// A list of fields with one refused leaves every setting and the Preview check box as they were, the settings
    /// the layout does not show included.
    #[test]
    fn refused_fields_leave_the_orders_of_the_other_layouts() {
        let mut app = app(3);
        open_from_menu(&mut app);
        let before = fields(&app);
        assert_eq!(before["preview"], false);
        let edits = [("preview", json!(true)), ("layout", json!("column")), ("order", json!("bottomToTop")), ("spacing", json!("wide"))]
            .map(|(k, v)| (k.to_string(), v));
        let (ctx, id) = (app.ui_ctx().clone().unwrap(), open_id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.set_json_fields(&ctx, id, &edits)).is_err());
        assert_eq!(fields(&app), before);
        set(&app, &[("layout", json!("column"))]).unwrap();
        assert_eq!(fields(&app)["order"], "topToBottom");
    }

    /// The labels share one column, so every control starts at one x whatever the length of its own label.
    #[test]
    fn the_controls_start_at_one_left_edge() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut panel = Panel::new(app(4), crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        open_from_menu(&mut panel.app());
        panel.frame();
        panel.frame();
        let columns = panel.rect_role("Columns:", Role::SPIN_BUTTON);
        for (name, role) in [("Spacing:", Role::SPIN_BUTTON), ("Move Artwork with Artboard", Role::CHECK_BOX)] {
            let rect = panel.rect_role(name, role);
            assert!((rect.left() - columns.left()).abs() <= 0.5, "{name} starts at {rect:?}, Columns: at {columns:?}");
        }
    }

    /// Leaving Columns or Spacing on text that is not a number cancels the typing, and the field goes back to the value
    /// it had before it.
    #[test]
    fn a_canceled_columns_or_spacing_edit_restores_the_value_before_it() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        for (name, key) in [("Columns:", "columns"), ("Spacing:", "spacing")] {
            let mut panel = Panel::new(app(4), crate::tests::picks::dialogs);
            panel.room(egui::vec2(900.0, 900.0));
            open_from_menu(&mut panel.app());
            set(&panel.app(), &[("layout", json!("gridByRow"))]).unwrap();
            panel.frame();
            let before = fields(&panel.app());
            panel.click_role(name, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("3");
            assert_ne!(fields(&panel.app())[key], before[key], "typing into {name} proposes a value");
            panel.type_text("x");
            panel.key(Key::Tab, Modifiers::NONE);
            panel.frame();
            assert!(panel.app().any_dialog_open(), "leaving {name} keeps the dialog open");
            assert_eq!(fields(&panel.app()), before, "leaving {name} on text that is not a number restores its value");
        }
    }

    /// A Columns or Spacing entry outside the range is moved into it, and a line under the field gives the range
    /// until another value lands.
    #[test]
    fn a_columns_or_spacing_entry_outside_the_range_shows_the_range() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        for (name, key, most, line) in [("Columns:", "columns", 4.0, "between 1 and 4"), ("Spacing:", "spacing", 100_000.0, "between")] {
            let mut panel = Panel::new(app(4), crate::tests::picks::dialogs);
            panel.room(egui::vec2(900.0, 900.0));
            open_from_menu(&mut panel.app());
            set(&panel.app(), &[("layout", json!("gridByRow"))]).unwrap();
            panel.frame();
            let mut enter = |text: &str| {
                panel.click_role(name, Role::SPIN_BUTTON);
                panel.key(Key::A, Modifiers::COMMAND);
                panel.type_text(text);
                panel.key(Key::Tab, Modifiers::NONE);
                panel.frame();
                panel.frame();
                let value = fields(&panel.app())[key].as_f64();
                (value, panel.texts().iter().filter(|(text, _)| text.contains(line)).count())
            };
            assert_eq!(enter("9999999"), (Some(most), 1), "{name}");
            assert_eq!(enter("3"), (Some(3.0), 0), "{name} in its range");
            assert_eq!(enter("9999999").1, 1, "{name}");
            for (last, refused, shown) in [("none", true, true), ("moveArtwork", false, false)] {
                let batch = [(key.to_owned(), json!(3)), (last.to_owned(), json!(true))];
                let answer = {
                    let app = panel.app();
                    let (ctx, id) = (app.ui_ctx().clone().unwrap(), open_id(&app));
                    app.dialogs().unwrap().with(|host| host.set_json_fields(&ctx, id, &batch))
                };
                assert_eq!(answer.is_err(), refused, "{name}");
                panel.frame();
                let noted = panel.texts().iter().any(|(text, _)| text.contains(line));
                assert_eq!(noted, shown, "{name} set from outside the dialog, refused: {refused}");
            }
        }
    }

    fn document(app: &VectorcraftApp) -> vectorcraft_doc::Document {
        vectorcraft_doc::Document::clone(&app.session.active().unwrap().doc)
    }

    fn undo_steps(app: &VectorcraftApp) -> usize {
        app.session.active().unwrap().history.undo.len()
    }

    /// One frame's pump.
    fn frame(app: &mut VectorcraftApp) {
        let ctx = app.ui_ctx().clone().unwrap();
        crate::dialogs::host::pump(app, &ctx);
    }

    /// #14245: the artboards and their art follow the settings while Preview is on, without an undo step. Turning
    /// Preview off and Cancel both put the document back.
    #[test]
    fn a_preview_follows_the_settings_until_it_is_turned_off_or_canceled() {
        for cancel in [false, true] {
            let mut app = app_with_art();
            let (before, undo) = (document(&app), undo_steps(&app));
            open_from_menu(&mut app);
            assert_eq!(fields(&app)["preview"], json!(false), "Preview starts off");
            set(&app, &[("layout", json!("row")), ("spacing", json!(10))]).unwrap();
            frame(&mut app);
            assert_eq!(document(&app), before, "nothing moves with Preview off");

            set(&app, &[("preview", json!(true))]).unwrap();
            frame(&mut app);
            assert_eq!(origins(&app), [(0.0, 0.0), (110.0, 0.0), (220.0, 0.0)]);
            assert_ne!(document(&app).layers, before.layers, "the art moves with its artboard");
            set(&app, &[("layout", json!("column")), ("moveArtwork", json!(false))]).unwrap();
            frame(&mut app);
            assert_eq!(origins(&app), [(0.0, 0.0), (0.0, 60.0), (0.0, 120.0)], "each preview starts from the document itself");
            assert_eq!(document(&app).layers, before.layers, "the art stays without Move Artwork with Artboard");
            assert_eq!(undo_steps(&app), undo);

            if cancel {
                let (ctx, id) = (app.ui_ctx().clone().unwrap(), open_id(&app));
                assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
            } else {
                set(&app, &[("preview", json!(false))]).unwrap();
            }
            frame(&mut app);
            assert_eq!(app.any_dialog_open(), !cancel);
            assert!(!app.session.in_interaction());
            assert_eq!(document(&app), before);
            assert_eq!(undo_steps(&app), undo);
        }
    }

    /// OK keeps the preview as one undo step, with the result and the name the command alone gives, and the step takes
    /// the values set since the last frame.
    #[test]
    fn ok_keeps_the_preview_as_one_undo_step() {
        let mut app = app_with_art();
        let (before, undo) = (document(&app), undo_steps(&app));
        let mut plain = app_with_art();
        plain.run(CMD, json!({"layout": "row", "spacing": 37})).unwrap();
        let want = document(&plain);
        let label = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.last().unwrap().label.clone();
        open_from_menu(&mut app);
        set(&app, &[("preview", json!(true)), ("layout", json!("row"))]).unwrap();
        frame(&mut app);
        assert!(app.session.in_interaction(), "the preview runs");
        set(&app, &[("spacing", json!(37))]).unwrap();
        ok(&mut app);

        assert!(!app.any_dialog_open());
        assert!(!app.session.in_interaction());
        assert_eq!((document(&app).artboards, document(&app).layers), (want.artboards, want.layers));
        assert_eq!(undo_steps(&app), undo + 1);
        assert_eq!(label(&app), label(&plain), "named as the command names its step");
        assert_eq!(app.ui.rearrange_artboards_spacing.as_f64(), Some(37.0), "the spacing is remembered");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(document(&app).artboards, before.artboards);
        assert_eq!(document(&app).layers, before.layers);
    }

    /// OK on a preview that leaves every artboard where it is records no undo step.
    #[test]
    fn ok_on_a_preview_that_moves_nothing_records_no_step() {
        let mut app = app_with_art();
        app.run(CMD, json!({"layout": "row", "spacing": 10})).unwrap();
        let (before, undo) = (document(&app), undo_steps(&app));
        open_from_menu(&mut app);
        set(&app, &[("layout", json!("row")), ("spacing", json!(10)), ("preview", json!(true))]).unwrap();
        frame(&mut app);
        ok(&mut app);
        assert_eq!(document(&app), before);
        assert_eq!(undo_steps(&app), undo);
        assert!(!app.session.in_interaction());
    }

    /// A tool's edit in progress gets no preview, and OK rearranges the artboards beside it as the command does, with
    /// Preview on or off.
    #[test]
    fn ok_rearranges_beside_a_tools_edit_in_progress() {
        use vectorcraft_engine::ViewInfo;
        use vectorcraft_tools::{PointerEvent, PointerKind};

        for preview in [false, true] {
            let mut app = app_with_art();
            let view = ViewInfo::default();
            app.session.select_tool("rectangle", view).unwrap();
            for (kind, at) in [(PointerKind::Down, 300.0), (PointerKind::Drag, 340.0)] {
                app.session.pointer(&PointerEvent::new(kind, at, at), view).unwrap();
            }
            assert!(app.session.in_interaction(), "the drag is in progress");
            let undo = undo_steps(&app);

            open_from_menu(&mut app);
            set(&app, &[("layout", json!("row")), ("spacing", json!(10))]).unwrap();
            if preview {
                let before = document(&app);
                set(&app, &[("preview", json!(true))]).unwrap();
                frame(&mut app);
                assert_eq!(document(&app), before, "the drag keeps the canvas");
            }
            ok(&mut app);
            assert_eq!(origins(&app), [(0.0, 0.0), (110.0, 0.0), (220.0, 0.0)], "preview {preview}");
            assert_eq!(undo_steps(&app), undo + 1, "preview {preview}");
            assert!(app.session.in_interaction(), "the drag goes on");
        }
    }

    /// OK while a held press suspends the preview still rearranges the artboards, as one undo step.
    #[test]
    fn ok_rearranges_while_a_held_press_suspends_the_preview() {
        use vectorcraft_engine::ViewInfo;
        use vectorcraft_tools::{PointerEvent, PointerKind};

        let mut app = app_with_art();
        let view = ViewInfo::default();
        app.session.select_tool("rectangle", view).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 300.0), view).unwrap();
        assert!(!app.session.in_interaction(), "the press alone edits nothing");
        let (before, undo) = (document(&app), undo_steps(&app));
        open_from_menu(&mut app);
        set(&app, &[("preview", json!(true)), ("layout", json!("column"))]).unwrap();
        frame(&mut app);
        let previewed = origins(&app);
        assert_ne!(document(&app).artboards, before.artboards);
        assert!(app.session.dialog_preview_suspended());

        ok(&mut app);
        assert!(!app.any_dialog_open());
        assert!(!app.session.in_interaction(), "no preview is left on the canvas");
        assert_eq!(origins(&app), previewed);
        assert_eq!(undo_steps(&app), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(document(&app).artboards, before.artboards);
    }

    /// An edit made outside the dialog while Preview is on is a step of its own, which OK and Cancel both keep.
    #[test]
    fn an_outside_edit_survives_ok_and_cancel() {
        for confirm in [false, true] {
            let mut app = app_with_art();
            let (before, undo) = (origins(&app), undo_steps(&app));
            open_from_menu(&mut app);
            set(&app, &[("preview", json!(true)), ("layout", json!("column"))]).unwrap();
            frame(&mut app);
            let previewed = origins(&app);
            app.run("artboard.setProps", json!({"index": 0, "name": "Cover"})).unwrap();
            frame(&mut app);
            assert_eq!(origins(&app), previewed, "the preview goes on");
            if confirm {
                ok(&mut app);
            } else {
                let (ctx, id) = (app.ui_ctx().clone().unwrap(), open_id(&app));
                assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
                frame(&mut app);
            }
            assert_eq!(document(&app).artboards[0].name, "Cover", "confirm {confirm}");
            assert_eq!(origins(&app), if confirm { previewed } else { before }, "confirm {confirm}");
            assert_eq!(undo_steps(&app), undo + 1 + usize::from(confirm), "confirm {confirm}");
        }
    }

    /// The preview runs the command again only when a setting changes.
    #[test]
    fn the_preview_runs_once_for_the_same_settings() {
        let mut app = app_with_art();
        open_from_menu(&mut app);
        set(&app, &[("preview", json!(true)), ("layout", json!("row"))]).unwrap();
        frame(&mut app);
        let revision = |app: &VectorcraftApp| app.session.active().unwrap().revision;
        let first = revision(&app);
        frame(&mut app);
        assert_eq!(revision(&app), first, "the same settings run nothing");
        set(&app, &[("spacing", json!(5))]).unwrap();
        frame(&mut app);
        assert_ne!(revision(&app), first, "a new spacing previews again");
    }

    /// The Preview check box itself starts and ends the preview, and the dialog's Cancel button puts the artboards back.
    #[test]
    fn the_preview_check_box_and_cancel_button_work_on_the_canvas_document() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let app = app_with_art();
        let before = document(&app);
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        open_from_menu(&mut panel.app());
        set(&panel.app(), &[("layout", json!("column"))]).unwrap();
        panel.frame();
        panel.click_role("Preview", Role::CHECK_BOX);
        assert_ne!(document(&panel.app()).artboards, before.artboards, "ticked, the artboards move");
        panel.click_role("Preview", Role::CHECK_BOX);
        assert_eq!(document(&panel.app()), before, "unticked, they are back");
        panel.click_role("Preview", Role::CHECK_BOX);
        assert_ne!(document(&panel.app()).artboards, before.artboards);
        panel.click("Cancel");
        assert!(!panel.app().any_dialog_open());
        assert_eq!(document(&panel.app()), before);
    }

    /// Another document in front ends the preview and is left alone; back on the opening document it runs again.
    #[test]
    fn a_preview_pauses_while_another_document_is_in_front() {
        let mut app = app_with_art();
        app.run("file.new", json!({"width": 100, "height": 50, "artboards": 3})).unwrap();
        let other = document(&app);
        app.run("document.activate", json!({"index": 0})).unwrap();
        let before = document(&app);
        open_from_menu(&mut app);
        set(&app, &[("preview", json!(true)), ("layout", json!("column"))]).unwrap();
        frame(&mut app);
        let previewed = origins(&app);
        assert_ne!(document(&app).artboards, before.artboards);

        app.run("document.activate", json!({"index": 1})).unwrap();
        frame(&mut app);
        assert_eq!(document(&app), other);
        assert!(!app.session.in_interaction());
        app.run("document.activate", json!({"index": 0})).unwrap();
        assert_eq!(document(&app), before, "the switch rolled the preview back");
        frame(&mut app);
        assert_eq!(origins(&app), previewed);
    }

    /// Revert ends the preview, and neither the dialog's settings nor its OK change the reloaded document.
    #[test]
    fn a_preview_ends_when_its_document_is_reverted() {
        let mut app = app_with_art();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let dir = vectorcraft_testkit::TempDir::new("rearrange-artboards-preview-revert");
        app.run("file.saveAs", json!({"path": dir.join("artboards.vectorcraft")})).unwrap();
        let saved = origins(&app);
        app.run("artboard.setProps", json!({"index": 0, "name": "Changed"})).unwrap();
        open_from_menu(&mut app);
        set(&app, &[("preview", json!(true)), ("layout", json!("column"))]).unwrap();
        frame(&mut app);
        assert_ne!(origins(&app), saved);

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        frame(&mut app);
        assert_eq!(origins(&app), saved);
        assert!(!app.session.in_interaction());
        let undo = undo_steps(&app);
        ok(&mut app);
        assert_eq!(origins(&app), saved);
        assert_eq!(undo_steps(&app), undo);
    }

    /// Opening the dialog again over a preview rolls that preview back first.
    #[test]
    fn a_dialog_opened_again_starts_from_the_document_without_the_preview() {
        let mut app = app_with_art();
        let (before, undo) = (document(&app), undo_steps(&app));
        open_from_menu(&mut app);
        set(&app, &[("preview", json!(true)), ("layout", json!("column"))]).unwrap();
        frame(&mut app);
        assert_ne!(document(&app).artboards, before.artboards);
        open_from_menu(&mut app);
        frame(&mut app);
        assert_eq!(fields(&app)["preview"], json!(false));
        assert_eq!(document(&app), before);
        assert_eq!(undo_steps(&app), undo);
        assert!(!app.session.in_interaction());
    }
}
