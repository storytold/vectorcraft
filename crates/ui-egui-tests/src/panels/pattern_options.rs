use serde_json::json;
use vectorcraft_doc::{
    NodeId, NodeKind,
    pattern::{RepeatKind, TileType},
};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::{panels::pattern_options::*, testing::steps::panels::pattern_options::repeat_fields};

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/panels/pattern_options/tests.rs");

    fn brick_repeat(grid_type: TileType, offset: f64) -> (VectorcraftApp, NodeId) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let art = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let repeat = app.run("object.repeat.grid", json!({"ids": [art], "rows": 2, "cols": 2})).unwrap();
        app.run("object.repeat.options", json!({"gridType": grid_type.id(), "brickOffset": offset})).unwrap();
        (app, NodeId(repeat["id"].as_u64().unwrap()))
    }

    fn stored_grid(app: &VectorcraftApp, id: NodeId) -> (u32, TileType) {
        let doc = &app.session.active().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("expected a repeat") };
        let RepeatKind::Grid { cols, grid_type, .. } = &spec.kind else { panic!("expected a grid repeat") };
        (*cols, *grid_type)
    }

    fn pump_repeat_options(app: &mut VectorcraftApp, ctx: &egui::Context) {
        for _ in 0..2 {
            crate::dialogs::host::pump(app, ctx);
        }
    }

    #[test]
    fn repeat_options_keeps_custom_brick_offset_on_unchanged_ok() {
        let offset = 0.25;
        let tile = TileType::BrickByRow { offset };
        let (mut app, repeat) = brick_repeat(tile, offset);
        let (_, before) = stored_grid(&app, repeat);
        assert_eq!(before, tile, "the fixture has a custom row stagger");

        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        let dialog = crate::dialogs::host::top_dialog(&app).expect("Repeat Options opened");
        let ctx = app.ui_ctx().clone().unwrap();
        let host = app.dialogs().unwrap();
        host.with(|h| h.confirm_by_id(&ctx, dialog));
        pump_repeat_options(&mut app, &ctx);

        assert_eq!(host.with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Accepted));
        assert_eq!(stored_grid(&app, repeat).1, before, "unchanged OK preserves the stored row stagger");
    }

    #[test]
    fn repeat_options_keeps_custom_brick_offset_during_preview_and_cancel() {
        let offset = 0.75;
        let tile = TileType::BrickByColumn { offset };
        let (mut app, repeat) = brick_repeat(tile, offset);
        let (cols, before_tile) = stored_grid(&app, repeat);
        assert_eq!(before_tile, tile, "the fixture has a custom column stagger");
        let before_doc = app.session.active().unwrap().doc.clone();

        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        let dialog = crate::dialogs::host::top_dialog(&app).expect("Repeat Options opened");
        let ctx = app.ui_ctx().clone().unwrap();
        let host = app.dialogs().unwrap();
        host.with(|h| h.set_json_field(&ctx, dialog, "preview", json!(true))).unwrap();
        pump_repeat_options(&mut app, &ctx);
        let edited_cols = cols + 1;
        host.with(|h| h.set_json_field(&ctx, dialog, "cols", json!(edited_cols))).unwrap();
        pump_repeat_options(&mut app, &ctx);
        let (live_cols, live_tile) = stored_grid(&app, repeat);

        host.with(|h| h.cancel_by_id(&ctx, dialog));
        pump_repeat_options(&mut app, &ctx);

        assert_eq!(live_cols, edited_cols, "the column edit reached the document during Preview");
        assert_eq!(live_tile, before_tile, "the live column edit preserves the stored stagger");
        assert_eq!(app.session.active().unwrap().doc, before_doc, "Cancel restores the original document");
    }

    /// Two selected brick-by-row repeats whose offsets differ.
    fn two_brick_repeats() -> (VectorcraftApp, [NodeId; 2], [TileType; 2]) {
        let tiles = [0.25, 0.75].map(|offset| TileType::BrickByRow { offset });
        let (mut app, first) = brick_repeat(tiles[0], 0.25);
        let art = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let second = app.run("object.repeat.grid", json!({"ids": [art], "rows": 2, "cols": 2})).unwrap()["id"].as_u64().unwrap();
        app.run("object.repeat.options", json!({"gridType": "brickByRow", "brickOffset": 0.75})).unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        let repeats = [first, NodeId(second)];
        assert_eq!(repeats.map(|r| stored_grid(&app, r).1), tiles, "the fixture has two offsets");
        (app, repeats, tiles)
    }

    /// Preview, with Grid Type switched to Grid and back, and OK leave each selected repeat its own brick offset, in one
    /// undo step; Cancel puts both repeats back.
    #[test]
    fn repeat_options_keeps_each_selected_repeats_brick_offset() {
        for accept in [true, false] {
            let (mut app, repeats, tiles) = two_brick_repeats();
            let before_doc = app.session.active().unwrap().doc.clone();
            let steps = app.session.active().unwrap().history.undo.len();

            crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
            let dialog = crate::dialogs::host::top_dialog(&app).expect("Repeat Options opened");
            let ctx = app.ui_ctx().clone().unwrap();
            let host = app.dialogs().unwrap();
            for (field, value) in [("preview", json!(true)), ("gridType", json!("grid")), ("gridType", json!("brickByRow")), ("cols", json!(3))] {
                host.with(|h| h.set_json_field(&ctx, dialog, field, value)).unwrap();
                pump_repeat_options(&mut app, &ctx);
                if app.session.active().unwrap().doc != before_doc {
                    let shown = repeats.map(|r| stored_grid(&app, r).1);
                    assert!(shown == tiles || shown == [TileType::Grid; 2], "Preview after {field}: {shown:?}");
                }
            }
            let expected = [(3, tiles[0]), (3, tiles[1])];
            assert_eq!(repeats.map(|r| stored_grid(&app, r)), expected, "Preview keeps both offsets");

            host.with(|h| if accept { h.confirm_by_id(&ctx, dialog) } else { h.cancel_by_id(&ctx, dialog) });
            pump_repeat_options(&mut app, &ctx);
            let undo_steps = app.session.active().unwrap().history.undo.len();
            if accept {
                assert_eq!(repeats.map(|r| stored_grid(&app, r)), expected, "OK keeps both offsets");
                assert_eq!(undo_steps, steps + 1, "OK is one undo step");
                app.run("edit.undo", json!({})).unwrap();
                assert_eq!(repeats.map(|r| stored_grid(&app, r)), [(2, tiles[0]), (2, tiles[1])], "Undo restores both repeats");
            } else {
                assert_eq!(app.session.active().unwrap().doc, before_doc, "Cancel restores the original document");
                assert_eq!(undo_steps, steps, "Cancel records no undo step");
            }
        }
    }

    /// Shift+Enter in the Name field renames the pattern and keeps the field active; Enter then
    /// renames it again and ends the editing.
    #[test]
    fn shift_enter_in_the_name_field_renames_the_pattern_and_keeps_the_focus() {
        let mut panel = editing_panel();
        let named = |panel: &Panel, name: &str| panel.app().session.active().unwrap().doc.pattern(name).is_some();
        panel.frame();
        panel.type_into_with("Name", "Stripes", egui::Modifiers::SHIFT);
        assert!(named(&panel, "Stripes"), "Shift+Enter applies the name");
        assert!(panel.focused("Name"), "the field keeps the focus");
        panel.type_into("Name", "Waves");
        assert!(named(&panel, "Waves"), "Enter applies the name");
        assert!(!panel.focused("Name"), "Enter ends the editing");
    }

    /// The Constrain Width and Height Proportions link sits right of the Width and Height fields,
    /// between them. A click turns it on (the preference the Transform panel's link sets), and then
    /// a new width changes the height in proportion (#8566). With the link off, Ctrl/Cmd+Enter in a
    /// field keeps the proportions too. While Size Tile to Art is on, the link is disabled with the
    /// fields.
    #[test]
    fn the_size_link_keeps_the_tile_proportions() {
        const LINK: &str = "Constrain Width and Height Proportions";
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 10})).unwrap();
        let mut panel = Panel::new(app, show);
        let size = |panel: &Panel| {
            let tile = panel.app().session.active().unwrap().doc.pattern("Dots").unwrap().tile;
            (tile.width(), tile.height())
        };
        panel.frame();
        let (w, h, link) = (panel.rect("Width"), panel.rect("Height"), panel.rect(LINK));
        assert!(panel.enabled(LINK));
        assert!(link.left() >= w.right() && link.left() >= h.right(), "right of the fields: {link:?}, {w:?}, {h:?}");
        assert!(w.center().y < link.center().y && link.center().y < h.center().y, "between them: {link:?}, {w:?}, {h:?}");
        assert!(!panel.app().session.prefs.constrain_proportions);
        panel.click(LINK);
        assert!(panel.app().session.prefs.constrain_proportions, "the click turned the link on");
        panel.type_into("Width", "40");
        assert_eq!(size(&panel), (40.0, 20.0), "a new width changed the height in proportion");
        panel.app().run("prefs.set", json!({"key": "constrainProportions", "value": false})).unwrap();
        panel.type_into("Height", "30");
        assert_eq!(size(&panel), (40.0, 30.0), "with the link off a new height leaves the width");
        panel.type_into_with("Height", "15", egui::Modifiers::COMMAND);
        assert_eq!(size(&panel), (20.0, 15.0), "Ctrl/Cmd+Enter kept the proportions with the link off");
        panel.app().run("pattern.options", json!({"sizeTileToArt": true})).unwrap();
        panel.frame();
        assert!(!panel.enabled(LINK) && !panel.enabled("Width"), "disabled with Size Tile to Art");
    }

    #[test]
    fn a_name_draft_does_not_follow_pattern_options_to_the_next_document() {
        let mut panel = editing_panel();
        {
            let mut app = panel.app();
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
            app.run("object.pattern.make", json!({"name": "Dots"})).unwrap();
        }
        let source = panel.app().session.active().unwrap().uid;
        panel.click_role("Name", craft::ui::contract::Role::TEXT_INPUT);
        panel.type_text("Stripes");
        assert_eq!(panel.value("Name").as_deref(), Some("Stripes"));

        panel.app().run("window.nextDocument", json!({})).unwrap();
        panel.frame();
        assert_ne!(panel.app().session.active().unwrap().uid, source);
        assert_eq!(panel.value("Name").as_deref(), Some("Dots"));
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(panel.app().session.active().unwrap().doc.pattern("Dots").is_some());

        panel.app().run("window.previousDocument", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().uid, source);
        assert_eq!(panel.value("Name").as_deref(), Some("Dots"));
        assert!(panel.app().session.active().unwrap().doc.pattern("Dots").is_some());
    }

    /// The tile's width and height of the pattern "Dots".
    fn tile_size(panel: &Panel) -> (f64, f64) {
        let app = panel.app();
        let tile = &app.session.active().unwrap().doc.pattern("Dots").unwrap().tile;
        (tile.width(), tile.height())
    }

    /// With the Width field focused, a wheel notch steps it only while the pointer is over it: over another control,
    /// or over the unfocused Height field, the wheel scrolls the panel and the tile keeps its size.
    #[test]
    fn the_wheel_steps_the_focused_number_field_only_under_the_pointer() {
        use craft::ui::contract::Role;
        let mut panel = editing_panel();
        panel.room(egui::vec2(220.0, 320.0));
        panel.frame();
        assert_eq!(tile_size(&panel), (10.0, 10.0));
        panel.click_role("Width", Role::SPIN_BUTTON);
        assert!(panel.focused("Width"), "the click focuses Width");

        // One whole notch at `at` (a value control counts point scroll in notches), then the frame after the wheel
        // gesture's gap, which ends the gesture.
        let notch_points = craft::behavior::wheel::WheelNotch::DEFAULT.points(0.0);
        let notch = |panel: &mut Panel, at: egui::Pos2| {
            panel.scroll_at(at, -notch_points);
            panel.advance(1.0);
            panel.frame();
        };

        let check = panel.rect("Size Tile to Art").center();
        notch(&mut panel, check);
        assert_eq!(tile_size(&panel), (10.0, 10.0), "a notch over Size Tile to Art leaves the focused Width alone");
        assert!(panel.focused("Width"), "Width keeps the focus");

        let height = panel.rect_role("Height", Role::SPIN_BUTTON).center();
        notch(&mut panel, height);
        assert_eq!(tile_size(&panel), (10.0, 10.0), "a notch over the unfocused Height steps neither field");

        let width = panel.rect_role("Width", Role::SPIN_BUTTON).center();
        notch(&mut panel, width);
        assert_eq!(tile_size(&panel), (9.0, 10.0), "a notch over the focused Width steps it");
    }

    /// A wheel run over a number field shows every value in the tiling before it ends, and is one undo step. With the
    /// link on, the height follows the width from the tile the run began with.
    #[test]
    fn a_wheel_run_shows_in_the_tiling_as_it_turns() {
        let steps = |panel: &Panel| panel.app().session.active().unwrap().history.undo.len();
        let mut panel = editing_panel();
        panel.app().run("prefs.set", json!({"key": "constrainProportions", "value": true})).unwrap();
        let before = steps(&panel);
        panel.wheel_field("Width", 2);
        assert_eq!(tile_size(&panel), (12.0, 12.0), "the tile follows the wheel");
        assert_eq!(steps(&panel), before, "the run is not over");
        panel.end_wheel();
        assert_eq!((tile_size(&panel), steps(&panel)), ((12.0, 12.0), before + 1), "one step for the run");
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(tile_size(&panel), (10.0, 10.0));

        let dim = |panel: &Panel| panel.app().session.active().unwrap().doc.pattern("Dots").unwrap().dim_copies;
        let shown = dim(&panel);
        panel.click_role("Dim Copies to", craft::ui::contract::Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("30");
        assert_eq!(dim(&panel), 30.0, "the copies dim as the value is typed");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!((dim(&panel), steps(&panel)), (shown, before), "Escape puts the value back, with no undo step");
    }

    /// Renaming a pattern during a wheel run keeps the width it showed and ends the run before more wheel input.
    #[test]
    fn a_rename_during_a_wheel_run_keeps_the_previewed_width() {
        let mut panel = editing_panel();
        panel.wheel_field("Width", 2);
        let width = tile_size(&panel).0;
        assert!(width > 10.0, "the wheel previews a wider tile");
        panel.app().run("pattern.options", json!({"name": "Dots", "newName": "Stripes"})).unwrap();
        panel.wheel_on("Width", 2);
        panel.end_wheel();
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.pattern("Stripes").unwrap().tile.width(), width, "the rename keeps the previewed width");
        assert!(st.doc.pattern("Dots").is_none(), "the old name is gone");
    }

    /// Undo drops a Width typed and not yet entered, though it takes back another option and leaves the width as it was.
    #[test]
    fn undo_drops_an_unfinished_width() {
        use egui::{Key, Modifiers};
        let mut panel = editing_panel();
        panel.app().run("pattern.options", json!({"name": "Dots", "dimCopies": 30})).unwrap();
        panel.click_role("Width", craft::ui::contract::Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("20+");
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(tile_size(&panel), (1.0, 10.0), "the width takes 1 pt, not 20+1");
    }

    /// Typing 0.5 over a width that showed goes on past its "0", and a 0 entered there puts back the width the edit began
    /// with and shows the refusal.
    #[test]
    fn a_width_of_zero_types_over_a_previewed_one() {
        use egui::{Key, Modifiers};
        let mut panel = editing_panel();
        let type_zero = |panel: &mut Panel| {
            panel.click_role("Width", craft::ui::contract::Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("30");
            assert_eq!(tile_size(panel).0, 30.0, "the typed width shows");
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("0");
            panel.frame();
        };
        type_zero(&mut panel);
        panel.type_text(".5");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(tile_size(&panel), (0.5, 10.0));
        type_zero(&mut panel);
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(tile_size(&panel), (0.5, 10.0), "the width before the edit");
        assert!(panel.app().ui.status.contains("width must be"), "{}", panel.app().ui.status);
        assert!(!panel.app().session.in_interaction(), "no preview is open");
    }

    /// Typing a width under 1 leaves the tile as it is at the "0", without the refusal of a width of 0, which shows when
    /// a 0 is entered.
    #[test]
    fn a_width_under_one_types_without_a_refusal() {
        use egui::{Key, Modifiers};
        let mut panel = editing_panel();
        panel.click_role("Width", craft::ui::contract::Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        for text in ["0", ".", "5"] {
            panel.type_text(text);
            assert!(!panel.app().ui.status.contains("width must be"), "after {text:?}: {}", panel.app().ui.status);
        }
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(tile_size(&panel), (0.5, 10.0));
        panel.type_into("Width", "0");
        assert!(panel.app().ui.status.contains("width must be"), "{}", panel.app().ui.status);
        assert_eq!(tile_size(&panel), (0.5, 10.0), "a width of 0 changes nothing");
    }
}
