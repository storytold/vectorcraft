use craft::ui::dialog::dialog_id;
use serde_json::{Value, json};
use vectorcraft_ui_egui::{
    VectorcraftApp,
    testing::steps::dialogs::repeater_options::{KEY, RESIZE_COUNT_TEMPLATE_NOTE, open},
};

mod tests {
    use craft::behavior::Mixed;
    use craft::ui::contract::Role;
    use craft::ui::dialog::HeldOk;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;
    use crate::tests::panel_harness::Panel;

    /// The window's dialogs over a Grid Repeater of a 20 × 10 source, with Repeat Options open on it after `options`.
    fn adjusting(options: Value) -> Panel {
        adjusting_shape("shape.rectangle", json!({"x": 150, "y": 0, "width": 20, "height": 10}), options)
    }

    /// [`adjusting`] over a source that the command `shape` draws with `source`.
    fn adjusting_shape(shape: &str, source: Value, options: Value) -> Panel {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run(shape, source).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", options).unwrap();
        opened_over(app)
    }

    /// The window's dialogs over `app`, with Repeat Options open on its selected Repeater.
    fn opened_over(app: VectorcraftApp) -> Panel {
        let mut panel = Panel::new(app, |app, ui| {
            *app.ui_ctx_mut() = Some(ui.ctx().clone());
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            crate::dialogs::host::pump(app, ui.ctx());
        });
        reopen(&mut panel);
        panel
    }

    fn reopen(panel: &mut Panel) {
        open(&mut panel.app()).unwrap();
        panel.frame();
        panel.frame();
        assert!(is_open(panel));
    }

    fn is_open(panel: &Panel) -> bool {
        panel.app().dialogs().unwrap().with(|host| host.open_serial(dialog_id(KEY)).is_some())
    }

    fn option(panel: &Panel, key: &str) -> Value {
        panel.app().session.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0][key].clone()
    }

    fn steps(panel: &Panel) -> usize {
        panel.app().session.active().unwrap().history.undo.len()
    }

    /// Sets the field `key` of the dialog and shows its preview.
    fn set(panel: &mut Panel, key: &str, value: Value) {
        let ctx = panel.ctx().clone();
        panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog_id(KEY), key, value)).unwrap();
        panel.frame();
        panel.frame();
    }

    fn ok(panel: &mut Panel) {
        let ctx = panel.ctx().clone();
        panel.app().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog_id(KEY)));
        panel.frame();
        panel.frame();
    }

    fn cancel(panel: &mut Panel) {
        let ctx = panel.ctx().clone();
        panel.app().dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog_id(KEY)));
        panel.frame();
        panel.frame();
    }

    #[test]
    fn grid_options_preview_and_apply_as_one_undo_step() {
        let mut panel = adjusting(json!({}));
        let before = panel.app().session.active().unwrap().doc.clone();
        let undo = steps(&panel);
        let changes = [
            ("extentW", json!(30.0)),
            ("extentH", json!(15.0)),
            ("spaceX", json!(-4.0)),
            ("spaceY", json!(6.0)),
            ("shiftX", json!(50.0)),
            ("shiftY", json!(-25.0)),
            ("content", json!(80.0)),
            ("fixedTileCount", json!(true)),
            ("verticalFirst", json!(true)),
            ("resizeChangesCount", json!(true)),
            ("flipRowsHorizontal", json!(true)),
            ("flipRowsVertical", json!(true)),
            ("flipColumnsHorizontal", json!(true)),
            ("flipColumnsVertical", json!(true)),
        ];
        for (key, value) in &changes {
            set(&mut panel, key, value.clone());
            assert_eq!(option(&panel, key), *value, "the preview shows {key}");
        }
        ok(&mut panel);
        assert!(!is_open(&panel));
        assert_eq!(steps(&panel), undo + 1);
        for (key, value) in &changes {
            assert_eq!(option(&panel, key), *value, "OK keeps {key}");
        }
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc, before);
    }

    /// A hex grid chosen after an edit to a space or Fixed Tile Count sets them itself: the rows are hidden and their
    /// values stay out of the command.
    #[test]
    fn a_hex_grid_replaces_the_spaces_and_shifts() {
        let mut panel = adjusting(json!({}));
        let undo = steps(&panel);
        set(&mut panel, "spaceX", json!(40.0));
        set(&mut panel, "fixedTileCount", json!(true));
        assert!(!panel.shows("Gap"));
        set(&mut panel, "hexGrid", json!("hexByRow"));
        assert!(panel.shows("Gap"));
        for name in ["Space X", "Space Y", "Shift X", "Shift Y", "Fixed Tile Count"] {
            assert!(!panel.shows(name), "{name}");
        }
        set(&mut panel, "hexGap", json!(3.0));
        let shown = |panel: &Panel| ["hexGrid", "hexGap", "spaceX", "shiftX", "fixedTileCount"].map(|key| option(panel, key));
        let hex = [json!("hexByRow"), json!(3.0), json!(3.0), json!(50.0), json!(false)];
        assert_eq!(shown(&panel), hex, "the preview");
        ok(&mut panel);
        assert_eq!(shown(&panel), hex);
        assert_eq!(steps(&panel), undo + 1);

        // Choosing None again keeps the spacing the hex grid left.
        reopen(&mut panel);
        set(&mut panel, "hexGap", json!(5.0));
        set(&mut panel, "hexGrid", json!("none"));
        assert!(panel.shows("Space X") && !panel.shows("Gap"));
        ok(&mut panel);
        assert_eq!((option(&panel, "hexGrid"), option(&panel, "spaceX")), (json!("none"), json!(3.0)));
        assert_eq!(option(&panel, "hexGap"), Value::Null);
    }

    /// A hex grid that matches its shape replaces a Rotation typed before it.
    #[test]
    fn matching_the_shape_replaces_the_rotation() {
        let hexagon = json!({"cx": 150, "cy": 50, "radius": 10, "rotation": 15});
        let mut panel = adjusting_shape("shape.polygon", hexagon, json!({}));
        let undo = steps(&panel);
        set(&mut panel, "angle", json!(20.0));
        set(&mut panel, "hexGrid", json!("matchShape"));
        let shown = |panel: &Panel| (option(panel, "hexGrid"), option(panel, "angle"));
        let matched = (json!("matchShape"), json!(45.0));
        assert_eq!(shown(&panel), matched, "the preview");
        ok(&mut panel);
        assert_eq!(shown(&panel), matched);
        assert_eq!(steps(&panel), undo + 1);

        // Choosing None again keeps the angle the match left.
        reopen(&mut panel);
        set(&mut panel, "hexGrid", json!("none"));
        ok(&mut panel);
        assert_eq!(shown(&panel), (json!("none"), json!(45.0)));
    }

    /// A new Gap for a shape that is no hexagon any more is refused, so the dialog never shows a match it did not make.
    #[test]
    fn a_gap_is_refused_when_the_matched_shape_is_no_hexagon() {
        let hexagon = json!({"cx": 150, "cy": 50, "radius": 10});
        let mut panel = adjusting_shape("shape.polygon", hexagon, json!({"hexGrid": "matchShape"}));
        cancel(&mut panel);
        {
            let mut app = panel.app();
            let id =
                vectorcraft_doc::NodeId(app.session.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0]["id"].as_u64().unwrap());
            let square = app.run("shape.rectangle", json!({"x": 140, "y": 40, "width": 20, "height": 20, "select": false})).unwrap();
            let square = vectorcraft_doc::NodeId(square["id"].as_u64().unwrap());
            let kind = app.session.active().unwrap().doc.node(square).unwrap().kind.clone();
            app.session
                .edit("Edit Artwork", |doc, _| {
                    let vectorcraft_doc::NodeKind::Repeat(spec) = &mut doc.node_mut(id).unwrap().kind else { panic!("a Repeater") };
                    std::sync::Arc::make_mut(&mut spec.source[0]).kind = kind;
                    Ok(())
                })
                .unwrap();
        }
        reopen(&mut panel);
        let undo = steps(&panel);
        set(&mut panel, "hexGap", json!(3.0));
        assert_eq!((option(&panel, "hexGrid"), option(&panel, "hexGap")), (json!("matchShape"), json!(0.0)));
        ok(&mut panel);
        assert!(is_open(&panel));
        let held = panel.app().dialogs().unwrap().with(|host| matches!(host.held_state(dialog_id(KEY)), Some(HeldOk::Refused(_))));
        assert!(held);
        assert_eq!(steps(&panel), undo);
        set(&mut panel, "hexGrid", json!("auto"));
        assert_eq!((option(&panel, "hexGrid"), option(&panel, "hexGap")), (json!("auto"), json!(3.0)));
    }

    #[test]
    fn a_gap_edit_keeps_the_angle_and_layout_set_by_a_command() {
        let hexagon = json!({"cx": 150, "cy": 50, "radius": 10});
        let mut panel = adjusting_shape("shape.polygon", hexagon, json!({"hexGrid": "matchShape"}));
        panel.app().run("object.repeater.options", json!({"angle": 20.0})).unwrap();
        panel.frame();
        set(&mut panel, "hexGap", json!(3.0));
        ok(&mut panel);
        assert!(!is_open(&panel));
        assert_eq!(["hexGrid", "angle", "hexGap"].map(|key| option(&panel, key)), [json!("auto"), json!(20.0), json!(3.0)]);
    }

    /// A command that sets a space turns the hex grid off while the dialog still shows it. An edit to the Gap or to the
    /// Hex Grid choice then turns it on again with the values shown.
    #[test]
    fn a_hex_edit_after_a_command_turned_the_hex_grid_off_sends_the_choice_and_the_gap() {
        for preview in [false, true] {
            for (key, value, shown) in
                [("hexGap", json!(3.0), (json!("auto"), json!(3.0))), ("hexGrid", json!("hexByRow"), (json!("hexByRow"), json!(2.0)))]
            {
                let mut panel = adjusting(json!({ "hexGrid": "auto", "hexGap": 2.0 }));
                if !preview {
                    panel.click("Preview");
                    panel.frame();
                }
                panel.app().run("object.repeater.options", json!({ "spaceX": 12.0 })).unwrap();
                panel.frame();
                assert_eq!(option(&panel, "hexGrid"), json!("none"), "{key}, preview {preview}");
                set(&mut panel, key, value);
                ok(&mut panel);
                assert!(!is_open(&panel), "{key}, preview {preview}: OK is not refused");
                assert_eq!((option(&panel, "hexGrid"), option(&panel, "hexGap")), shown, "{key}, preview {preview}");
            }
        }
    }

    /// Choosing the opening Hex Grid choice again after a command turned the hex grid off turns it back on. Going back to
    /// it before the command leaves the command's space.
    #[test]
    fn a_hex_choice_set_back_to_its_opening_value_turns_the_hex_grid_on_after_a_command() {
        let off = |panel: &mut Panel| {
            panel.app().run("object.repeater.options", json!({ "spaceX": 12.0 })).unwrap();
            panel.frame();
            assert_eq!(option(panel, "hexGrid"), json!("none"), "the command");
        };
        for edited_after in [true, false] {
            let mut panel = adjusting(json!({ "hexGrid": "auto", "hexGap": 2.0 }));
            panel.click("Preview");
            panel.frame();
            set(&mut panel, "hexGrid", json!("hexByRow"));
            if edited_after {
                off(&mut panel);
                set(&mut panel, "hexGrid", json!("auto"));
            } else {
                set(&mut panel, "hexGrid", json!("auto"));
                off(&mut panel);
            }
            ok(&mut panel);
            assert!(!is_open(&panel), "edited after the command: {edited_after}");
            let shown = ["hexGrid", "hexGap", "spaceX"].map(|key| option(&panel, key));
            let space = if edited_after { [json!("auto"), json!(2.0)] } else { [json!("none"), Value::Null] };
            assert_eq!(shown[..2], space, "edited after the command: {edited_after}");
            assert_eq!(shown[2] == json!(12.0), !edited_after, "{}", shown[2]);
        }
    }

    /// With the hex grid still on, a gap that a command set while the dialog was open stays when only the choice is edited.
    #[test]
    fn a_hex_choice_keeps_the_gap_a_command_set() {
        for preview in [false, true] {
            let mut panel = adjusting(json!({ "hexGrid": "auto", "hexGap": 2.0 }));
            if !preview {
                panel.click("Preview");
                panel.frame();
            }
            panel.app().run("object.repeater.options", json!({ "hexGap": 4.0 })).unwrap();
            panel.frame();
            set(&mut panel, "hexGrid", json!("hexByRow"));
            ok(&mut panel);
            assert_eq!((option(&panel, "hexGrid"), option(&panel, "hexGap")), (json!("hexByRow"), json!(4.0)), "preview {preview}");
        }
    }

    /// Two extents edited before the hex grid was chosen hold the cell inside them, and the rows show the cell.
    #[test]
    fn a_hex_grid_shows_the_cell_that_fits_two_edited_extents() {
        let mut panel = adjusting(json!({}));
        set(&mut panel, "extentW", json!(40.0));
        set(&mut panel, "extentH", json!(40.0));
        set(&mut panel, "hexGrid", json!("auto"));
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(20.0)));
        assert_eq!((panel.value("Extent W").as_deref(), panel.value("Extent H").as_deref()), (Some("40 pt"), Some("20 pt")));
        // The typed height comes back with the hex grid off.
        set(&mut panel, "hexGrid", json!("none"));
        assert_eq!((option(&panel, "extentH"), panel.value("Extent H").as_deref()), (json!(40.0), Some("40 pt")));
        set(&mut panel, "hexGrid", json!("auto"));
        ok(&mut panel);
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(20.0)));
    }

    /// Extents set in one pass with the hex grid both hold the cell: 40 by 15 fits a 2:1 source at 30 by 15.
    #[test]
    fn extents_set_together_with_a_hex_grid_both_hold_the_cell() {
        let mut panel = adjusting(json!({}));
        let ctx = panel.ctx().clone();
        panel.app().dialogs().unwrap().with(|host| {
            for (key, value) in [("extentW", json!(40.0)), ("extentH", json!(15.0)), ("hexGrid", json!("auto"))] {
                host.set_json_field(&ctx, dialog_id(KEY), key, value).unwrap();
            }
        });
        panel.frame();
        panel.frame();
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(30.0), json!(15.0)));
    }

    /// With Preview off the rows show the extents that OK applies.
    #[test]
    fn turning_the_preview_off_shows_the_typed_extents() {
        let mut panel = adjusting(json!({}));
        set(&mut panel, "extentW", json!(40.0));
        set(&mut panel, "extentH", json!(40.0));
        set(&mut panel, "hexGrid", json!("auto"));
        assert_eq!(panel.value("Extent H").as_deref(), Some("20 pt"));
        panel.click_role("Preview", craft::ui::contract::Role::CHECK_BOX);
        panel.frame();
        assert_eq!((option(&panel, "extentH"), panel.value("Extent H").as_deref()), (json!(10.0), Some("40 pt")));
        set(&mut panel, "hexGrid", json!("none"));
        assert_eq!(panel.value("Extent H").as_deref(), Some("40 pt"));
        ok(&mut panel);
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(40.0)));
    }

    #[test]
    fn turning_a_hex_grid_back_off_restores_unedited_extents() {
        let mut panel = adjusting(json!({ "extentW": 40, "extentH": 40 }));
        let undo = steps(&panel);
        set(&mut panel, "hexGrid", json!("hexByColumn"));
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(20.0)));
        assert_eq!(panel.value("Extent H").as_deref(), Some("20 pt"));
        set(&mut panel, "hexGrid", json!("none"));
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(40.0)));
        assert_eq!(panel.value("Extent H").as_deref(), Some("40 pt"));
        ok(&mut panel);
        assert_eq!(steps(&panel), undo);
    }

    /// With a hex grid on, the extent edited last sets the cell's size, and the other row shows the length that keeps
    /// the source's proportions.
    #[test]
    fn the_other_extent_follows_the_edited_one_in_a_hex_grid() {
        let mut panel = adjusting(json!({ "hexGrid": "auto" }));
        set(&mut panel, "extentW", json!(40.0));
        assert_eq!(option(&panel, "extentH"), json!(20.0));
        assert_eq!(panel.value("Extent H").as_deref(), Some("20 pt"));
        set(&mut panel, "extentH", json!(30.0));
        assert_eq!(option(&panel, "extentW"), json!(60.0));
        assert_eq!(panel.value("Extent W").as_deref(), Some("60 pt"));
        ok(&mut panel);
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(60.0), json!(30.0)));
    }

    /// Rotation changes the cell of a hex grid, so an extent's opening value can then be an edit.
    #[test]
    fn an_extent_set_back_to_its_opening_value_still_sizes_a_turned_hex_grid() {
        let mut panel = adjusting(json!({ "hexGrid": "auto" }));
        assert_eq!(option(&panel, "extentH"), json!(10.0));
        set(&mut panel, "angle", json!(90.0));
        let near = |panel: &Panel, key: &str, value: f64| (option(panel, key).as_f64().unwrap() - value).abs() < 1e-9;
        assert!(near(&panel, "extentW", 10.0) && near(&panel, "extentH", 20.0));
        set(&mut panel, "extentH", json!(10.0));
        assert!(near(&panel, "extentW", 5.0) && near(&panel, "extentH", 10.0));
        ok(&mut panel);
        assert!(near(&panel, "extentW", 5.0) && near(&panel, "extentH", 10.0));
    }

    /// The scale limits and Tone Rotation take input only while Scaling and Rotate by Tone use them, as in the panel.
    #[test]
    fn an_option_that_has_no_effect_is_dimmed_until_its_setting_uses_it() {
        let mut panel = adjusting(json!({}));
        for (name, dimmed, key, value, off) in [
            ("Minimum Scale", "scaleMin", "scaling", json!("backdropContent"), json!("none")),
            ("Maximum Scale", "scaleMax", "scaling", json!("backdropContent"), json!("none")),
            ("Tone Rotation", "toneRotation", "rotateByTone", json!(true), json!(false)),
        ] {
            assert!(!panel.enabled_role(name, Role::SPIN_BUTTON), "{name}");
            assert_refused(&mut panel, dimmed, json!(30.0));
            set(&mut panel, key, value);
            assert!(panel.enabled_role(name, Role::SPIN_BUTTON), "{name}");
            set(&mut panel, dimmed, json!(30.0));
            assert_eq!(option(&panel, dimmed), json!(30.0), "{name}");
            set(&mut panel, key, off);
        }
        let mut along_path = adjusting(json!({ "geometry": "alongPath" }));
        assert!(!along_path.enabled_role("Rotation", Role::SPIN_BUTTON));
        assert_refused(&mut along_path, "angle", json!(30.0));
    }

    /// Asserts that the dimmed row `key` takes no `value` and that the Repeater keeps its own.
    fn assert_refused(panel: &mut Panel, key: &str, value: Value) {
        let (before, ctx) = (option(panel, key), panel.ctx().clone());
        assert_ne!(before, value, "{key}");
        let set = panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog_id(KEY), key, value));
        assert!(set.is_err(), "{key} takes no value while it is dimmed");
        panel.frame();
        assert_eq!(option(panel, key), before, "{key}");
    }

    /// Resize Changes Copy Count is dimmed for a Grid Repeater that has a template, and its tooltip gives the reason.
    #[test]
    fn the_resize_option_is_dimmed_for_a_template_and_says_why() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let [boundary, source, area] = [(0, 100), (150, 10), (170, 20)].map(|(x, side)| {
            let made = app.run("shape.rectangle", json!({"x": x, "y": 0, "width": side, "height": side})).unwrap();
            let id = made["id"].as_u64().unwrap();
            app.session
                .edit("Name", |doc, _| {
                    doc.node_mut(vectorcraft_doc::NodeId(id)).unwrap().name = Some("Tile".to_owned());
                    Ok(())
                })
                .unwrap();
            id
        });
        let group = app.run("object.group", json!({"ids": [area]})).unwrap()["id"].as_u64().unwrap();
        let make = json!({"ids": [boundary, source, group], "boundary": boundary, "geometry": "grid", "templateId": group});
        let repeater = app.run("object.repeater.make", make).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [repeater]})).unwrap();
        let mut panel = opened_over(app);
        assert_eq!(option(&panel, "templateAreas"), json!(1));

        let name = "Resize Changes Copy Count";
        assert!(!panel.enabled_role(name, Role::CHECK_BOX));
        let on = option(&panel, "resizeChangesCount").as_bool().unwrap();
        assert_refused(&mut panel, "resizeChangesCount", json!(!on));
        panel.hover(name);
        panel.advance(2.0);
        panel.frame();
        panel.frame();
        let texts = panel.texts();
        assert!(texts.iter().any(|(text, _)| text.contains(RESIZE_COUNT_TEMPLATE_NOTE)), "{texts:?}");
    }

    #[test]
    fn copy_rotation_previews_and_applies_as_one_undo_step() {
        let mut panel = adjusting(json!({}));
        let before = panel.app().session.active().unwrap().doc.clone();
        let undo = steps(&panel);
        set(&mut panel, "copyRotation", json!(30.0));
        assert_ne!(panel.app().session.active().unwrap().doc, before);
        assert_eq!(option(&panel, "copyRotation"), json!(30.0), "the preview sets the option");
        assert_eq!(option(&panel, "angle"), json!(0.0));
        ok(&mut panel);
        assert!(!is_open(&panel));
        assert_eq!(steps(&panel), undo + 1);
        assert_eq!(option(&panel, "copyRotation"), json!(30.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "copyRotation"), json!(0.0));
    }

    #[test]
    fn cancel_takes_the_grid_preview_back() {
        let mut panel = adjusting(json!({}));
        let before = panel.app().session.active().unwrap().doc.clone();
        let undo = steps(&panel);
        set(&mut panel, "spaceX", json!(40.0));
        assert_eq!(option(&panel, "spaceX"), json!(40.0));
        cancel(&mut panel);
        assert!(!is_open(&panel));
        assert_eq!(panel.app().session.active().unwrap().doc, before);
        assert_eq!(steps(&panel), undo);
    }

    /// The dialog edits one drawing: making another one the active drawing cancels it and takes its preview off.
    #[test]
    fn another_drawing_cancels_the_dialog_and_its_preview() {
        let mut panel = adjusting(json!({}));
        let (drawing, before) = {
            let app = panel.app();
            let state = app.session.active().unwrap();
            (state.uid, state.doc.clone())
        };
        set(&mut panel, "spaceX", json!(40.0));
        panel.app().run("file.new", json!({"width": 50, "height": 50})).unwrap();
        panel.frame();
        panel.frame();
        assert!(!is_open(&panel));
        let app = panel.app();
        let first = app.session.documents().iter().find(|state| state.uid == drawing).unwrap();
        assert_eq!(first.doc, before);
    }

    /// Deleting the Repeater cancels the dialog that edits it.
    #[test]
    fn deleting_the_repeater_cancels_the_dialog() {
        let mut panel = adjusting(json!({}));
        panel.app().run("edit.clear", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(!is_open(&panel));
    }

    /// After Undo a new Repeater can take the id of the one the dialog edits: OK refuses, and the next pass closes the
    /// dialog.
    #[test]
    fn a_repeater_that_takes_the_id_after_undo_is_not_edited() {
        let mut panel = adjusting(json!({}));
        panel.click("Preview");
        panel.frame();
        set(&mut panel, "spaceX", json!(40.0));
        let (id, space) = (option(&panel, "id"), option(&panel, "spaceX"));
        {
            let mut app = panel.app();
            app.run("edit.undo", json!({})).unwrap();
            app.run("select.all", json!({})).unwrap();
            app.run("object.repeater.make", json!({})).unwrap();
        }
        assert_eq!(option(&panel, "id"), id, "the new Repeater has the id");
        let undo = steps(&panel);
        ok(&mut panel);
        assert!(!is_open(&panel));
        assert_eq!(option(&panel, "spaceX"), space);
        assert_eq!(steps(&panel), undo);
    }

    /// The dialog needs a window and a document.
    #[test]
    fn opening_it_without_a_window_or_a_document_is_an_error() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let node = vectorcraft_doc::NodeId(1);
        assert_eq!(vectorcraft_ui_egui::dialogs::repeater_options::open_on(&mut app, node), Err("No window is open.".to_owned()));
        *app.ui_ctx_mut() = Some(egui::Context::default());
        assert_eq!(vectorcraft_ui_egui::dialogs::repeater_options::open_on(&mut app, node), Err("No document is open.".to_owned()));
    }

    /// Opening the dialog again rolls its preview back first, so the rows show the Repeater's own values.
    #[test]
    fn opening_it_again_shows_the_values_without_the_preview() {
        let mut panel = adjusting(json!({ "spaceX": 5.0 }));
        let undo = steps(&panel);
        set(&mut panel, "spaceX", json!(40.0));
        reopen(&mut panel);
        assert_eq!(panel.value("Space X").as_deref(), Some("5 pt"));
        assert_eq!(option(&panel, "spaceX"), json!(5.0));
        ok(&mut panel);
        assert_eq!(steps(&panel), undo);
    }

    /// An object that is not a Repeater is refused, and the open dialog goes on with its preview.
    #[test]
    fn opening_it_on_other_art_keeps_the_open_dialog() {
        let mut panel = adjusting(json!({ "spaceX": 5.0 }));
        set(&mut panel, "spaceX", json!(40.0));
        let other = vectorcraft_doc::NodeId(u64::MAX);
        let refused = vectorcraft_ui_egui::dialogs::repeater_options::open_on(&mut *panel.app(), other);
        assert_eq!(refused, Err("Select a Repeater.".to_owned()));
        panel.frame();
        assert!(is_open(&panel));
        assert_eq!(option(&panel, "spaceX"), json!(40.0));
        set(&mut panel, "spaceX", json!(30.0));
        assert_eq!(option(&panel, "spaceX"), json!(30.0));
    }

    #[test]
    fn cancel_keeps_a_command_run_during_the_preview() {
        let mut panel = adjusting(json!({}));
        let (undo, space) = (steps(&panel), option(&panel, "spaceX"));
        set(&mut panel, "spaceX", json!(40.0));
        panel.app().run("object.repeater.options", json!({ "shiftY": 25.0 })).unwrap();
        panel.frame();
        assert_eq!(option(&panel, "spaceX"), json!(40.0), "the preview runs again over the command's edit");
        cancel(&mut panel);
        assert_eq!(option(&panel, "spaceX"), space);
        assert_eq!(option(&panel, "shiftY"), json!(25.0));
        assert_eq!(steps(&panel), undo + 1);
    }

    /// Values with more places than the fields show stay as they are until they are edited.
    #[test]
    fn ok_without_an_edit_records_nothing() {
        let mut panel = adjusting(json!({ "extentW": 100.0 / 7.0, "spaceY": 10.0 / 3.0, "shiftX": 100.0 / 3.0, "flipRowsVertical": true }));
        let undo = steps(&panel);
        ok(&mut panel);
        assert!(!is_open(&panel));
        for (key, value) in [("extentW", 100.0 / 7.0), ("spaceY", 10.0 / 3.0), ("shiftX", 100.0 / 3.0)] {
            assert_eq!(option(&panel, key), json!(value), "{key}");
        }
        assert_eq!(option(&panel, "flipRowsVertical"), json!(true));
        assert_eq!(steps(&panel), undo);
    }

    /// OK sends the edited options alone, so it keeps what a command did to the others while the dialog was open.
    #[test]
    fn ok_keeps_an_option_a_command_changed_while_the_dialog_was_open() {
        for preview in [false, true] {
            let mut panel = adjusting(json!({}));
            if !preview {
                panel.click("Preview");
                panel.frame();
            }
            assert_eq!(panel.toggled("Preview"), Some(Mixed::Same(preview)));
            let shift = option(&panel, "shiftX");
            panel.app().run("object.repeater.options", json!({ "spaceX": 12.0 })).unwrap();
            panel.frame();
            set(&mut panel, "shiftX", json!(50.0));
            panel.app().run("object.repeater.options", json!({ "spaceY": 9.0 })).unwrap();
            panel.frame();
            ok(&mut panel);
            assert!(!is_open(&panel));
            assert_eq!(option(&panel, "shiftX"), json!(50.0), "preview {preview}");
            for undone in [false, true] {
                assert_eq!(option(&panel, "spaceX"), json!(12.0), "preview {preview}, undone {undone}");
                assert_eq!(option(&panel, "spaceY"), json!(9.0), "preview {preview}, undone {undone}");
                if !undone {
                    panel.app().run("edit.undo", json!({})).unwrap();
                    assert_eq!(option(&panel, "shiftX"), shift, "OK is a step of its own");
                }
            }
        }
    }

    #[test]
    fn an_extent_or_space_that_leaves_no_cell_keeps_the_dialog_open() {
        for preview in [false, true] {
            let mut panel = adjusting(json!({}));
            if !preview {
                panel.click("Preview");
                panel.frame();
            }
            assert_eq!(panel.toggled("Preview"), Some(Mixed::Same(preview)));
            let before = panel.app().session.active().unwrap().doc.clone();
            let undo = steps(&panel);
            for (key, refused) in [("extentW", 0.0), ("extentH", -1.0), ("spaceX", -20.0), ("spaceY", -10.0)] {
                let start = option(&panel, key);
                set(&mut panel, key, json!(refused));
                assert_eq!(panel.app().session.active().unwrap().doc, before, "preview {preview}: {key} {refused} is not drawn");
                ok(&mut panel);
                let held = panel.app().dialogs().unwrap().with(|host| matches!(host.held_state(dialog_id(KEY)), Some(HeldOk::Refused(_))));
                assert!(held, "preview {preview}: {key} {refused} is refused");
                assert_eq!(panel.app().session.active().unwrap().doc, before);
                set(&mut panel, key, start);
            }
            assert_eq!(steps(&panel), undo);
            set(&mut panel, "extentW", json!(25.0));
            ok(&mut panel);
            assert!(!is_open(&panel));
            assert_eq!(option(&panel, "extentW"), json!(25.0));
        }
    }

    /// The rows show the stored values: distances in the General unit, and the flips as check boxes.
    #[test]
    fn the_grid_rows_show_the_options_in_the_general_unit() {
        let mut panel = adjusting(json!({ "spaceX": 72.0, "verticalFirst": true }));
        cancel(&mut panel);
        panel.app().run("prefs.set", json!({ "key": "unitsGeneral", "value": "Inches" })).unwrap();
        reopen(&mut panel);
        assert_eq!(panel.value("Space X").as_deref(), Some("1 in"));
        assert_eq!(panel.toggled("Vertical First"), Some(Mixed::Same(true)));
        panel.click("Flip Alternate Rows Horizontally");
        panel.frame();
        assert_eq!(option(&panel, "flipRowsHorizontal"), json!(true), "the click previews");
        panel.type_into("Space X", "2");
        panel.frame();
        assert_eq!(option(&panel, "spaceX"), json!(144.0));
    }
}
