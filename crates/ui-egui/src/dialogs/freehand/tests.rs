use super::*;
use craft::ui::dialog::DialogId;
use vectorcraft_engine::Session;

include!("../../tests/support/dialogs/freehand/tests.rs");

#[test]
fn the_fidelity_keys_step_finely_at_the_low_end() {
    let up: Vec<f64> = std::iter::successors(Some(0.01), |&v| Some(fidelity_step(v, 1.0))).take(21).collect();
    assert_eq!(up, [0.01, 0.02, 0.03, 0.04, 0.05, 0.06, 0.07, 0.08, 0.09, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 2.0, 3.0]);
    // Down retraces the same steps.
    let down: Vec<f64> = std::iter::successors(Some(3.0), |&v| Some(fidelity_step(v, -1.0))).take(21).collect();
    assert_eq!(down, up.iter().rev().copied().collect::<Vec<_>>());
    // Ten steps at once (Shift) multiply or divide by ten.
    assert_eq!((fidelity_step(0.01, 10.0), fidelity_step(0.1, 10.0), fidelity_step(1.0, 10.0)), (0.1, 1.0, 10.0));
    assert_eq!((fidelity_step(10.0, -10.0), fidelity_step(1.0, -10.0), fidelity_step(0.1, -10.0), fidelity_step(0.03, 10.0)), (1.0, 0.1, 0.01, 0.3));
    // A value between steps goes to the next one in its direction.
    assert_eq!((fidelity_step(0.035, 1.0), fidelity_step(0.035, -1.0), fidelity_step(1.5, 1.0), fidelity_step(1.5, -1.0)), (0.04, 0.03, 2.0, 1.0));
}

/// Smooth Tool Options shows Smoothness under Fidelity, at 50% until it is set, and OK sets it from 0% to 100%; a
/// Smoothness past 100% is refused and sets nothing. The other freehand tools have no Smoothness.
#[test]
fn smooth_tool_options_set_the_smoothness() {
    let mut app = app();
    let smooth = app.session.tool_options_of("smooth");
    assert_eq!(smooth["smoothness"], json!(50.0));
    let present: Vec<&str> = KEYS.iter().copied().filter(|key| smooth.get(*key).is_some()).collect();
    let keys: Vec<String> = params("smooth", &present).iter().map(|p| p.key.to_string()).collect();
    let (fidelity, smoothness) = (keys.iter().position(|k| k == "fidelity"), keys.iter().position(|k| k == "smoothness"));
    assert!(fidelity.is_some() && fidelity < smoothness, "{keys:?}");
    for value in [30.0, 0.0, 100.0] {
        set_through_dialog(&mut app, "smooth", &[("smoothness", json!(value))]);
        assert_eq!(app.session.tool_options_of("smooth")["smoothness"], json!(value));
    }
    let key = app.run("tool.options", json!({"tool": "smooth"})).unwrap()["dialog"].as_str().unwrap().to_owned();
    let (ctx, id) = (app.ui_ctx.clone().expect("a window"), open_id(&app, &key));
    let host = app.dialogs().expect("a window");
    assert!(host.with(|host| host.set_json_field(&ctx, id, "smoothness", json!(120))).is_err(), "120% is refused");
    host.with(|host| host.cancel_by_id(&ctx, id));
    assert_eq!(app.session.tool_options_of("smooth")["smoothness"], json!(100.0));
    for tool in ["pencil", "paintbrush", "blobBrush", "eraser"] {
        assert!(app.session.tool_options_of(tool).get("smoothness").is_none(), "{tool}");
    }
}

/// The Fidelity the open Tool Options dialog holds, `None` once it is closed.
fn draft_fidelity(panel: &crate::tests::panel_harness::Panel) -> Option<f64> {
    panel.app().dialogs().and_then(|d| d.with(|host| host.get::<HostedParamDialog>().and_then(|dialog| dialog.fields().number("fidelity"))))
}

/// The Fidelity slider of every freehand tool steps through the field's values: an arrow key takes the next hundredth
/// at the Accurate end, Shift with an arrow multiplies by ten, and a wheel notch takes one step back.
#[test]
fn the_fidelity_slider_keys_and_wheel_step_finely_at_the_low_end() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers, vec2};
    for tool in ["pencil", "paintbrush", "smooth", "blobBrush"] {
        let min = vectorcraft_tools::draw2::min_fidelity(tool);
        let mut app = app();
        app.run("tool.setOption", json!({"tool": tool, "values": {"fidelity": min}})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.room(vec2(1000.0, 1200.0));
        crate::toolbar::open_options(&mut panel.app(), tool).unwrap();
        panel.frame();
        assert_eq!(draft_fidelity(&panel), Some(min), "{tool}");
        // The field comes after the slider, so Shift+Tab from the field gives the slider the focus.
        panel.click_role("Fidelity", Role::SPIN_BUTTON);
        panel.key(Key::Tab, Modifiers::SHIFT);
        let at = |hundredths: f64| fidelity_round(min + hundredths / 100.0);
        panel.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(draft_fidelity(&panel), Some(at(1.0)), "{tool}: an arrow takes the next hundredth");
        panel.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(draft_fidelity(&panel), Some(at(2.0)), "{tool}");
        panel.key(Key::ArrowRight, Modifiers::SHIFT);
        assert_eq!(draft_fidelity(&panel), Some(fidelity_round(at(2.0) * 10.0)), "{tool}: Shift multiplies by ten");
        panel.key(Key::ArrowLeft, Modifiers::NONE);
        assert_eq!(draft_fidelity(&panel), Some(fidelity_step(fidelity_round(at(2.0) * 10.0), -1.0)), "{tool}");
        let before = draft_fidelity(&panel).unwrap();
        let thumb = panel.rect_role("Fidelity", Role::SLIDER).center();
        panel.frame_with(vec![egui::Event::PointerMoved(thumb)]);
        panel.frame_with(vec![craft::ui::testing::pointer::wheel_lines(-1.0)]);
        panel.frame();
        assert_eq!(draft_fidelity(&panel), Some(fidelity_step(before, -1.0)), "{tool}: a wheel notch takes one step");
        assert_eq!(panel.app().session.tool_options_of(tool)["fidelity"].as_f64(), Some(min), "{tool}: the tool changes only on OK");
    }
}

/// The Smooth tool's Fidelity slider and field: a drag or a typed value that Escape cancels leaves the dialog's Fidelity
/// and the tool's as they were; a finished drag or a typed value left with Tab sets the dialog's, and OK sets the tool's.
#[test]
fn a_canceled_fidelity_drag_or_typed_value_leaves_the_dialog_and_the_tool() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers, vec2};
    let mut app = app();
    app.run("tool.setOption", json!({"tool": "smooth", "values": {"fidelity": 2.5}})).unwrap();
    let original = app.session.tool_options_of("smooth");
    let document = app.session.active().unwrap().doc.clone();
    let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1000.0, 1200.0));
    crate::toolbar::open_options(&mut panel.app(), "smooth").unwrap();
    panel.frame();
    assert_eq!(draft_fidelity(&panel), Some(2.5));

    // On the track, above the Accurate and Smooth marks.
    let track = |panel: &crate::tests::panel_harness::Panel| {
        let r = panel.rect_role("Fidelity", Role::SLIDER);
        egui::pos2(r.center().x, r.top() + 5.0)
    };
    let from = track(&panel);
    panel.drag_hold_between(from, from + vec2(60.0, 0.0));
    assert_ne!(draft_fidelity(&panel), Some(2.5), "the dialog's Fidelity follows the drag");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!(draft_fidelity(&panel), Some(2.5), "Escape puts back the Fidelity from before the drag");

    panel.click_role("Fidelity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("7");
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("smooth"), original, "the canceled typed value leaves the tool");
    if draft_fidelity(&panel).is_none() {
        crate::toolbar::open_options(&mut panel.app(), "smooth").unwrap();
        panel.frame();
    }
    assert_eq!(draft_fidelity(&panel), Some(2.5), "the dialog shows the Fidelity from before the typing");

    let from = track(&panel);
    panel.drag_hold_between(from, from + vec2(60.0, 0.0));
    panel.release();
    let dragged = draft_fidelity(&panel).unwrap();
    assert!(dragged > 2.5, "a finished drag sets the dialog's Fidelity: {dragged}");
    assert_eq!(dragged, fidelity_round(dragged), "to the slider's step");
    panel.click_role("Fidelity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("7");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(draft_fidelity(&panel), Some(7.0), "a typed value left with Tab sets the dialog's Fidelity");
    assert_eq!(panel.app().session.tool_options_of("smooth"), original, "the tool keeps its Fidelity until OK");
    panel.click("OK");
    panel.frame();
    assert_eq!(draft_fidelity(&panel), None, "OK closes the dialog");
    assert_eq!(panel.app().session.tool_options_of("smooth")["fidelity"].as_f64(), Some(7.0));
    assert_eq!(panel.app().session.active().unwrap().doc, document);

    panel.app().run("tool.setOption", json!({"tool": "smooth", "values": {"fidelity": 50}})).unwrap();
    crate::toolbar::open_options(&mut panel.app(), "smooth").unwrap();
    panel.frame();
    let from = track(&panel);
    panel.drag_hold_between(from, from - vec2(60.0, 0.0));
    assert!(draft_fidelity(&panel).is_some_and(|x| x <= FIDELITY_MAX), "the drag runs along the slider");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!(draft_fidelity(&panel), Some(50.0), "Escape puts back a Fidelity above the slider's end");
}

/// Paintbrush Tool Options: toggling Edit selected paths turns editWithin off (0) and restores the
/// previous distance when re-enabled; the Reset footer button restores the tool's defaults without
/// closing the dialog.
#[test]
fn paintbrush_options_toggle_edit_selected_paths_and_reset_defaults() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers, vec2};

    let mut app = app();
    app.run("tool.setOption", json!({"tool": "paintbrush", "values": {"fidelity": 6.0, "fill": true, "keepSelected": false, "editWithin": 14.0}}))
        .unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1000.0, 1200.0));
    crate::toolbar::open_options(&mut panel.app(), "paintbrush").unwrap();
    panel.frame();

    let draft = |panel: &crate::tests::panel_harness::Panel| {
        panel.app().dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().map(|d| d.fields().clone()))
    };
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(14.0));

    // Setting editWithin to 0 by command on a freshly opened dialog remembers 14 px before disabling.
    crate::dialogs::tests::set(&mut panel.app(), "editWithin", json!(0));
    panel.frame();
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.0));
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(14.0));

    // Unchecking Edit selected paths sets editWithin to 0; checking again restores 14 px.
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.0));
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(14.0));

    // Typing 0 disables the option while remembering the prior positive distance (14 px).
    panel.click_role("Edit selected paths within", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("0");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.0));
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(14.0));

    // Canceling a Within slider drag with Escape keeps a typed distance above 20 px intact.
    panel.click_role("Edit selected paths within", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("60");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(60.0));
    let r = panel.rect_role("Edit selected paths within", Role::SLIDER);
    panel.drag_hold_between(egui::pos2(r.right() - 4.0, r.center().y), egui::pos2(r.left() + 4.0, r.center().y));
    assert!(draft(&panel).unwrap().number("editWithin").is_some_and(|x| x <= WITHIN_SLIDER_MAX));
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(60.0));

    // Sub-1 px accepted distances (0.5 px) are restored verbatim across uncheck/recheck.
    crate::dialogs::tests::set(&mut panel.app(), "editWithin", json!(0.5));
    panel.frame();
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.0));
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.5));

    // Editing Fidelity and clicking Reset restores factory defaults without closing the dialog.
    panel.click_role("Fidelity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("9");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(draft(&panel).unwrap().number("fidelity"), Some(9.0));

    panel.click("Reset");
    panel.frame();
    let reset = draft(&panel).expect("Reset keeps Paintbrush Options open");
    assert_eq!(reset.number("fidelity"), Some(1.5));
    assert_eq!(reset.bool("fill"), Some(false));
    assert_eq!(reset.bool("keepSelected"), Some(true));
    assert_eq!(reset.number("editWithin"), Some(12.0));
    assert_eq!(reset.number("closeWithin"), Some(15.0));

    panel.click("OK");
    panel.frame();
    panel.frame();
    assert!(draft(&panel).is_none(), "OK closes the dialog");
    let opts = panel.app().session.tool_options_of("paintbrush");
    assert_eq!(opts["fidelity"], json!(1.5));
    assert_eq!(opts["fill"], json!(false));
    assert_eq!(opts["keepSelected"], json!(true));
    assert_eq!(opts["editWithin"], json!(12.0));
}

/// Paintbrush Tool Options opens on the `paintbrushClickDrawsDot` preference and OK stores it, not as a tool option;
/// Cancel leaves it as it was. The other freehand tools have no such row.
#[test]
fn paintbrush_tool_options_show_and_store_click_draws_a_dot() {
    let mut app = app();
    let field = |app: &VectorcraftApp| app.dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().unwrap().fields().bool(CLICK_DOT));
    let key = app.run("tool.options", json!({"tool": "paintbrush"})).unwrap()["dialog"].as_str().unwrap().to_owned();
    assert_eq!(field(&app), Some(false));
    let (ctx, id) = (app.ui_ctx.clone().expect("a window"), open_id(&app, &key));
    app.dialogs().unwrap().with(|host| {
        host.set_json_field(&ctx, id, CLICK_DOT, json!(true)).unwrap();
        host.cancel_by_id(&ctx, id);
    });
    assert!(!app.session.prefs.paintbrush_click_draws_dot);

    set_through_dialog(&mut app, "paintbrush", &[(CLICK_DOT, json!(true))]);
    assert!(app.session.prefs.paintbrush_click_draws_dot);
    assert!(app.session.tool_options_of("paintbrush").get(CLICK_DOT).is_none());
    app.run("tool.options", json!({"tool": "paintbrush"})).unwrap();
    assert_eq!(field(&app), Some(true));

    // Left alone in the dialog, the switch follows a value the preference was given meanwhile, and OK keeps it.
    app.run("prefs.set", json!({"key": "paintbrushClickDrawsDot", "value": false})).unwrap();
    crate::dialogs::host::sync(&mut app);
    let id = open_id(&app, &key);
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, "fidelity", json!(3.0))).unwrap();
    assert_eq!(field(&app), Some(false));
    assert!(crate::dialogs::tests::confirm(&mut app));
    assert!(!app.session.prefs.paintbrush_click_draws_dot);
    for tool in ["pencil", "smooth", "blobBrush", "eraser"] {
        assert!(params(tool, &KEYS).iter().all(|row| row.key != CLICK_DOT), "{tool}");
    }
}
