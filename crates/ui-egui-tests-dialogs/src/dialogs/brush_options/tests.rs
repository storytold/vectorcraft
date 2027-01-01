use super::*;
use craft::ui::dialog::{DialogId, HeldOk};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

include!("../../../../ui-egui/src/tests/support/dialogs/brush_options/tests.rs");

#[test]
fn unchanged_normal_brush_approval_keeps_the_document_and_undo_history_exact() {
    use crate::tests::panel_harness::Panel;

    for name in ["6 pt. Flat", "Bristle Round", "Confetti", "Arrow", "Diamonds"] {
        let mut app = app();
        let params = if name == "Arrow" { json!({"width": 100.25}) } else { json!({}) };
        // Establish a saved library before testing a normal approval of an existing brush.
        app.run("brush.options", json!({"name": name, "params": params})).unwrap();
        let brush = app.run("brush.get", json!({"name": name})).unwrap();
        let document = app.session.active().unwrap().doc.clone();
        let revision = app.session.active().unwrap().revision;
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(vec2(1200.0, 1200.0));
        panel.app().run("ui.brushOptions", json!({"name": name})).unwrap();
        panel.frame();
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!is_open(&panel.app()), "the unchanged {name} dialog closes normally");
        assert_eq!(panel.app().run("brush.get", json!({"name": name})).unwrap(), brush);
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.doc, document, "unchanged {name} approval preserves the entire stored library");
        assert_eq!(st.revision, revision);
        assert_eq!(st.history.undo.len(), undo, "unchanged {name} approval adds no Undo step");
    }
}

#[test]
fn brush_automation_approval_skips_noop_but_saves_changed_options_in_one_step() {
    let mut app = app();
    app.run("brush.options", json!({"name": "Arrow", "params": {"width": 100.25}})).unwrap();
    let original = app.session.active().unwrap().doc.clone();
    let revision = app.session.active().unwrap().revision;
    let undo = app.session.active().unwrap().history.undo.len();
    open(&mut app, "Arrow");
    confirm(&mut app).unwrap();
    assert_eq!(app.session.active().unwrap().doc, original);
    assert_eq!(app.session.active().unwrap().revision, revision);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    for name in [" Arrow ", ""] {
        open(&mut app, "Arrow");
        set(&mut app, json!({"name": name}));
        confirm(&mut app).unwrap();
        assert_eq!(app.session.active().unwrap().doc, original, "a command-equivalent name does not rewrite the brush");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }
    open(&mut app, "Arrow");
    set(&mut app, json!({"width": 110.25}));
    confirm(&mut app).unwrap();
    assert_eq!(app.run("brush.get", json!({"name": "Arrow"})).unwrap()["width"], json!(110.25));
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, original);
}

#[test]
fn normal_brush_rename_still_saves_and_a_deleted_brush_still_refuses_approval() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut app = app();
    app.run("brush.options", json!({"name": "Arrow", "params": {}})).unwrap();
    let original = app.session.active().unwrap().doc.clone();
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1200.0, 1200.0));
    panel.app().run("ui.brushOptions", json!({"name": "Arrow"})).unwrap();
    panel.frame();
    panel.click_role("Name", Role::TEXT_INPUT);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("Renamed Arrow");
    panel.key(Key::Tab, Modifiers::NONE);
    panel.click("OK");
    panel.frame();
    panel.frame();
    assert!(!is_open(&panel.app()));
    assert!(panel.app().run("brush.get", json!({"name": "Renamed Arrow"})).is_ok());
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(panel.app().session.active().unwrap().doc, original);

    open(&mut panel.app(), "Arrow");
    panel.app().run("brush.delete", json!({"name": "Arrow"})).unwrap();
    let deleted = panel.app().session.active().unwrap().doc.clone();
    let undo = panel.app().session.active().unwrap().history.undo.len();
    assert!(confirm(&mut panel.app()).unwrap_err().contains("no brush named"));
    assert!(is_open(&panel.app()), "the stale unchanged dialog reports its normal error");
    assert_eq!(panel.app().session.active().unwrap().doc, deleted);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    cancel(&mut panel.app());
}

/// Presses and releases Escape.
fn escape(app: &mut VectorcraftApp) {
    let key = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    frame(app, vec![key(true)]);
    frame(app, vec![key(false)]);
}

#[test]
fn canceled_custom_numbers_and_variation_choices_do_not_reach_the_brush() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    for (brush, key, label, typed, value, pointer) in [
        ("6 pt. Flat", "angle", "Angle:", "30", 30.0, "/angle"),
        ("Bristle Round", "density", "Bristle Density:", "88", 88.0, "/density"),
        ("Confetti", "hueJitter", "Hue Jitter", "30", 30.0, "/hue_jitter"),
        ("Confetti", "saturationJitter", "Saturation Jitter", "30", 30.0, "/saturation_jitter"),
        ("Confetti", "brightnessJitter", "Brightness Jitter", "30", 30.0, "/brightness_jitter"),
    ] {
        let mut app = app();
        app.run("brush.options", json!({"name": brush, "params": {}})).unwrap();
        let original = app.run("brush.get", json!({"name": brush})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, draw_hosted_options);
        panel.room(egui::vec2(1000.0, 1000.0));
        open(&mut panel.app(), brush);
        panel.frame();
        let initial = fields_of(&panel.app()).number(key).unwrap();
        panel.click_role(label, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(typed);
        assert_eq!(fields_of(&panel.app()).number(key), Some(value), "typing previews the {brush} field");
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(!is_open(&panel.app()));
        assert_eq!(panel.app().run("brush.get", json!({"name": brush})).unwrap(), original);
        open(&mut panel.app(), brush);
        panel.frame();
        assert_eq!(fields_of(&panel.app()).number(key), Some(initial));
        if key == "angle" {
            let mode = fields_of(&panel.app()).text("angleMode").unwrap().to_owned();
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Escape, Modifiers::NONE);
            assert_eq!(fields_of(&panel.app()).text("angleMode"), Some(mode.as_str()));
        }
        panel.click("Cancel");
        panel.frame();
        assert!(!is_open(&panel.app()));
        assert_eq!(panel.app().run("brush.get", json!({"name": brush})).unwrap(), original);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

        open(&mut panel.app(), brush);
        panel.frame();
        panel.click_role(label, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(typed);
        panel.key(Key::Tab, Modifiers::NONE);
        panel.click("Cancel");
        assert_eq!(panel.app().run("brush.get", json!({"name": brush})).unwrap(), original);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

        open(&mut panel.app(), brush);
        panel.frame();
        panel.click_role(label, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(typed);
        panel.key(Key::Tab, Modifiers::NONE);
        if key == "angle" {
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Enter, Modifiers::NONE);
            assert_eq!(fields_of(&panel.app()).text("angleMode"), Some("random"));
        }
        panel.click("OK");
        panel.frame();
        let after = panel.app().run("brush.get", json!({"name": brush})).unwrap();
        assert_eq!(after.pointer(pointer).unwrap(), value);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().run("brush.get", json!({"name": brush})).unwrap(), original);
    }
}

#[test]
fn canceled_art_width_drag_restores_the_opening_width() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut app = app();
    app.run("brush.options", json!({"name": "Arrow", "params": {"width": 100.25}})).unwrap();
    let original = app.run("brush.get", json!({"name": "Arrow"})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, draw_hosted_options);
    panel.room(egui::vec2(1000.0, 1000.0));
    open(&mut panel.app(), "Arrow");
    panel.frame();
    let initial = fields_of(&panel.app()).number("width").unwrap();
    assert_eq!(initial, 100.25, "Cancel must preserve a valid fractional stored width");
    let mode = fields_of(&panel.app()).text("widthMode").map(str::to_owned);
    panel.click_role("Width: Mode", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(fields_of(&panel.app()).text("widthMode").map(str::to_owned), mode);
    panel.drag_hold_role("Width", Role::SLIDER, egui::vec2(40.0, 0.0));
    assert_ne!(fields_of(&panel.app()).number("width"), Some(initial), "the held drag previews another width");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!(fields_of(&panel.app()).number("width"), Some(initial));
    panel.click("Cancel");
    panel.frame();
    assert_eq!(panel.app().run("brush.get", json!({"name": "Arrow"})).unwrap(), original);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

    open(&mut panel.app(), "Arrow");
    panel.frame();
    panel.drag_hold_role("Width", Role::SLIDER, egui::vec2(40.0, 0.0));
    panel.release();
    let accepted = fields_of(&panel.app()).number("width").unwrap();
    assert_ne!(accepted, initial);
    panel.click("OK");
    panel.frame();
    assert_eq!(panel.app().run("brush.get", json!({"name": "Arrow"})).unwrap()["width"], accepted);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(panel.app().run("brush.get", json!({"name": "Arrow"})).unwrap(), original);
}

/// Pattern Brush Options' Scale row: a held drag ended with Escape and a mode menu closed with
/// Escape leave the open dialog's fields as they opened, and Cancel leaves the brush as it was; a
/// released drag is kept by OK.
#[test]
fn canceled_pattern_scale_edits_do_not_reach_the_brush() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut app = app();
    app.run("brush.options", json!({"name": "Diamonds", "params": {"scale": 100.25}})).unwrap();
    let original = app.run("brush.get", json!({"name": "Diamonds"})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, draw_hosted_options);
    panel.room(egui::vec2(1000.0, 1000.0));
    open(&mut panel.app(), "Diamonds");
    panel.frame();
    let initial = fields_of(&panel.app()).number("scale").unwrap();
    assert_eq!(initial, 100.25, "Cancel must preserve a valid fractional stored scale");
    let mode = fields_of(&panel.app()).text("scaleMode").map(str::to_owned);
    panel.click_role("Scale: Mode", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(is_open(&panel.app()));
    assert_eq!(fields_of(&panel.app()).text("scaleMode").map(str::to_owned), mode);
    panel.drag_hold_role("Scale", Role::SLIDER, egui::vec2(40.0, 0.0));
    assert_ne!(fields_of(&panel.app()).number("scale"), Some(initial), "the held drag previews another scale");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert!(is_open(&panel.app()));
    assert_eq!(fields_of(&panel.app()).number("scale"), Some(initial), "the canceled drag restores the opening scale");
    panel.click("Cancel");
    panel.frame();
    assert_eq!(panel.app().run("brush.get", json!({"name": "Diamonds"})).unwrap(), original);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

    open(&mut panel.app(), "Diamonds");
    panel.frame();
    panel.drag_hold_role("Scale", Role::SLIDER, egui::vec2(40.0, 0.0));
    panel.release();
    let accepted = fields_of(&panel.app()).number("scale").unwrap();
    assert_ne!(accepted, initial);
    panel.click("OK");
    panel.frame();
    assert_eq!(panel.app().run("brush.get", json!({"name": "Diamonds"})).unwrap()["scale"], accepted);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(panel.app().run("brush.get", json!({"name": "Diamonds"})).unwrap(), original);
}

/// Pressing OK redraws the strokes painted with the brush.
#[test]
fn ok_redraws_the_strokes_painted_with_the_brush() {
    let mut app = app();
    let (id, before) = brushed(&mut app, "Diamonds");
    open(&mut app, "Diamonds");
    set(&mut app, json!({"scale": 200}));
    confirm(&mut app).unwrap();
    assert!((drawn_height(&app, id) / before - 2.0).abs() < 1e-6, "tiles twice the size");
    // The art's width at 200 % half way: a stroke drawn without pressure is between the two widths.
    let (id, before) = brushed(&mut app, "Tapered Stroke");
    open(&mut app, "Tapered Stroke");
    set(&mut app, json!({"widthMode": "pressure", "widthMax": 300}));
    confirm(&mut app).unwrap();
    let after = drawn_height(&app, id);
    assert!((after - 2.0 * before).abs() < 0.01 * before, "200 % half way: {before} then {after}");
    open(&mut app, "Tapered Stroke");
    set(&mut app, json!({"widthMode": "fixed"}));
    confirm(&mut app).unwrap();
    assert!((drawn_height(&app, id) - before).abs() < 1e-6);
}

/// The names screen readers read in the open dialogs, from the access tree of an app frame drawn
/// once the dialog has settled.
fn access_names(app: &mut VectorcraftApp) -> Vec<String> {
    crate::dialogs::tests::settle(app);
    let out = crate::dialogs::tests::frame(app, vec![]);
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    nodes.iter().filter_map(|(_, node)| node.label()).map(str::to_string).collect()
}

/// Pattern Brush Options' Scale menu: Pressure, Tilt, Bearing, Rotation and Stylus Wheel each take
/// a second scale, a stroke drawn without the pen's input is half way between the two, and the
/// dialog shows the mode set when it opens again; Fixed drops the second scale.
#[test]
fn pattern_options_scale_follows_the_pen() {
    let mut app = app();
    let (id, before) = brushed(&mut app, "Diamonds");
    open(&mut app, "Diamonds");
    let f = fields_of(&app);
    assert_eq!((f.text("scaleMode"), f.number("scaleMax")), (Some("fixed"), Some(100.0)));
    // Screen readers name the second scale and the menu after the Scale row.
    let names = access_names(&mut app);
    for name in ["Scale: Maximum", "Scale: Mode"] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
    cancel(&mut app);
    for mode in ["pressure", "tilt", "bearing", "rotation", "stylusWheel"] {
        open(&mut app, "Diamonds");
        set(&mut app, json!({"scaleMode": mode, "scaleMax": 300}));
        confirm(&mut app).unwrap_or_else(|error| panic!("{mode}: {error}"));
        let def = app.run("brush.get", json!({"name": "Diamonds"})).unwrap();
        assert_eq!((&def["scale"], &def["scale_mode"], &def["scale_max"]), (&json!(100.0), &json!(mode), &json!(300.0)), "{mode}");
        // A stroke drawn without the pen's input is half way: 200 %.
        let after = drawn_height(&app, id);
        assert!((after - 2.0 * before).abs() < 0.01 * before, "{mode}: {before} then {after}");
        open(&mut app, "Diamonds");
        let f = fields_of(&app);
        assert_eq!((f.text("scaleMode"), f.number("scaleMax")), (Some(mode), Some(300.0)), "{mode}");
        cancel(&mut app);
    }
    // A second scale past the range is refused, and its end is not.
    open(&mut app, "Diamonds");
    set(&mut app, json!({"scaleMode": "pressure", "scaleMax": 10000}));
    let reply = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "scaleMax", "value": 1e9}));
    assert_eq!(reply["ok"], false, "{reply}");
    confirm(&mut app).unwrap();
    assert_eq!(app.run("brush.get", json!({"name": "Diamonds"})).unwrap()["scale_max"], json!(10000.0));
    // Fixed drops the second scale, and the stroke draws as it did.
    open(&mut app, "Diamonds");
    set(&mut app, json!({"scaleMode": "fixed"}));
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name": "Diamonds"})).unwrap();
    assert!(def.get("scale_mode").is_none() && def.get("scale_max").is_none(), "{def}");
    assert!((drawn_height(&app, id) - before).abs() < 1e-6);
}

/// Art Brush Options names its second width and its menu after the Width row.
#[test]
fn art_options_name_the_second_width_and_its_menu() {
    let mut app = app();
    open(&mut app, "Tapered Stroke");
    let names = access_names(&mut app);
    for name in ["Width: Maximum", "Width: Mode"] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
}

/// Art Brush Options draws each Direction segment as an arrow icon named by its tooltip, so the
/// accessibility tree reads the direction instead of an arrow glyph.
#[test]
fn art_brush_direction_segments_are_named_by_their_tooltips() {
    let mut app = app();
    open(&mut app, "Arrow");
    crate::dialogs::tests::settle(&mut app);
    let out = crate::dialogs::tests::frame(&mut app, vec![]);
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    // Segmented gives each segment the radio button role.
    let segments: Vec<&str> =
        nodes.iter().filter(|(_, node)| node.role() == egui::accesskit::Role::RadioButton).filter_map(|(_, node)| node.label()).collect();
    for tip in ["Left to Right", "Right to Left", "Top to Bottom", "Bottom to Top"] {
        assert!(segments.contains(&tip), "no segment is named {tip} in {segments:?}");
    }
    for glyph in ["→", "←", "↓", "↑"] {
        assert!(!segments.contains(&glyph), "a segment is named {glyph}");
    }
}

#[test]
fn a_taken_name_keeps_the_dialog_open() {
    let mut app = app();
    open(&mut app, "6 pt. Flat");
    set(&mut app, json!({"name": "3 pt. Round"}));
    assert!(confirm(&mut app).is_err());
    assert!(is_open(&app));
}

#[test]
fn bristle_options_and_an_unknown_brush() {
    let mut app = app();
    open(&mut app, "Bristle Round");
    set(&mut app, json!({"shape": "flatFan", "density": 1, "length": 120}));
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name": "Bristle Round"})).unwrap();
    assert_eq!((def["shape"].clone(), def["density"].clone(), def["length"].clone()), (json!("flatFan"), json!(1.0), json!(120.0)));
    // No such brush: an error, nothing opens.
    assert!(app.run("ui.brushOptions", json!({"name": "Nope"})).is_err());
    assert!(!is_open(&app));
}

/// With another drawing in front, the Key Color swatches keep the names and colors that the profile of the drawing the
/// dialog opened on gives them.
#[test]
fn key_color_swatches_show_through_their_own_drawings_profile() {
    use crate::tests::panel_harness::{Panel, behind_an_srgb_drawing, previews_of};
    use vectorcraft_color::{Color, cms};

    if !crate::testing::in_own_process("dialogs::brush_options::tests::key_color_swatches_show_through_their_own_drawings_profile") {
        return;
    }
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#2a7b9d"})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let shape = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 70, "height": 20})).unwrap()["id"].clone();
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    app.run("brush.new", json!({"name": "Wide blue", "type": "art", "ids": [shape]})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1200.0, 1200.0));
    open(&mut panel.app(), "Wide blue");
    set(&mut panel.app(), json!({"colorization": "hueShift"}));
    let [own, front] = behind_an_srgb_drawing(&mut panel.app(), Color::from_hex("#2a7b9d").unwrap());
    panel.frame();
    panel.frame();
    assert!(panel.shows(&own.to_hex()), "the swatch is named by the color it shows");
    assert_eq!([own, front].map(|color| previews_of(&mut panel, color)), [1, 0]);
}

/// The Key Color eyedropper samples the drawing the dialog opened on: it does not start while another one is in front.
#[test]
fn key_color_pick_cannot_start_on_another_drawing() {
    let mut app = app();
    open(&mut app, "Confetti");
    frame(&mut app, vec![]);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let tool = app.session.tool_id().to_string();
    set(&mut app, json!({"colorization": "hueShift", "keyColorPick": true}));
    assert_eq!(fields_of(&app).bool("keyColorPick"), Some(true));
    for _ in 0..2 {
        frame(&mut app, vec![]);
        assert_eq!(app.session.tool_id(), tool);
        assert!(app.ui.brush_key_color_pick.is_none());
        assert_eq!(fields_of(&app).bool("keyColorPick"), None);
    }
    assert_eq!(app.ui.status, "Return to the original drawing to edit its brush");
}

/// A paint pick armed during the Key Color pick replaces it: the row's pick ends, and the Eyedropper waits for the
/// paint's click.
#[test]
fn a_paint_pick_replaces_the_key_color_pick() {
    let mut app = app();
    open(&mut app, "Confetti");
    set(&mut app, json!({"colorization": "hueShift", "keyColorPick": true}));
    frame(&mut app, vec![]);
    assert!(app.ui.brush_key_color_pick.is_some());
    app.run("tool.setOption", json!({"tool": "eyedropper", "values": {"paint": "selection"}})).unwrap();
    frame(&mut app, vec![]);
    assert!(app.ui.brush_key_color_pick.is_none());
    assert_eq!(fields_of(&app).bool("keyColorPick"), None);
    assert_eq!(app.session.tool_id(), "eyedropper");
    assert_eq!(app.session.tool_options(), json!({"stop": null, "paint": "selection", "brushKeyColor": false}));
}

/// #8024: the first Escape ends the Key Color pick and returns to the tool that armed it, leaving
/// Brush Options open with its Key Color. The dialog half (Escape ends a sampling row before it
/// cancels the dialog) is the framework's; this is the app half.
#[test]
fn escape_ends_the_key_color_pick_and_leaves_brush_options_open() {
    let mut app = app();
    app.select_tool("paintbrush");
    open(&mut app, "Confetti");
    set(&mut app, json!({"colorization": "hueShift", "keyColorPick": true}));
    let before = fields_of(&app).get("keyColor").cloned();
    frame(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), "eyedropper");
    assert!(app.ui.brush_key_color_pick.is_some());
    escape(&mut app);
    frame(&mut app, vec![]);
    assert!(is_open(&app), "Brush Options stays open");
    assert_eq!(fields_of(&app).get("keyColor").cloned(), before, "the Key Color stays");
    assert_eq!(app.session.tool_id(), "paintbrush");
    assert!(app.ui.brush_key_color_pick.is_none());
    assert_ne!(fields_of(&app).bool("keyColorPick"), Some(true));
}

/// Whether the pictures the next frames upload hold each of the two `colors`.
fn uploads_hold(panel: &mut crate::tests::panel_harness::Panel, colors: [[u8; 4]; 2]) -> [bool; 2] {
    let uploads: Vec<_> = (0..3).flat_map(|_| panel.paint_at(1.0).1).collect();
    colors.map(|[r, g, b, _]| {
        uploads.iter().any(|(_, delta)| {
            let egui::ImageData::Color(image) = &delta.image;
            image
                .pixels
                .iter()
                .any(|pixel| pixel.a() == 255 && pixel.r().abs_diff(r) <= 2 && pixel.g().abs_diff(g) <= 2 && pixel.b().abs_diff(b) <= 2)
        })
    })
}

/// The stroke preview is drawn again in the colors of the profile its drawing is assigned while the dialog is open.
#[test]
fn the_stroke_preview_follows_its_own_drawings_profile() {
    use crate::tests::panel_harness::Panel;
    use vectorcraft_color::{Color, cms};

    if !crate::testing::in_own_process("dialogs::brush_options::tests::the_stroke_preview_follows_its_own_drawings_profile") {
        return;
    }
    let mut app = app();
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    app.run("paint.setFill", json!({"color": "#2a7b9d"})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 70, "height": 20})).unwrap()["id"].clone();
    // A new art brush tints its art with the stroke's color, black in the preview: None keeps the art's own color.
    app.run("brush.new", json!({"name": "Wide blue", "type": "art", "ids": [id], "params": {"colorization": {"method": "none"}}})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1200.0, 1200.0));
    open(&mut panel.app(), "Wide blue");
    // The art holds these numbers of whichever space the drawing has.
    let art = Color::from_hex("#2a7b9d").unwrap();
    let shown_in = |profile: &str| {
        let profiles = cms::for_document(Some(profile), None);
        cms::with_active(profiles, || art.to_rgba8(1.0))
    };
    let colors = [cms::DISPLAY_P3, cms::SRGB].map(shown_in);
    assert_ne!(colors[0], colors[1], "the two profiles show the art differently");
    assert_eq!(uploads_hold(&mut panel, colors), [true, false], "drawn in Display P3");
    panel.app().run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
    assert_eq!(uploads_hold(&mut panel, colors), [false, true], "drawn again in sRGB");
}

/// The pictures of a Pattern brush's tiles keep the colors of the drawing the dialog opened on while another one is in
/// front, and are drawn again when that drawing's profile changes.
#[test]
fn pattern_tiles_follow_their_own_drawings_profile() {
    use crate::tests::panel_harness::{Panel, behind_an_srgb_drawing};
    use vectorcraft_color::{Color, cms};

    if !crate::testing::in_own_process("dialogs::brush_options::tests::pattern_tiles_follow_their_own_drawings_profile") {
        return;
    }
    const FILL: &str = "#2a7b9d";

    fn pattern_panel() -> Panel {
        let mut app = app();
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        app.run("paint.setFill", json!({"color": FILL})).unwrap();
        app.run("paint.setStroke", json!({"none": true})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 30})).unwrap()["id"].as_u64().unwrap();
        let side = serde_json::to_value(app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap()).unwrap();
        app.run("brush.new", json!({"type": "pattern", "name": "Blue Tiles", "params": {"side": side}})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(vec2(1200.0, 1200.0));
        open(&mut panel.app(), "Blue Tiles");
        panel
    }

    let stored = Color::from_hex(FILL).unwrap();
    let mut panel = pattern_panel();
    let colors = behind_an_srgb_drawing(&mut panel.app(), stored).map(|color| color.to_rgba8(1.0));
    assert_eq!(uploads_hold(&mut panel, colors), [true, false], "first drawn behind another drawing");

    let mut panel = pattern_panel();
    assert_eq!(uploads_hold(&mut panel, colors), [true, false], "drawn in Display P3");
    panel.app().run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
    assert!(uploads_hold(&mut panel, colors)[1], "assigning sRGB draws the side tile again");
}

#[test]
fn pattern_options_borrowed_swatch_corner_keeps_its_frame() {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_doc::{Node, PatternDef};

    let mut app = app();
    app.session
        .edit("Pattern", |doc, _| {
            let art =
                Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)), vectorcraft_doc::Appearance::default_art());
            doc.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 4.0), ..PatternDef::new("Corner", vec![Arc::new(art)]) });
            Ok(())
        })
        .unwrap();
    let side = app.run("brush.get", json!({"name":"Diamonds"})).unwrap()["side"].clone();
    app.run("brush.new", json!({"type":"pattern", "name":"Borrow", "params":{"side":side}})).unwrap();
    app.run("brush.options", json!({"name":"Borrow", "params":{"outer_corner_tile":{"pattern":"Corner"}}})).unwrap();
    let before = app.run("brush.get", json!({"name":"Borrow"})).unwrap();
    open(&mut app, "Borrow");
    set(&mut app, json!({"outerCornerTile":"none"}));
    confirm(&mut app).unwrap();
    let after = app.run("brush.get", json!({"name":"Borrow"})).unwrap();
    assert_eq!(after["inner_corner"], before["outer_corner"]);
    assert_eq!(after["inner_corner_frame"], before["outer_corner_frame"]);
    assert_eq!(after["outer_source"], json!("none"));
}

/// Options of Selected Object for a pattern brush sets one path's Scale mode and second scale; the
/// brush and the other path keep theirs.
#[test]
fn options_of_selected_object_set_one_paths_pattern_scale_mode() {
    let mut app = app();
    let a = brushed_line(&mut app, 50.0, "Diamonds");
    let b = brushed_line(&mut app, 100.0, "Diamonds");
    select(&mut app, &[a]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    set(&mut app, json!({"scaleMode": "tilt", "scaleMax": 250}));
    confirm(&mut app).unwrap();
    assert_eq!(own_options(&app, a), json!({"scale_mode": "tilt", "scale_max": 250.0}));
    assert_eq!(own_options(&app, b), json!({}));
    let def = app.run("brush.get", json!({"name": "Diamonds"})).unwrap();
    assert!(def.get("scale_mode").is_none(), "{def}");
    // Opened again, it shows the path's own mode and second scale.
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    let f = fields_of(&app);
    assert_eq!((f.text("scaleMode"), f.number("scaleMax")), (Some("tilt"), Some(250.0)));
    cancel(&mut app);
    // With paths of different scales selected, choosing a mode alone leaves each path's scale and
    // second scale its own: the first path's scale is not given to the second path as its second
    // scale.
    app.run("brush.objectOptions", json!({"ids": [a], "params": {"scale": 50, "scale_mode": null, "scale_max": null}})).unwrap();
    app.run("brush.objectOptions", json!({"ids": [b], "params": {"scale": 80}})).unwrap();
    select(&mut app, &[a, b]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    set(&mut app, json!({"scaleMode": "pressure"}));
    confirm(&mut app).unwrap();
    assert_eq!(own_options(&app, a), json!({"scale": 50.0, "scale_mode": "pressure"}));
    assert_eq!(own_options(&app, b), json!({"scale": 80.0, "scale_mode": "pressure"}));
    // A changed Scale alone keeps each path's own second scale: its old scale.
    select(&mut app, &[a, b]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    set(&mut app, json!({"scale": 60}));
    confirm(&mut app).unwrap();
    assert_eq!(own_options(&app, a), json!({"scale": 60.0, "scale_mode": "pressure", "scale_max": 50.0}));
    assert_eq!(own_options(&app, b), json!({"scale": 60.0, "scale_mode": "pressure", "scale_max": 80.0}));
}

/// Options of Selected Object shows a scatter path's hue, saturation and brightness jitter, and OK
/// sets them on that path only.
#[test]
fn options_of_selected_object_set_one_paths_scatter_jitter() {
    let mut app = app();
    let a = brushed_line(&mut app, 50.0, "Confetti");
    let b = brushed_line(&mut app, 100.0, "Confetti");
    select(&mut app, &[a]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    set(&mut app, json!({"hueJitter": 45, "saturationJitter": 30, "brightnessJitter": 20}));
    confirm(&mut app).unwrap();
    assert_eq!(own_options(&app, a), json!({"hue_jitter": 45.0, "saturation_jitter": 30.0, "brightness_jitter": 20.0}));
    assert_eq!(own_options(&app, b), json!({}));
    let brush = app.run("brush.get", json!({"name": "Confetti"})).unwrap();
    assert_eq!(
        (brush["hue_jitter"].clone(), brush["saturation_jitter"].clone(), brush["brightness_jitter"].clone()),
        (json!(0.0), json!(0.0), json!(0.0)),
        "the brush keeps its own"
    );
    // Opened again, it shows the path's own values.
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    assert_eq!(fields_of(&app).number("saturationJitter"), Some(30.0));
    assert_eq!(fields_of(&app).number("hueJitter"), Some(45.0));
    assert_eq!(fields_of(&app).number("brightnessJitter"), Some(20.0));
}

#[test]
fn options_of_selected_object_change_only_the_values_edited_on_each_path() {
    let mut app = app();
    let a = brushed_line(&mut app, 50.0, "Confetti");
    let b = brushed_line(&mut app, 100.0, "Confetti");
    app.run("brush.objectOptions", json!({"ids": [a], "params": {"size": [50, 80]}})).unwrap();
    app.run("brush.objectOptions", json!({"ids": [b], "params": {"size": [60, 120]}})).unwrap();
    select(&mut app, &[a, b]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    // The dialog shows the first path's values; only the smallest size is edited.
    assert_eq!(fields_of(&app).number("sizeMax"), Some(80.0));
    set(&mut app, json!({"sizeMin": 40}));
    confirm(&mut app).unwrap();
    assert_eq!(own_options(&app, a)["size"], json!([40.0, 80.0]));
    assert_eq!(own_options(&app, b)["size"], json!([40.0, 120.0]), "the second path keeps its own largest size");
}

/// The modes the first stroke of path `id` draws its brush `brush` with.
fn drawn_modes(app: &VectorcraftApp, id: u64, brush: &str) -> Vec<Variation> {
    let lib = vectorcraft_brush::library(&app.session.active().unwrap().doc);
    let b = lib.iter().find(|b| b.name == brush).unwrap();
    let own = own_options(app, id);
    match b.with_stroke_options(own.as_object().unwrap()).unwrap().kind {
        BrushKind::Calligraphic(c) => c.modes().to_vec(),
        BrushKind::Scatter(s) => s.modes().to_vec(),
        _ => vec![],
    }
}

#[test]
fn options_of_selected_object_keep_the_modes_they_show_when_a_value_changes() {
    let mut app = app();
    // Confetti's size varies at random from 60% to 140%; a size of 60% to 60% leaves the mode the
    // dialog shows.
    let s = brushed_line(&mut app, 50.0, "Confetti");
    select(&mut app, &[s]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    assert_eq!(fields_of(&app).text("sizeMode"), Some("random"));
    set(&mut app, json!({"sizeMax": 60}));
    confirm(&mut app).unwrap();
    assert_eq!(own_options(&app, s)["size"], json!([60.0, 60.0]));
    assert_eq!(drawn_modes(&app, s, "Confetti")[0], Variation::Random);
    // 6 pt. Flat's angle is Fixed; a variation set without a mode keeps it Fixed.
    let c = brushed_line(&mut app, 100.0, "6 pt. Flat");
    select(&mut app, &[c]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    assert_eq!(fields_of(&app).text("angleMode"), Some("fixed"));
    set(&mut app, json!({"angleVariation": 30}));
    confirm(&mut app).unwrap();
    assert_eq!(drawn_modes(&app, c, "6 pt. Flat")[0], Variation::Fixed);
}

#[test]
fn options_of_selected_object_change_nothing_after_another_document_became_active() {
    let mut app = app();
    let a = brushed_line(&mut app, 50.0, "Arrow");
    select(&mut app, &[a]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    set(&mut app, json!({"width": 50}));
    // A second document with a brushed path of the same id becomes the active one.
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    let other = brushed_line(&mut app, 50.0, "Arrow");
    assert_eq!(other, a);
    // OK closes the dialog as Cancel does.
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(own_options(&app, other), json!({}), "the second document's path keeps the brush's settings");
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(own_options(&app, a), json!({}), "the first document's path keeps the brush's settings");
}

/// A Calligraphic brush's Size on Pressure with a Variation of 0 says under its Variation field that the size does
/// not change, until a Variation above 0 is set; values on Fixed say nothing.
#[test]
fn a_calligraphic_pressure_value_with_no_variation_says_it_does_not_change() {
    use crate::tests::panel_harness::Panel;
    let help = "At a Variation of 0, the value does not change.";
    let mut app = app();
    let params = json!({"variation": [0, 0, 0], "modes": ["fixed", "fixed", "pressure"]});
    app.run("brush.options", json!({"name": "6 pt. Flat", "params": params})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1200.0, 1200.0));
    open(&mut panel.app(), "6 pt. Flat");
    panel.frame();
    assert_eq!(panel.painted(help).len(), 1, "only the Size row is on Pressure");
    set(&mut panel.app(), json!({"sizeVariation": 2}));
    panel.frame();
    assert!(panel.painted(help).is_empty(), "a Variation above 0 takes the line away");
}
