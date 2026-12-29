use super::*;
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/panels/color/tests.rs");

/// Each Recent Colors chip of the Color and Swatches panels is named by its color's values in the color's own model, and
/// hovering it shows them: hex only for an RGB color (#11408).
#[test]
fn a_recent_chip_shows_its_color_in_its_own_model() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for (name, show) in [("Color", show as fn(&mut VectorcraftApp, &mut Ui)), ("Swatches", crate::panels::swatches::show)] {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        app.run("select.none", json!({})).unwrap();
        app.session.recent_colors.clear();
        let colors = [Color::rgb8(35, 91, 176), Color::Gray { k: 0.4 }, Color::lab(52.0, 70.0, -30.0), Color::cmyk(0.0, 1.0, 0.0, 0.0)];
        for color in colors {
            app.run("paint.setFill", json!({"color": color_json(&color), "keepModel": true})).unwrap();
        }
        assert_eq!(app.session.recent_colors.iter().copied().rev().collect::<Vec<_>>(), colors, "{name}: the stored colors");

        let mut panel = Panel::new(app, show);
        for value in ["C 0% M 100% Y 0% K 0%", "K 40%", "L 52 a 70 b -30", "#235bb0"] {
            panel.frame();
            assert!(panel.shows_role(value, Role::LIST_BOX_OPTION), "{name}: a chip named {value}");
            assert!(panel.painted(value).is_empty(), "{name}: {value} is not painted before the chip is hovered");
            panel.hover(value);
            panel.advance(2.0);
            panel.frame();
            panel.frame();
            assert!(!panel.painted(value).is_empty(), "{name}: the tooltip shows {value}");
        }
    }
}

/// The panel's view and the pop-ups' come back after a restart. Preferences saved without the pop-ups' view, or with
/// one that does not read, show the pop-ups' options and Recent Colors whatever the panel's view is.
#[test]
fn the_pop_ups_view_comes_back_after_a_restart() {
    let restart = |saved: &Value| {
        let bytes = serde_json::to_vec(saved).unwrap();
        crate::UiState::read_preferences(&bytes).expect("the preferences read").ui
    };
    let mut app = app();
    app.run("ui.colorPanel", json!({"options": false})).unwrap();
    app.run("ui.colorPanel", json!({"popup": true, "recentColors": false})).unwrap();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let back = restart(&saved);
    assert!(back.color_panel.hide_options && back.color_panel.recent_colors);
    assert_eq!(back.color_popup, PopupView { hide_options: false, recent_colors: false });
    for junk in [json!("hidden"), json!({"hideOptions": 1, "recentColors": "no"}), Value::Null] {
        saved["color_popup"] = junk;
        let back = restart(&saved);
        assert_eq!(back.color_popup, PopupView::default());
        assert!(back.color_panel.hide_options, "the rest of the preferences still load");
    }
    saved.as_object_mut().unwrap().remove("color_popup");
    assert_eq!(restart(&saved).color_popup, PopupView::default());
}

/// `ui.colorPanel` answers every junk parameter, with and without a document, without a panic.
#[test]
fn ui_color_panel_answers_junk_params_without_a_panic() {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == "ui.colorPanel").expect("registered").3;
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    for p in vectorcraft_testkit::strategies::junk_params(doc, "/nonexistent").into_iter().chain(vectorcraft_testkit::strategies::junk_values()) {
        let _ = app.run("ui.colorPanel", p);
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["mode"], "cmyk");
}

/// The picked mode lasts while the selection stays, also when what is selected is selected again, and ends once a
/// command leaves another selection, also when no window pass runs before the objects are selected again. A batch that
/// ends with the selection it began with keeps it.
#[test]
fn a_picked_mode_ends_when_the_selection_was_left_and_made_again() {
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
    let object = app.session.active().unwrap().selection.objects[0];
    let select = json!({"ids": [object.0]});
    let pick = |app: &mut VectorcraftApp| assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");

    pick(&mut app);
    app.run("select.set", select.clone()).unwrap();
    app.run("paint.setFill", json!({"color": "#cc3344", "keepModel": true})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "cmyk", "the selection stayed");
    let steps = json!({"commands": [{"command": "select.none"}, {"command": "select.set", "params": select}]});
    app.run("command.batch", steps).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "cmyk", "a batch that ends with the same selection");

    app.run("select.none", json!({})).unwrap();
    app.run("select.set", select).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, [object]);
    assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "rgb", "two commands");
}

/// Another object of the same dynamic symbol instance is another selection, although the instance stays selected.
#[test]
fn a_picked_mode_ends_at_another_object_of_a_symbol_instance() {
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    let instance = app.run("symbol.new", json!({"name": "Pair", "ids": [a, b], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");
    for path in [1, 0] {
        app.run("symbol.instance.selectPart", json!({"id": instance, "path": [path]})).unwrap();
        assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "rgb", "object {path}");
    }
}

/// With the Color or the Gradient panel open as a pop-out, each frame at rest runs one pass of the window: no frame
/// runs a second pass that egui discards.
#[test]
fn an_open_color_or_gradient_pop_out_runs_one_pass_a_frame() {
    for panel in ["color", "gradient"] {
        let mut app = app();
        app.run("window.panel", json!({"panel": panel})).unwrap();
        let ctx = crate::testing::ui_context();
        let mut time = 0.0;
        let mut passes = |app: &mut VectorcraftApp| {
            time += 1.0 / 60.0;
            let raw = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0))),
                focused: true,
                ..Default::default()
            };
            let before = ctx.cumulative_pass_nr();
            let _ = crate::testing::app_frame(app, &ctx, raw);
            ctx.cumulative_pass_nr() - before
        };
        for _ in 0..4 {
            passes(&mut app);
        }
        assert_eq!(app.ui.open_panel.as_deref(), Some(panel), "the {panel} pop-out is open");
        let counted: Vec<u64> = (0..10).map(|_| passes(&mut app)).collect();
        assert_eq!(counted, vec![1; 10], "the {panel} pop-out: one pass in each of 10 frames at rest");
    }
}

/// A mixed selection has no editable color, so its units buttons reject pointer and accessibility activation.
#[test]
fn disabled_rgb_units_buttons_reject_activation() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::testing::focus::AccessActionKind;

    let mut app = app();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    let second = app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.all", json!({})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("paint.setFill", json!({"color": "#00ff00", "ids": [second]})).unwrap();
    app.run("ui.colorPanel", json!({"mode": "rgb", "rgbPercent": false})).unwrap();
    let mut panel = Panel::new(app, show);
    for name in ["Red units", "Green units", "Blue units"] {
        assert!(!panel.enabled_role(name, Role::BUTTON), "{name} is disabled for mixed paints");
        let cell = panel.rect_role(name, Role::BUTTON).center();
        panel.advance(1.0);
        panel.double_click_at(cell);
        assert!(!panel.app().ui.color_panel.rgb_percent, "disabled pointer activation changes nothing");
        panel.access_role(name, Role::BUTTON, AccessActionKind::Click);
        assert!(!panel.app().ui.color_panel.rgb_percent, "disabled accessibility activation changes nothing");
    }
}
