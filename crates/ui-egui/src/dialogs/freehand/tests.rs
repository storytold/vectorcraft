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
