use super::super::effect_params::{GAUSSIAN_BLUR, GLASS, RADIAL_BLUR, ROUGH_PASTELS, SCRIBBLE, SMART_BLUR, TEXTURIZER};
use super::super::tests_warp::{json_fields, set};
use crate::tests::panel_harness::Panel;
use craft::ui::contract::Role;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use egui::{Key, Modifiers, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

include!("../../tests/support/dialogs/effect_rows/tests.rs");

#[test]
fn texture_escape_restores_the_texture_the_keys_highlighted() {
    let (mut panel, dialog, id) = open(TEXTURIZER);
    let original = json_fields(&panel.app(), dialog)["texture"].clone();
    panel.click_role("Texture", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    let highlighted = json_fields(&panel.app(), dialog)["texture"].clone();
    assert_ne!(highlighted, original, "the key highlight previews the next texture");
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(still_open(&panel, dialog), "Escape closes the list and leaves the dialog open");
    assert_eq!(json_fields(&panel.app(), dialog)["texture"], original, "Escape restores the texture");
    assert_eq!(live(&panel, id, TEXTURIZER)["texture"], original, "Escape restores the live effect's texture");

    panel.click_role("Texture", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    assert!(still_open(&panel, dialog));
    assert_eq!(json_fields(&panel.app(), dialog)["texture"], highlighted, "Enter keeps the picked texture");
}

/// Scaling and Relief have a slider over the range the effect draws in every dialog with a texture surface. Their
/// number fields take a fraction and a number past the slider's ends, which rests the slider at the nearer end; OK
/// stores the number, and the dialog shows it again.
#[test]
fn texture_scaling_and_relief_have_a_slider_and_keep_numbers_past_its_ends() {
    let scaling = ("Scaling", "scaling", 50.0, 200.0, [("120.5", 120.5, 120.5), ("20", 20.0, 50.0), ("300.25", 300.25, 200.0)]);
    let relief = ("Relief", "relief", 0.0, 50.0, [("7.5", 7.5, 7.5), ("-3", -3.0, 0.0), ("80.25", 80.25, 50.0)]);
    for (effect, rows) in [
        (GLASS, vec![scaling]),
        (TEXTURIZER, vec![scaling, relief]),
        (ROUGH_PASTELS, vec![scaling, relief]),
        ("artistic.underpainting", vec![scaling, relief]),
        ("sketch.conteCrayon", vec![scaling, relief]),
    ] {
        let (mut panel, dialog, id) = open(effect);
        for (label, key, low, high, typed) in &rows {
            assert!(panel.shows_role(label, Role::SLIDER), "{effect}: {label} has a slider");
            assert_eq!(panel.numeric_role(label, Role::SLIDER).map(|n| n.range), Some(*low..=*high), "{effect}: {label}");
            for (by, end) in [(300.0, *high), (-300.0, *low)] {
                panel.drag_hold_role(label, Role::SLIDER, egui::vec2(by, 0.0));
                panel.release();
                assert_eq!(json_fields(&panel.app(), dialog)[*key].as_f64(), Some(end), "{effect}: {label} dragged to an end");
                assert_eq!(live(&panel, id, effect)[*key].as_f64(), Some(end), "{effect}: {label} dragged in the preview");
            }
            for (text, number, thumb) in typed {
                panel.click_role(label, Role::SPIN_BUTTON);
                panel.key(Key::A, Modifiers::COMMAND);
                panel.type_text(text);
                panel.key(Key::Tab, Modifiers::NONE);
                assert_eq!(json_fields(&panel.app(), dialog)[*key].as_f64(), Some(*number), "{effect}: {text} typed in {label}");
                assert_eq!(live(&panel, id, effect)[*key].as_f64(), Some(*number), "{effect}: {text} in the preview");
                assert_eq!(panel.numeric_role(label, Role::SPIN_BUTTON).and_then(|n| n.value), Some(*number), "{effect}: {label} shows {text}");
                assert_eq!(panel.numeric_role(label, Role::SLIDER).and_then(|n| n.value), Some(*thumb), "{effect}: the slider at {text}");
            }
        }
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!still_open(&panel, dialog), "{effect}");
        let stored = live(&panel, id, effect);
        let undo = panel.app().session.active().unwrap().history.undo.len();

        panel.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        panel.frame();
        let dialog = panel.app().effect_dialogs.effect.as_ref().unwrap().id;
        for (label, key, _, high, typed) in &rows {
            let last = typed[2].1;
            assert_eq!(stored[*key].as_f64(), Some(last), "{effect}: OK stores {label}");
            assert_eq!(panel.numeric_role(label, Role::SPIN_BUTTON).and_then(|n| n.value), Some(last), "{effect}: {label} reopens");
            assert_eq!(panel.numeric_role(label, Role::SLIDER).and_then(|n| n.value), Some(*high), "{effect}: {label}'s slider");
        }
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!still_open(&panel, dialog), "{effect}");
        assert_eq!(live(&panel, id, effect), stored, "{effect}: OK without an edit keeps the stored numbers");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "{effect}: OK without an edit adds no undo step");
    }
}

/// Gaussian Blur's Radius, Radial Blur's Amount and Smart Blur's Radius and Threshold have a slider beside their
/// number field. A drag to an end gives that end, so the radius never becomes 0, and the live preview follows. A
/// field refuses a number that the effect draws as another one, and Gaussian Blur's field takes a radius past the
/// slider. OK stores the number, and the dialog shows it again.
#[test]
fn blur_dialogs_have_a_slider_beside_their_field() {
    // The text typed last, the number it stores and the slider's value at it.
    let radius = ("Radius", "radius", 0.1, 250.0, 5.0, ("600 pt", 600.0, 250.0), (1000.0, 1001.0));
    let amount = ("Amount", "amount", 1.0, 100.0, 10.0, ("12.5", 12.5, 12.5), (100.0, 101.0));
    let smart_radius = ("Radius", "radius", 0.1, 100.0, 3.0, ("62.5 pt", 62.5, 62.5), (100.0, 101.0));
    let threshold = ("Threshold", "threshold", 1.0, 100.0, 25.0, ("12.25", 12.25, 12.25), (100.0, 101.0));
    for (effect, row) in [(GAUSSIAN_BLUR, radius), (RADIAL_BLUR, amount), (SMART_BLUR, smart_radius), (SMART_BLUR, threshold)] {
        let (label, key, low, high, default, (text, typed, thumb), (most, past)) = row;
        let (mut panel, dialog, id) = open(effect);
        let near = |value: Option<f64>, want: f64| value.is_some_and(|v| (v - want).abs() < 1e-6);
        let slider = |panel: &Panel| panel.numeric_role(label, Role::SLIDER).and_then(|n| n.value);
        assert!(panel.shows_role(label, Role::SLIDER), "{effect}: {label} has a slider");
        assert_eq!(panel.numeric_role(label, Role::SLIDER).map(|n| n.range), Some(low..=high), "{effect}");
        assert!(near(slider(&panel), default), "{effect}: the slider opens at {:?}", slider(&panel));

        for (by, end) in [(400.0, high), (-400.0, low)] {
            panel.drag_hold_role(label, Role::SLIDER, egui::vec2(by, 0.0));
            panel.release();
            let field = json_fields(&panel.app(), dialog)[key].as_f64();
            assert!(near(field, end), "{effect}: {label} dragged to {end} gives {field:?}");
            let drawn = live(&panel, id, effect)[key].as_f64();
            assert!(near(drawn, end), "{effect}: {label} dragged to {end} previews {drawn:?}");
        }

        let ctx = panel.app().ui_ctx.clone().unwrap();
        let refused = |panel: &Panel, value: f64| {
            let app = panel.app();
            app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, key, json!(value))).is_err()
        };
        assert!(refused(&panel, past), "{effect}: {label} refuses {past}");
        assert!(refused(&panel, -1.0), "{effect}: {label} refuses -1");
        set(&panel.app(), dialog, key, json!(most));
        assert_eq!(json_fields(&panel.app(), dialog)[key].as_f64(), Some(most), "{effect}: {label} takes {most}");
        panel.frame();

        panel.click_role(label, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(text);
        panel.key(Key::Tab, Modifiers::NONE);
        assert!(near(json_fields(&panel.app(), dialog)[key].as_f64(), typed), "{effect}: {text} typed in {label}");
        assert!(near(slider(&panel), thumb), "{effect}: the slider at {text} is {:?}", slider(&panel));
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!still_open(&panel, dialog), "{effect}");
        assert!(near(live(&panel, id, effect)[key].as_f64(), typed), "{effect}: OK stores {label}");

        panel.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        panel.frame();
        let dialog = panel.app().effect_dialogs.effect.as_ref().unwrap().id;
        assert!(near(json_fields(&panel.app(), dialog)[key].as_f64(), typed), "{effect}: {label} reopens");
        assert!(near(slider(&panel), thumb), "{effect}: {label}'s slider reopens at {:?}", slider(&panel));
    }
}

/// Smart Blur's Threshold moves by a whole level on an arrow key in its field or on its slider, and a drag of the
/// slider stops at whole levels. The field also takes the levels below 1 that the effect draws, down to 0.1.
#[test]
fn smart_blurs_threshold_moves_by_whole_levels() {
    let (mut panel, dialog, _) = open(SMART_BLUR);
    let threshold = |panel: &Panel| json_fields(&panel.app(), dialog)["threshold"].as_f64().unwrap();
    assert_eq!(threshold(&panel), 25.0);
    panel.click_role("Threshold", Role::SPIN_BUTTON);
    panel.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(threshold(&panel), 26.0);

    let rail = panel.rect_role("Threshold", Role::SLIDER);
    panel.drag_hold_between(rail.center(), egui::pos2(rail.left() + rail.width() * 0.313, rail.center().y));
    panel.release();
    let dragged = threshold(&panel);
    assert!(dragged > 1.0 && dragged < 50.0 && dragged.fract() == 0.0, "{dragged}");
    panel.access_role("Threshold", Role::SLIDER, craft::ui::testing::focus::AccessActionKind::Focus);
    panel.key(Key::ArrowRight, Modifiers::NONE);
    assert_eq!(threshold(&panel), dragged + 1.0);

    set(&panel.app(), dialog, "threshold", json!(0.1));
    assert_eq!(threshold(&panel), 0.1);
    assert!(refuses(&panel, dialog, "threshold", 0.0));
}

/// Near the left end of Gaussian Blur's slider, a drag reaches the radii below a point.
#[test]
fn gaussian_blurs_slider_reaches_radii_below_a_point() {
    let (mut panel, dialog, _) = open(GAUSSIAN_BLUR);
    let rail = panel.rect_role("Radius", Role::SLIDER);
    panel.drag_hold_between(rail.center(), egui::pos2(rail.left() + rail.width() * 0.15, rail.center().y));
    panel.release();
    let radius = json_fields(&panel.app(), dialog)["radius"].as_f64().unwrap();
    assert!(radius > 0.1 && radius < 1.0, "{radius}");
}

/// An effect saved with a number past what its field takes keeps it when OK is clicked without an edit.
#[test]
fn dialogs_keep_a_stored_number_past_their_field() {
    for (effect, key, stored) in [
        (GAUSSIAN_BLUR, "radius", 5000.0),
        (RADIAL_BLUR, "amount", 250.0),
        (SMART_BLUR, "radius", 400.0),
        (SMART_BLUR, "threshold", 250.0),
        ("pixelate.crystallize", "cellSize", 900.0),
    ] {
        let (mut panel, id) = saved(effect, &json!({key: stored}));
        let undo = panel.app().session.active().unwrap().history.undo.len();
        let dialog = edit(&mut panel, effect);
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!still_open(&panel, dialog), "{effect}");
        assert_eq!(live(&panel, id, effect)[key].as_f64(), Some(stored), "{effect}: the stored {key} stays");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "{effect}: no undo step");
    }
}

/// The Scribble rows that a Settings preset fills.
fn scribble_rows(fields: &Value) -> Vec<Option<f64>> {
    ["angle", "overlap", "overlapVariation", "strokeWidth", "curviness", "curvinessVariation", "spacing", "spacingVariation"]
        .iter()
        .map(|key| fields[*key].as_f64())
        .collect()
}

#[test]
fn scribble_settings_escape_restores_the_rows_the_keys_highlighted() {
    let (mut panel, dialog, id) = open(SCRIBBLE);
    let original = scribble_rows(&json_fields(&panel.app(), dialog));
    panel.click_role("Settings", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    let highlighted = scribble_rows(&json_fields(&panel.app(), dialog));
    assert_ne!(highlighted, original, "the key highlight previews the next preset's rows");
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(still_open(&panel, dialog), "Escape closes the list and leaves the dialog open");
    assert_eq!(scribble_rows(&json_fields(&panel.app(), dialog)), original, "Escape restores the preset's rows");
    assert_eq!(scribble_rows(&live(&panel, id, SCRIBBLE)), original, "Escape restores the live effect");

    panel.click_role("Settings", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    assert!(still_open(&panel, dialog));
    assert_eq!(scribble_rows(&json_fields(&panel.app(), dialog)), highlighted, "Enter keeps the picked preset's rows");
}

#[test]
fn scribble_settings_escape_restores_custom_rows() {
    let (mut panel, dialog, id) = open(SCRIBBLE);
    set(&panel.app(), dialog, "angle", json!(37.0));
    panel.frame();
    let original = scribble_rows(&json_fields(&panel.app(), dialog));
    assert_eq!(original[0], Some(37.0));
    panel.click_role("Settings", Role::COMBO_BOX);
    panel.key(Key::ArrowUp, Modifiers::NONE);
    assert_ne!(scribble_rows(&json_fields(&panel.app(), dialog)), original, "the key highlight previews a preset's rows");
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(still_open(&panel, dialog), "Escape closes the list and leaves the dialog open");
    assert_eq!(scribble_rows(&json_fields(&panel.app(), dialog)), original, "Escape restores the custom rows");
    assert_eq!(scribble_rows(&live(&panel, id, SCRIBBLE)), original, "Escape restores the live effect");
}

fn center(fields: &Value) -> (Value, Value) {
    (fields["centerX"].clone(), fields["centerY"].clone())
}

#[test]
fn the_blur_center_takes_only_a_share_from_0_to_1() {
    let (panel, dialog, _) = open(RADIAL_BLUR);
    let original = center(&json_fields(&panel.app(), dialog));
    for value in [json!(1.5), json!(-0.01), json!("0.5"), Value::Null] {
        let r = crate::testing::control_reply(&mut panel.app(), "ui.dialog.set", json!({"field": "centerX", "value": value}));
        assert_eq!(r["error"], format!("`centerX` can't take {value}"), "{r}");
    }
    assert_eq!(center(&json_fields(&panel.app(), dialog)), original);
    set(&panel.app(), dialog, "centerX", json!(1.0));
    assert_eq!(center(&json_fields(&panel.app(), dialog)).0.as_f64(), Some(1.0));
}

#[test]
fn blur_center_escape_restores_the_center_during_a_held_drag() {
    let (mut panel, dialog, id) = open(RADIAL_BLUR);
    // A click on the well puts the point there, so the drags below start on the point.
    panel.click_role("Blur Center", Role::GROUP);
    let original = center(&json_fields(&panel.app(), dialog));
    panel.drag_hold_role("Blur Center", Role::GROUP, egui::vec2(20.0, 15.0));
    assert_ne!(center(&json_fields(&panel.app(), dialog)), original, "a held drag previews the new center");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert!(still_open(&panel, dialog), "Escape ends the drag and leaves the dialog open");
    assert_eq!(center(&json_fields(&panel.app(), dialog)), original, "Escape restores the center");
    assert_eq!(center(&live(&panel, id, RADIAL_BLUR)), original, "Escape restores the live effect's center");

    panel.drag_hold_role("Blur Center", Role::GROUP, egui::vec2(20.0, 15.0));
    let (x, y) = center(&json_fields(&panel.app(), dialog));
    panel.release();
    let dragged = (json!(super::center_round(x.as_f64().unwrap())), json!(super::center_round(y.as_f64().unwrap())));
    assert_ne!(dragged, original);
    assert_eq!(center(&json_fields(&panel.app(), dialog)), dragged, "releasing the drag keeps the new center, rounded");
}

#[test]
fn blur_center_cancel_restores_a_stored_center_without_rounding_it() {
    let mut app = crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
    app.run("effect.apply", json!({"effect": RADIAL_BLUR, "params": {"centerX": 0.123456, "centerY": 0.654321}})).unwrap();
    let mut panel = Panel::new(app, draw);
    panel.room(egui::vec2(900.0, 800.0));
    panel.app().run("effect.dialog", json!({"effect": RADIAL_BLUR, "index": 0})).unwrap();
    panel.frame();
    let dialog = panel.app().effect_dialogs.effect.as_ref().unwrap().id;
    let original = center(&json_fields(&panel.app(), dialog));
    assert_eq!(original, (json!(0.123456), json!(0.654321)));
    panel.click_role("Horizontal", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("80");
    assert_eq!(json_fields(&panel.app(), dialog)["centerX"], json!(0.8), "typing previews the new center");
    panel.type_text("q");
    panel.key(Key::Tab, Modifiers::NONE);
    assert!(still_open(&panel, dialog));
    assert_eq!(center(&json_fields(&panel.app(), dialog)), original, "the cancel restores the stored center exactly");
    assert_eq!(center(&live(&panel, id, RADIAL_BLUR)), original);
}

#[test]
fn editing_one_radial_blur_center_axis_keeps_the_other_exact() {
    let initial = [0.234567891, 0.123456789];
    for (axis, label, action) in
        [(0, "Horizontal", "unchanged"), (0, "Horizontal", "cancel"), (1, "Vertical", "cancel"), (0, "Horizontal", "apply"), (1, "Vertical", "apply")]
    {
        let mut app = crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let id = NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        app.run("effect.apply", json!({"effect": RADIAL_BLUR, "params": {"amount": 20, "centerX": initial[0], "centerY": initial[1]}})).unwrap();
        let original = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(900.0, 800.0));
        panel.app().run("effect.dialog", json!({"effect": RADIAL_BLUR, "index": 0})).unwrap();
        panel.frame();
        let dialog = panel.app().effect_dialogs.effect.as_ref().unwrap().id;
        assert!(panel.app().dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().unwrap().is_previewing()));
        assert_eq!(center(&json_fields(&panel.app(), dialog)), (json!(initial[0]), json!(initial[1])));
        let mut expected = initial;
        if action != "unchanged" {
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("37.8");
            panel.key(Key::Tab, Modifiers::NONE);
            expected[axis] = 0.378;
            let expected_center = (json!(expected[0]), json!(expected[1]));
            let draft = json_fields(&panel.app(), dialog);
            assert_eq!(draft[["centerX", "centerY"][axis]], json!(expected[axis]), "{label}: the typed percentage reaches the edited axis");
            assert_eq!(center(&draft), expected_center, "{label}: only the edited axis changes");
            assert_eq!(center(&live(&panel, id, RADIAL_BLUR)), expected_center, "{label}: the live preview keeps the other axis exact");
        }
        panel.click(if action == "cancel" { "Cancel" } else { "OK" });
        panel.frame();
        panel.frame();
        assert!(!still_open(&panel, dialog));
        if action == "apply" {
            assert_eq!(center(&live(&panel, id, RADIAL_BLUR)), (json!(expected[0]), json!(expected[1])));
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
            panel.app().run("edit.undo", json!({})).unwrap();
        } else {
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        }
        assert_eq!(panel.app().session.active().unwrap().doc, original);
    }
}

#[test]
fn blur_center_fields_leaving_unreadable_text_restores_the_center_typing_previewed() {
    for (label, key) in [("Horizontal", "centerX"), ("Vertical", "centerY")] {
        let (mut panel, dialog, id) = open(RADIAL_BLUR);
        let original = json_fields(&panel.app(), dialog)[key].clone();
        let shown = panel.value_role(label, Role::SPIN_BUTTON);
        panel.click_role(label, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("80");
        assert_eq!(json_fields(&panel.app(), dialog)[key], json!(0.8), "{label}: typing previews the new center");
        panel.type_text("q");
        panel.key(Key::Tab, Modifiers::NONE);
        assert!(still_open(&panel, dialog), "{label}: Tab leaves the field and the dialog open");
        assert_eq!(panel.value_role(label, Role::SPIN_BUTTON), shown, "{label}: the field shows the center again");
        assert_eq!(json_fields(&panel.app(), dialog)[key], original, "{label}: leaving unreadable text restores the center");
        assert_eq!(live(&panel, id, RADIAL_BLUR)[key], original, "{label}: leaving unreadable text restores the live effect's center");

        panel.click_role(label, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("80");
        panel.key(Key::Tab, Modifiers::NONE);
        assert!(still_open(&panel, dialog));
        assert_eq!(json_fields(&panel.app(), dialog)[key], json!(0.8), "{label}: leaving the field keeps the typed center");
    }
}
