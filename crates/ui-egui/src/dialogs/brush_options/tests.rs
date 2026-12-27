use super::*;
use craft::ui::dialog::{DialogId, HeldOk};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog};
use vectorcraft_engine::Session;

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app
}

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

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx.clone().expect("the test app has a context")
}

/// Whether Brush Options is open.
fn is_open(app: &VectorcraftApp) -> bool {
    app.ui.brush_options.is_some()
}

fn open_id(app: &VectorcraftApp) -> DialogId {
    app.ui.brush_options.expect("Brush Options is open")
}

/// Opens Brush Options of brush `name`.
fn open(app: &mut VectorcraftApp, name: &str) {
    app.run("ui.brushOptions", json!({ "name": name })).unwrap();
    assert!(is_open(app), "{name}");
}

/// The values of the open Brush Options dialog.
fn fields_of(app: &VectorcraftApp) -> DialogFields {
    let id = open_id(app);
    let dialogs = app.dialogs().expect("a window");
    dialogs.with(|host| host.get_by_id::<HostedParamDialog>(id).map(|dialog| dialog.fields().clone())).expect("the dialog is open")
}

/// Sets fields of the open dialog as automation does.
fn set(app: &mut VectorcraftApp, fields: Value) {
    let (id, ctx) = (open_id(app), ctx(app));
    let dialogs = app.dialogs().expect("a window");
    for (key, value) in fields.as_object().unwrap() {
        dialogs.with(|host| host.set_json_field(&ctx, id, key, value.clone())).unwrap_or_else(|error| panic!("{key}: {error}"));
    }
}

/// Presses OK: the held OK is answered by the app's pump, which then lets the dialog close. An error
/// is the reason the dialog stays open.
fn confirm(app: &mut VectorcraftApp) -> Result<(), String> {
    let (id, ctx) = (open_id(app), ctx(app));
    let dialogs = app.dialogs().expect("a window");
    for _ in 0..2 {
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        super::super::host::pump(app, &ctx);
    }
    match dialogs.with(|host| host.held_state(id)) {
        Some(HeldOk::Refused(reason)) => Err(reason.as_str().to_string()),
        _ if is_open(app) => Err("the dialog is still open".into()),
        _ => Ok(()),
    }
}

/// Cancels the open dialog.
fn cancel(app: &mut VectorcraftApp) {
    let (id, ctx) = (open_id(app), ctx(app));
    app.dialogs().expect("a window").with(|host| host.cancel_by_id(&ctx, id));
    super::super::host::pump(app, &ctx);
}

/// Runs one 1200 × 900 frame with `events`: the dialogs draw, then the app's pump runs.
fn frame(app: &mut VectorcraftApp, events: Vec<egui::Event>) {
    use egui::{Pos2, Rect};
    let ctx = ctx(app);
    let dialogs = app.dialogs().expect("a window");
    let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 900.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| {
        dialogs.with(|host| host.run(ui));
        super::super::host::pump(app, ui.ctx());
    });
    out.textures_delta.clear();
}

/// Presses and releases Escape.
fn escape(app: &mut VectorcraftApp) {
    let key = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    frame(app, vec![key(true)]);
    frame(app, vec![key(false)]);
}

fn draw_hosted_options(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.run(ui));
    }
    super::super::host::pump(app, ui.ctx());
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

/// Bristle Brush Options' sliders: a held drag ended with Escape leaves the open dialog's field as it
/// opened, and OK then leaves the brush as it was; a released drag is kept by OK.
#[test]
fn canceled_bristle_slider_drags_do_not_reach_the_brush() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    for (key, label, _) in BRISTLE {
        let mut app = app();
        let params = json!({"length": 150.0, "density": 50.0, "thickness": 50.0, "opacity": 50.0, "stiffness": 50.0});
        app.run("brush.options", json!({"name": "Bristle Round", "params": params})).unwrap();
        let original = app.run("brush.get", json!({"name": "Bristle Round"})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, draw_hosted_options);
        panel.room(egui::vec2(1000.0, 1000.0));
        open(&mut panel.app(), "Bristle Round");
        panel.frame();
        let initial = fields_of(&panel.app()).number(key).unwrap();
        panel.drag_hold_role(label, Role::SLIDER, egui::vec2(40.0, 0.0));
        assert_ne!(fields_of(&panel.app()).number(key), Some(initial), "the held drag previews another {key}");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.release();
        assert!(is_open(&panel.app()));
        assert_eq!(fields_of(&panel.app()).number(key), Some(initial), "the canceled drag restores the opening {key}");
        panel.click("OK");
        panel.frame();
        assert!(!is_open(&panel.app()));
        assert_eq!(panel.app().run("brush.get", json!({"name": "Bristle Round"})).unwrap(), original, "OK after a canceled {key} drag");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

        open(&mut panel.app(), "Bristle Round");
        panel.frame();
        panel.drag_hold_role(label, Role::SLIDER, egui::vec2(40.0, 0.0));
        panel.release();
        let accepted = fields_of(&panel.app()).number(key).unwrap();
        assert_ne!(accepted, initial);
        panel.click("OK");
        panel.frame();
        assert_eq!(panel.app().run("brush.get", json!({"name": "Bristle Round"})).unwrap()[key], accepted);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().run("brush.get", json!({"name": "Bristle Round"})).unwrap(), original);
    }
}

/// What a step of the table expects at a JSON pointer of the saved brush.
enum Expect {
    Is(Value),
    Object,
    Absent,
}

use Expect::{Absent, Is, Object};

/// One table step: the values set on the open dialog in order, and what the brush holds after OK.
type Step = (Vec<Value>, Vec<(&'static str, Expect)>);

/// Opens `brush` once for each step, sets the step's fields, presses OK and checks the saved brush.
fn run_steps(app: &mut VectorcraftApp, brush: &str, steps: Vec<Step>) {
    for (sets, expect) in steps {
        open(app, brush);
        for fields in sets {
            set(app, fields);
        }
        confirm(app).unwrap_or_else(|error| panic!("{brush}: {error}"));
        let def = app.run("brush.get", json!({ "name": brush })).unwrap();
        for (pointer, want) in expect {
            let got = def.pointer(pointer);
            match want {
                Is(want) => assert_eq!(got, Some(&want), "{brush} {pointer}: {def}"),
                Object => assert!(got.is_some_and(Value::is_object), "{brush} {pointer}: {def}"),
                Absent => assert!(got.is_none_or(Value::is_null), "{brush} {pointer}: {def}"),
            }
        }
    }
}

/// The table "dialog fields to `brush.options` params": each brush type's fields, set on the open
/// dialog, become the brush's values at OK. Out-of-range values are kept within their ranges, Fixed
/// takes the first value and the art's second width goes with Fixed.
#[test]
fn dialog_fields_become_brush_options_params() {
    let mut app = app();
    let modes = |a: &str, b: &str, c: &str| Is(json!([a, b, c]));
    run_steps(
        &mut app,
        "6 pt. Flat",
        vec![
            (
                vec![json!({"angleMode": "random", "angleVariation": 500, "roundness": 140, "sizeMode": "pressure", "sizeVariation": 4})],
                vec![
                    ("/modes", modes("random", "fixed", "pressure")),
                    ("/variation", Is(json!([180.0, 0.0, 4.0]))),
                    ("/roundness", Is(json!(100.0))),
                ],
            ),
            // #764: Tilt, Bearing and Rotation.
            (
                vec![json!({"angleMode": "bearing", "roundnessMode": "tilt", "sizeMode": "rotation"})],
                vec![("/modes", modes("bearing", "tilt", "rotation"))],
            ),
        ],
    );
    run_steps(
        &mut app,
        "Confetti",
        vec![
            (
                vec![json!({"sizeMode": "fixed", "sizeMin": 5000, "spacingMode": "pressure", "scatterMode": "random", "rotationMode": "random",
                    "rotationMin": -400, "rotationRelativeTo": "path", "colorization": "hueShift", "hueJitter": 400, "saturationJitter": 400,
                    "brightnessJitter": 400})],
                vec![
                    ("/size", Is(json!([5000.0, 140.0]))),
                    ("/rotation/0", Is(json!(-180.0))),
                    ("/modes", Is(json!(["fixed", "pressure", "random", "random"]))),
                    ("/rotation_relative_to_path", Is(json!(true))),
                    ("/hue_jitter", Is(json!(180.0))),
                    ("/saturation_jitter", Is(json!(100.0))),
                    ("/brightness_jitter", Is(json!(100.0))),
                    ("/colorization/method", Is(json!("hueShift"))),
                    ("/colorization/key", Object),
                ],
            ),
            (
                vec![json!({"sizeMode": "tilt", "spacingMode": "bearing", "scatterMode": "rotation", "rotationMode": "bearing"})],
                vec![("/modes", Is(json!(["tilt", "bearing", "rotation", "bearing"])))],
            ),
        ],
    );
    run_steps(
        &mut app,
        "Arrow",
        vec![
            (
                vec![
                    json!({"width": 250, "guideStart": 10, "guideEnd": 140, "direction": "bottomToTop", "flipAcross": true, "colorization": "none"}),
                ],
                vec![
                    ("/width", Is(json!(250.0))),
                    ("/scale", Is(json!({"mode": "betweenGuides", "start": 0.1, "end": 1.0}))),
                    ("/direction", Is(json!("bottomToTop"))),
                    ("/flip_across", Is(json!(true))),
                    ("/flip_along", Is(json!(false))),
                    ("/colorization", Is(json!({"method": "none"}))),
                ],
            ),
            // Stretch to Fit drops the guides.
            (vec![json!({"scaleMode": "stretch"})], vec![("/scale", Is(json!({"mode": "stretch"})))]),
        ],
    );
    let pen = |mode: &str| -> Step {
        (
            vec![json!({"widthMode": mode, "widthMax": 300})],
            vec![("/width", Is(json!(100.0))), ("/width_mode", Is(json!(mode))), ("/width_max", Is(json!(300.0)))],
        )
    };
    run_steps(
        &mut app,
        "Tapered Stroke",
        vec![
            pen("pressure"),
            pen("tilt"),
            pen("bearing"),
            pen("rotation"),
            (vec![json!({"widthMode": "fixed"})], vec![("/width_mode", Absent), ("/width_max", Absent)]),
        ],
    );
    run_steps(
        &mut app,
        "Diamonds",
        vec![
            (
                vec![json!({"scale": 200, "spacing": 30, "fit": "approximate", "flipAlong": true})],
                vec![
                    ("/scale", Is(json!(200.0))),
                    ("/spacing", Is(json!(30.0))),
                    ("/fit", Is(json!("approximate"))),
                    ("/flip_along", Is(json!(true))),
                ],
            ),
            (
                vec![json!({"outerCornerTile": "autoBetween", "innerCornerTile": "autoOverlap"})],
                vec![("/outer_source", Is(json!("autoBetween"))), ("/inner_source", Is(json!("autoOverlap")))],
            ),
        ],
    );
    // Chain has corner art: Original keeps it, None and an automatic tile replace it, one corner at a time.
    run_steps(
        &mut app,
        "Chain",
        vec![
            (
                vec![json!({"outerCornerTile": "autoBetween"}), json!({"outerCornerTile": "original"})],
                vec![("/outer_corner", Object), ("/inner_corner", Object), ("/outer_source", Absent)],
            ),
            (
                vec![json!({"innerCornerTile": "none"})],
                vec![("/outer_corner", Object), ("/inner_corner", Absent), ("/inner_source", Is(json!("none")))],
            ),
            (
                vec![json!({"outerCornerTile": "autoSliced"})],
                vec![
                    ("/outer_corner", Absent),
                    ("/inner_corner", Absent),
                    ("/outer_source", Is(json!("autoSliced"))),
                    ("/inner_source", Is(json!("none"))),
                ],
            ),
        ],
    );
    // Opened again, the tiles show what the brush has: the corners the saved sources chose.
    open(&mut app, "Chain");
    let f = fields_of(&app);
    let shown = |key| brush_art_options::tile_choice(&f, key);
    assert_eq!((shown("outerCornerTile"), shown("innerCornerTile")), ("autoSliced".into(), "none".into()));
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
    // A second scale past the range is kept within it.
    open(&mut app, "Diamonds");
    set(&mut app, json!({"scaleMode": "pressure", "scaleMax": 1e9}));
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
    set(&mut app, json!({"shape": "flatFan", "density": 0, "length": 120}));
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name": "Bristle Round"})).unwrap();
    assert_eq!((def["shape"].clone(), def["density"].clone(), def["length"].clone()), (json!("flatFan"), json!(1.0), json!(120.0)));
    // No such brush: an error, nothing opens.
    assert!(app.run("ui.brushOptions", json!({"name": "Nope"})).is_err());
    assert!(!is_open(&app));
}

/// A path painted with brush `name`, and the height of the art its stroke draws.
fn brushed(app: &mut VectorcraftApp, name: &str) -> (vectorcraft_doc::NodeId, f64) {
    let id = app.run("shape.line", json!({"x1": 20, "y1": 100, "x2": 280, "y2": 100})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    app.run("brush.apply", json!({ "name": name, "ids": [id.0] })).unwrap();
    (id, drawn_height(app, id))
}

fn drawn_height(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> f64 {
    let st = app.session.active().unwrap();
    let pieces = vectorcraft_brush::node_pieces(&st.doc, st.doc.node(id).unwrap()).unwrap();
    vectorcraft_brush::pieces_bounds(&pieces).unwrap().height()
}

#[test]
fn brush_key_color_eyedropper_updates_the_open_dialog() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap();
    open(&mut app, "Confetti");
    set(&mut app, json!({"colorization": "hueShift", "keyColorPick": true}));
    let back = app.session.tool_id().to_string();
    // The row arms its dropper and the pump arms the Eyedropper tool.
    frame(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), "eyedropper");
    let view = app.view_info();
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Down, 80.0, 70.0), view);
    frame(&mut app, vec![]);
    assert_eq!(preview_key_color(&fields_of(&app)).to_hex(), "#336699");
    assert_eq!(app.session.tool_id(), back);
    assert!(app.ui.brush_key_color_pick.is_none());
    assert_ne!(fields_of(&app).bool("keyColorPick"), Some(true), "the pick is over");
}

#[test]
fn the_key_color_eyedropper_samples_the_original_art_in_the_brush_preview() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.run("paint.setFill", json!({"color": "#d03368"})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let shape = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 70, "height": 20})).unwrap()["id"].clone();
    app.run("brush.new", json!({"name": "Preview color", "type": "art", "ids": [shape]})).unwrap();
    app.select_tool("paintbrush");
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1200.0, 1200.0));
    open(&mut panel.app(), "Preview color");
    set(&mut panel.app(), json!({"colorization": "hueShift", "keyColor": "#446688", "keyColorPick": true}));
    panel.frame();
    assert_eq!(panel.app().session.tool_id(), "eyedropper");
    let blank = panel.rect("Sample Key Color from Brush Preview").left_top() + vec2(1.0, 1.0);
    panel.click_at(blank);
    assert_eq!(fields_of(&panel.app()).bool("keyColorPick"), Some(true), "transparent space keeps sampling active");
    assert_eq!(panel.app().session.tool_id(), "eyedropper");
    panel.click("Sample Key Color from Brush Preview");
    panel.frame();
    let app = panel.app();
    let fields = fields_of(&app);
    assert_eq!(preview_key_color(&fields).to_hex(), "#d03368");
    assert_eq!(app.session.tool_id(), "paintbrush");
    assert_ne!(fields.bool("keyColorPick"), Some(true));
    assert!(is_open(&app));
}

#[test]
fn sampling_the_scatter_preview_uses_source_color_and_preserves_jitter_settings() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.run("paint.setFill", json!({"color": "#d03368"})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let shape = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 90, "height": 22})).unwrap()["id"].clone();
    app.run("brush.new", json!({"name": "Preview color", "type": "scatter", "ids": [shape]})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1200.0, 1200.0));
    open(&mut panel.app(), "Preview color");
    set(
        &mut panel.app(),
        json!({"colorization": "hueShift", "keyColor": "#446688", "keyColorPick": true,
               "hueJitter": 90, "saturationJitter": 50, "brightnessJitter": 30}),
    );
    panel.frame();
    panel.click("Sample Key Color from Brush Preview");
    panel.frame();

    let mut app = panel.app();
    let fields = fields_of(&app);
    assert_eq!(preview_key_color(&fields).to_hex(), "#d03368");
    assert_ne!(fields.bool("keyColorPick"), Some(true));
    confirm(&mut app).unwrap();
    let brush = app.run("brush.get", json!({"name": "Preview color"})).unwrap();
    assert_eq!(brush["hue_jitter"], 90.0);
    assert_eq!(brush["saturation_jitter"], 50.0);
    assert_eq!(brush["brightness_jitter"], 30.0);
}

fn preview_key_color(fields: &DialogFields) -> vectorcraft_color::Color {
    serde_json::from_value(brush_art_options::params(fields)["colorization"]["key"].clone()).expect("the preview supplied a color")
}

#[test]
fn sampling_the_brush_preview_preserves_the_document_rgb_profile() {
    use crate::tests::panel_harness::Panel;
    use vectorcraft_color::cms;
    if !crate::testing::in_own_process("dialogs::brush_options::tests::sampling_the_brush_preview_preserves_the_document_rgb_profile") {
        return;
    }

    let mut app = app();
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    let source = json!({"model": "rgb", "r": 1.0, "g": 0.0, "b": 0.0});
    app.run("paint.setFill", json!({"color": source})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let shape = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 70, "height": 20})).unwrap()["id"].clone();
    app.run("brush.new", json!({"name": "Preview color", "type": "art", "ids": [shape]})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1200.0, 1200.0));
    open(&mut panel.app(), "Preview color");
    set(&mut panel.app(), json!({"colorization": "hueShift", "keyColor": "#446688", "keyColorPick": true}));
    panel.frame();
    panel.click("Sample Key Color from Brush Preview");

    let actual = json!(preview_key_color(&fields_of(&panel.app())));
    for channel in ["r", "g", "b"] {
        let expected = source[channel].as_f64().unwrap();
        let got = actual[channel].as_f64().unwrap();
        assert!((got - expected).abs() < 0.01, "Display P3 channel {channel}: got {got}, expected {expected}");
    }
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

/// The Key Color sampled from the canvas is the color of the art under the pointer, also one outside sRGB in a document
/// with a wider RGB space.
#[test]
fn the_sampled_key_color_is_the_arts_color_in_a_wide_rgb_space() {
    use vectorcraft_color::cms;
    use vectorcraft_tools::{PointerEvent, PointerKind};

    if !crate::testing::in_own_process("dialogs::brush_options::tests::the_sampled_key_color_is_the_arts_color_in_a_wide_rgb_space") {
        return;
    }
    let mut app = app();
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    app.run("paint.setFill", json!({"color": {"model": "rgb", "r": 0.0, "g": 1.0, "b": 0.0}})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap()["id"].as_u64().unwrap();
    open(&mut app, "Confetti");
    set(&mut app, json!({"colorization": "hueShift", "keyColorPick": true}));
    frame(&mut app, vec![]);
    let view = app.view_info();
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Down, 80.0, 70.0), view);
    frame(&mut app, vec![]);
    let fill = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.fill_paint().color().unwrap();
    assert_eq!(preview_key_color(&fields_of(&app)), fill);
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

/// Each Colorization Tips sample paints the brush with its own method on the blue stroke:
/// Confetti's black and gray art keeps its colors with None, its black becomes the stroke color
/// with Tints and with Hue Shift (black is its key color), and stays black with Tints and Shades.
#[test]
fn each_tips_sample_paints_the_brush_with_its_method() {
    let mut app = app();
    open(&mut app, "Confetti");
    let d = fields_of(&app);
    let Some(FieldValue::Json(key)) = d.get("keyColor") else { panic!("the Key Color opens as a color") };
    let key: vectorcraft_color::Color = serde_json::from_value(key.clone()).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let colors = |id: &str| -> Vec<String> {
        let method = vectorcraft_brush::Colorization::parse(id, key).unwrap();
        let art = brush_art_options::tip_art(&doc, &brush_art_options::edited_def(&d), "scatter", method).unwrap();
        let mut hex: Vec<String> = vectorcraft_brush::art_colors([&art]).iter().map(|c| c.to_hex()).collect();
        hex.sort();
        hex
    };
    let (black, blue) = ("#000000".to_string(), brush_art_options::TIP_STROKE.to_hex());
    let confetti = vectorcraft_brush::defaults().iter().find(|b| b.name == "Confetti").unwrap();
    let art: Vec<String> = vectorcraft_brush::art_colors(confetti.art()).iter().map(|c| c.to_hex()).collect();
    assert!(!art.is_empty(), "Confetti's art has colors");
    let none = colors("none");
    assert!(none.len() == 2 && art.iter().all(|c| none.contains(c)), "None keeps the art's colors {art:?}: {none:?}");
    let (tints, shades, hue) = (colors("tints"), colors("tintsAndShades"), colors("hueShift"));
    assert!(tints.contains(&blue) && !tints.contains(&black), "{tints:?}");
    assert!(shades.contains(&black) && !shades.contains(&blue), "{shades:?}");
    assert!(hue.contains(&blue) && !hue.contains(&black), "{hue:?}");
    assert!(tints != hue && tints != shades && none != shades, "four different samples");
}

/// With a brush definition that is not an object, the preview and Colorization Tips still draw.
#[test]
fn a_brush_definition_that_is_not_an_object_still_draws() {
    let mut f = DialogFields::new();
    f.set("__type", "scatter");
    f.set("__def", FieldValue::Json(json!(5)));
    let def = brush_art_options::edited_def(&f);
    assert_eq!(def, json!(5));
    let method = vectorcraft_brush::Colorization::default();
    // A sample of a definition that is no object is drawn from the type alone, or not drawn: it never panics.
    let _ = brush_art_options::tip_art(&Document::new(100.0, 100.0), &def, "scatter", method);
}

/// Changes the active document without an undo step.
fn edit_document(app: &mut VectorcraftApp, change: impl FnOnce(&mut Document)) {
    let st = app.session.active_mut().unwrap();
    change(Arc::make_mut(&mut st.doc));
    st.revision += 1;
}

/// The pictures of `size` pixels that the next frames upload.
fn uploaded_pictures(panel: &mut crate::tests::panel_harness::Panel, size: [usize; 2]) -> Vec<egui::ColorImage> {
    let uploads = (0..4).flat_map(|_| panel.paint_at(1.0).1);
    let pictures = uploads.map(|(_, delta)| {
        let egui::ImageData::Color(image) = delta.image;
        Arc::unwrap_or_clone(image)
    });
    pictures.filter(|picture| picture.size == size).collect()
}

/// The pictures of a Pattern brush's tiles and the samples of Colorization Tips show a gradient between two spot inks
/// as the document prints it, and are drawn again when an ink is no longer a spot color.
#[test]
fn art_pictures_print_two_spot_inks_over_each_other() {
    use crate::tests::panel_harness::{Panel, duotone};
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, Node};

    let [warm, ink, duo] = duotone("Duo");
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0));
    let art = serde_json::to_value(Node::path(NodeId(1), square, Appearance::basic(duo.paint, Paint::None, 0.0))).unwrap();
    let mut app = app();
    edit_document(&mut app, |doc| doc.swatches.extend([warm, ink]));
    app.run("brush.new", json!({"type": "pattern", "name": "Tiles", "params": {"side": art}})).unwrap();
    app.run("brush.new", json!({"type": "scatter", "name": "Copies", "params": {"art": art}})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1200.0, 1200.0));

    // Neither ink nor an even mix of the two has any blue; where half of each covers the page, a quarter of the blue
    // light is left.
    let overprints = |picture: &egui::ColorImage| {
        let opaque: Vec<u8> = picture.pixels.iter().filter(|c| c.a() == 255).map(|c| c.b()).collect();
        assert!(!opaque.is_empty(), "the picture shows the art");
        let bluest = opaque.into_iter().max().unwrap_or_default();
        assert!(!(8..32).contains(&bluest), "blue {bluest}");
        bluest >= 32
    };
    for spot in [true, false] {
        edit_document(&mut panel.app(), |doc| doc.swatches.iter_mut().filter(|w| w.name == "Ink").for_each(|w| w.spot = spot));
        open(&mut panel.app(), "Tiles");
        let tiles = uploaded_pictures(&mut panel, brush_art_options::TILE_SIZE);
        assert!(!tiles.is_empty(), "the side tile is drawn, spot inks: {spot}");
        assert!(tiles.iter().all(|tile| overprints(tile) == spot), "the side tile, spot inks: {spot}");
        cancel(&mut panel.app());

        open(&mut panel.app(), "Copies");
        set(&mut panel.app(), json!({"tips": true}));
        let samples = uploaded_pictures(&mut panel, brush_art_options::TIP_SIZE);
        assert!(samples.len() >= 4, "a sample per method, spot inks: {spot}: {}", samples.len());
        assert!(samples.iter().all(|sample| overprints(sample) == spot), "Colorization Tips, spot inks: {spot}");
        cancel(&mut panel.app());
        panel.frame();
    }
}

/// A tile's picture shows the pattern its art is filled with, and fits a symbol's own art.
#[test]
fn art_pictures_use_the_documents_patterns_and_symbols() {
    use crate::tests::panel_harness::Panel;
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeKind, PatternDef, Symbol};

    let blue = Color::rgb(0.0, 0.0, 1.0);
    let filled = |rect: Rect, paint: Paint| Node::path(NodeId(1), shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0));
    let mut app = app();
    edit_document(&mut app, |doc| {
        let tile = Arc::new(filled(Rect::new(0.0, 0.0, 300.0, 300.0), Paint::solid(blue)));
        doc.patterns.push(PatternDef::new("Blue", vec![tile]));
        let art = Arc::new(filled(Rect::new(0.0, 0.0, 200.0, 100.0), Paint::solid(blue)));
        doc.symbols.push(Symbol { dynamic: false, name: "Wide".into(), art });
    });
    let patterned = filled(Rect::new(0.0, 0.0, 200.0, 100.0), vectorcraft_doc::pattern::pattern_paint("Blue"));
    let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::IDENTITY });
    for (name, art) in [("Patterned", patterned), ("Instance", instance)] {
        let side = serde_json::to_value(&art).unwrap();
        app.run("brush.new", json!({"type": "pattern", "name": name, "params": {"side": side}})).unwrap();
    }
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1200.0, 1200.0));
    for name in ["Patterned", "Instance"] {
        open(&mut panel.app(), name);
        let tiles = uploaded_pictures(&mut panel, brush_art_options::TILE_SIZE);
        assert!(!tiles.is_empty(), "{name}: the side tile is drawn");
        for tile in tiles {
            let at = |x: usize, y: usize| tile.pixels[y * tile.size[0] + x];
            // The art is 144 × 72 pixels in the middle of the picture, 8 above and below it.
            for (x, y) in [(76, 44), (12, 44), (140, 44), (76, 14), (76, 74)] {
                let color = at(x, y);
                assert!(color.a() == 255 && color.b() > 200 && color.r() < 60, "{name} at {x}, {y}: {color:?}");
            }
            for (x, y) in [(1, 44), (150, 44), (76, 4), (76, 84)] {
                assert_eq!(at(x, y), Color32::TRANSPARENT, "{name} at {x}, {y}");
            }
        }
        cancel(&mut panel.app());
        panel.frame();
    }
}

/// Each corner tile has a menu: Original (only when the brush has corner art), None and the four
/// automatic tiles. An empty tile key is the brush's own tile; a pick is kept, even a None or the
/// value already shown.
#[test]
fn pattern_options_tiles_open_empty_and_show_the_brushs_own_tile() {
    let mut app = app();
    open(&mut app, "Diamonds");
    let d = fields_of(&app);
    for key in ["outerCornerTile", "innerCornerTile", "sideTile", "startTile", "endTile"] {
        assert_eq!(d.text(key).unwrap_or_default(), "", "{key} opens empty");
    }
    let shown = |key| brush_art_options::tile_choice(&d, key);
    assert_eq!((shown("outerCornerTile"), shown("innerCornerTile")), ("none".into(), "none".into()), "Diamonds has no corner art");
    for corner in ["outer_corner", "inner_corner"] {
        assert!(!brush_art_options::original_available(&d, corner), "{corner}: no Original without corner art");
    }
    cancel(&mut app);
    open(&mut app, "Chain");
    let d = fields_of(&app);
    let mut tiles: Vec<&String> = match d.get("__tiles") {
        Some(FieldValue::Json(tiles)) => tiles.as_object().unwrap().keys().collect(),
        other => panic!("tiles: {other:?}"),
    };
    tiles.sort();
    assert_eq!(tiles, ["innerCorner", "outerCorner", "side"], "Chain has side and corner tiles, no start or end");
    assert_eq!(brush_art_options::tile_choice(&d, "outerCornerTile"), "original");
    // Original stays in a corner's menu after another choice, and goes back to the corner art.
    let mut d = d;
    d.set("outerCornerTile", "autoBetween");
    assert!(brush_art_options::original_available(&d, "outer_corner"));
    d.set("outerCornerTile", "original");
    assert_eq!(brush_art_options::tile_choice(&d, "outerCornerTile"), "original");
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
fn pattern_tile_menus_use_document_patterns_and_side_none_keeps_dialog_open() {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_doc::{Node, PatternDef};

    let mut app = app();
    app.session
        .edit("Pattern", |doc, _| {
            let art =
                Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)), vectorcraft_doc::Appearance::default_art());
            doc.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 4.0), ..PatternDef::new("Wide", vec![Arc::new(art)]) });
            Ok(())
        })
        .unwrap();
    let before = app.run("brush.get", json!({"name":"Diamonds"})).unwrap();
    open(&mut app, "Diamonds");
    let d = fields_of(&app);
    assert_eq!(brush_art_options::pattern_names(&d), vec!["Wide".to_string()]);
    for corner in [false, true] {
        let ids: Vec<_> = brush_art_options::tile_choices(&d, corner).into_iter().map(|(id, _)| id).collect();
        assert!(ids.contains(&"pattern:Wide".to_string()));
        if corner {
            for auto in ["autoCentered", "autoBetween", "autoSliced", "autoOverlap"] {
                assert!(ids.contains(&auto.to_string()));
            }
        } else {
            assert_eq!(ids.first().map(String::as_str), Some("none"));
            assert_eq!(ids.get(1).map(String::as_str), Some("original"));
        }
    }
    // Original stays available after a swatch is chosen, and restores the tile the dialog opened with.
    let mut d = d;
    d.set("sideTile", "Wide");
    assert!(brush_art_options::original_available(&d, "side"));
    d.set("sideTile", "original");
    let restored = brush_art_options::edited_def(&d);
    assert_eq!((&restored["side"], &restored["side_frame"]), (&before["side"], &before["side_frame"]));
    set(&mut app, json!({"sideTile": "original"}));
    confirm(&mut app).unwrap();
    let kept = app.run("brush.get", json!({"name":"Diamonds"})).unwrap();
    assert_eq!((&kept["side"], &kept["side_frame"]), (&before["side"], &before["side_frame"]));
    open(&mut app, "Diamonds");
    set(&mut app, json!({"sideTile": "Wide"}));
    let preview = brush_art_options::edited_def(&fields_of(&app));
    assert_eq!(preview["side_frame"], json!(Rect::new(0.0, 0.0, 10.0, 4.0)));
    assert_ne!(preview["side"], before["side"]);
    confirm(&mut app).unwrap();
    // A tile that opens on a swatch can also go back to the art it opened with.
    let opened = app.run("brush.get", json!({"name":"Diamonds"})).unwrap();
    open(&mut app, "Diamonds");
    let mut d = fields_of(&app);
    assert_eq!(brush_art_options::tile_choice(&d, "sideTile"), "pattern:Wide");
    assert!(brush_art_options::original_available(&d, "side"));
    d.set("sideTile", "original");
    assert_eq!(brush_art_options::edited_def(&d)["side"], opened["side"]);
    cancel(&mut app);
    app.session
        .edit("Delete pattern", |doc, _| {
            doc.patterns.clear();
            Ok(())
        })
        .unwrap();
    open(&mut app, "Diamonds");
    assert_eq!(brush_art_options::tile_choice(&fields_of(&app), "sideTile"), "original");
    let saved = app.run("brush.get", json!({"name":"Diamonds"})).unwrap();
    let undo = app.session.doc().unwrap().history.undo.len();
    set(&mut app, json!({"sideTile": "none"}));
    let error = confirm(&mut app).unwrap_err();
    assert!(error.contains("You must choose a side pattern."), "{error}");
    assert!(is_open(&app));
    assert_eq!(app.run("brush.get", json!({"name":"Diamonds"})).unwrap(), saved);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn new_pattern_brush_keeps_a_tile_swatch_choice() {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_doc::{Node, PatternDef};

    let mut app = app();
    app.run("shape.rectangle", json!({"x":0,"y":0,"width":20,"height":4})).unwrap();
    app.session
        .edit("Pattern", |doc, _| {
            let art =
                Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)), vectorcraft_doc::Appearance::default_art());
            doc.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 4.0), ..PatternDef::new("Wide", vec![Arc::new(art)]) });
            Ok(())
        })
        .unwrap();
    super::open_new(&mut app, "pattern", None).unwrap();
    let name = fields_of(&app).text("name").unwrap().to_string();
    set(&mut app, json!({"sideTile": "Wide"}));
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name":name})).unwrap();
    assert_eq!(def["side_swatch"], "Wide");
    assert_eq!(def["side_frame"], json!(Rect::new(0.0, 0.0, 10.0, 4.0)));
}

/// A pattern brush with art for one kind of corner draws it at both kinds. Its other corner tile
/// shows that art as Original, and OK keeps it there when the first corner tile changes.
#[test]
fn pattern_options_keep_the_corner_art_a_corner_borrows() {
    let mut app = app();
    let art = app.run("brush.get", json!({"name": "Chain"})).unwrap()["outer_corner"].clone();
    app.run("brush.new", json!({"type": "pattern", "name": "One Corner", "params": {"side": art.clone(), "outer_corner": art}})).unwrap();
    open(&mut app, "One Corner");
    let d = fields_of(&app);
    let shown = |key| brush_art_options::tile_choice(&d, key);
    assert_eq!((shown("outerCornerTile"), shown("innerCornerTile")), ("original".into(), "original".into()));
    set(&mut app, json!({"outerCornerTile": "none"}));
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name": "One Corner"})).unwrap();
    assert!(def.get("outer_corner").is_none() && def["inner_corner"].is_object(), "{def}");
    assert_eq!(def["outer_source"], json!("none"));
}

#[test]
fn pattern_options_preview_and_save_borrowed_corner_before_clearing_source() {
    use craft_geom::Rect;

    let mut app = app();
    let chain = app.run("brush.get", json!({"name": "Chain"})).unwrap();
    let art = chain["outer_corner"].clone();
    let frame = json!(Rect::new(1.0, 2.0, 15.0, 18.0));
    for (name, source, borrowed) in [("Borrow Outer", "inner", "outer"), ("Borrow Inner", "outer", "inner")] {
        let source_art = format!("{source}_corner");
        let source_frame = format!("{source_art}_frame");
        let borrowed_art = format!("{borrowed}_corner");
        let borrowed_frame = format!("{borrowed_art}_frame");
        let source_tile = format!("{source}CornerTile");
        let borrowed_tile = format!("{borrowed}CornerTile");
        app.run("brush.new", json!({"type":"pattern", "name":name, "params":{"side":chain["side"], source_art:art, source_frame:frame}})).unwrap();
        open(&mut app, name);
        set(&mut app, json!({ source_tile: "none", borrowed_tile: "original" }));
        let preview = brush_art_options::edited_def(&fields_of(&app));
        assert_eq!(preview[&borrowed_art], chain["outer_corner"], "{borrowed} preview art");
        assert_eq!(preview[&borrowed_frame], frame, "{borrowed} preview frame");
        confirm(&mut app).unwrap();
        let saved = app.run("brush.get", json!({"name":name})).unwrap();
        assert_eq!(saved[&borrowed_art], chain["outer_corner"], "{borrowed} saved art");
        assert_eq!(saved[&borrowed_frame], frame, "{borrowed} saved frame");
    }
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

/// The tile a pattern swatch gives the dialog's picture and the saved brush is clipped by the
/// swatch's marked clipping path, wherever that lies among the members of its clip.
#[test]
fn pattern_options_tile_keeps_a_swatchs_marked_clipping_path() {
    use craft_geom::{Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, NodeKind, PatternDef};

    let mut app = app();
    let window = Rect::new(10.0, 1.0, 20.0, 3.0);
    app.session
        .edit("Pattern", |doc, _| {
            let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)), Appearance::default_art());
            let mut mask = Node::path(doc.alloc_id(), shapes::rectangle(window), Appearance::default());
            mask.set_clipping_path(true);
            let clip = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(art), Arc::new(mask)], clip: true });
            doc.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 30.0, 4.0), ..PatternDef::new("Clipped", vec![Arc::new(clip)]) });
            Ok(())
        })
        .unwrap();
    open(&mut app, "Diamonds");
    set(&mut app, json!({"sideTile": "pattern:Clipped"}));
    // As the dialog's picture reads the definition.
    let shown = vectorcraft_brush::Brush::from_json(brush_art_options::edited_def(&fields_of(&app))).unwrap();
    let clipped_to = |tile: &Node| tile.children().and_then(|c| c[0].clipping_path()).and_then(|n| n.geometric_bounds());
    assert_eq!(clipped_to(shown.art()[0]), Some(window), "the picture");
    confirm(&mut app).unwrap();
    let saved = vectorcraft_brush::Brush::from_json(app.run("brush.get", json!({"name": "Diamonds"})).unwrap()).unwrap();
    assert_eq!(clipped_to(saved.art()[0]), Some(window), "the saved brush");
}

#[test]
fn pattern_options_selects_swatches_with_reserved_names() {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_doc::{Node, PatternDef};

    let mut app = app();
    let names = ["none", "original", "autoCentered", "autoBetween", "autoSliced", "autoOverlap"];
    app.session
        .edit("Patterns", |doc, _| {
            for name in names {
                let art = Node::path(
                    doc.alloc_id(),
                    craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)),
                    vectorcraft_doc::Appearance::default_art(),
                );
                doc.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 4.0), ..PatternDef::new(name, vec![Arc::new(art)]) });
            }
            Ok(())
        })
        .unwrap();
    open(&mut app, "Diamonds");
    let d = fields_of(&app);
    for name in names {
        let choice = (format!("pattern:{name}"), name.to_string());
        assert!(brush_art_options::tile_choices(&d, true).contains(&choice));
    }
    for (field, name) in [
        ("sideTile", "none"),
        ("outerCornerTile", "original"),
        ("innerCornerTile", "autoCentered"),
        ("startTile", "autoBetween"),
        ("endTile", "autoSliced"),
    ] {
        set(&mut app, json!({ field: format!("pattern:{name}") }));
    }
    let preview = brush_art_options::edited_def(&fields_of(&app));
    assert_eq!(preview["side_swatch"], "none");
    confirm(&mut app).unwrap();
    let saved = app.run("brush.get", json!({"name":"Diamonds"})).unwrap();
    for (art, name) in
        [("side", "none"), ("outer_corner", "original"), ("inner_corner", "autoCentered"), ("start", "autoBetween"), ("end", "autoSliced")]
    {
        assert_eq!(saved[format!("{art}_swatch")], name);
        assert_eq!(saved[format!("{art}_frame")], json!(Rect::new(0.0, 0.0, 10.0, 4.0)));
    }
}

/// OK leaves the corner fields of a corner tile the menus were not set to as they were: a corner
/// without art keeps borrowing the other kind's art when it gets some, and a corner that borrows
/// art still borrows it. A None picked from the menu is saved, after another choice too, and so is
/// a None set to the value the tile already shows.
#[test]
fn pattern_options_ok_leaves_corner_tiles_the_menus_were_not_set_to() {
    let mut app = app();
    open(&mut app, "Diamonds");
    set(&mut app, json!({"scale": 150}));
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name": "Diamonds"})).unwrap();
    assert!(def.get("outer_source").is_none() && def.get("inner_source").is_none(), "{def}");
    let art = app.run("brush.get", json!({"name": "Chain"})).unwrap()["outer_corner"].clone();
    app.run("brush.options", json!({"name": "Diamonds", "params": {"outer_corner": art.clone()}})).unwrap();
    open(&mut app, "Diamonds");
    assert_eq!(brush_art_options::tile_choice(&fields_of(&app), "innerCornerTile"), "original", "the inner corners draw the outer art");
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name": "Diamonds"})).unwrap();
    assert!(def["outer_corner"].is_object() && def.get("inner_corner").is_none(), "{def}");

    app.run("brush.new", json!({"type": "pattern", "name": "Plain", "params": {"side": art}})).unwrap();
    open(&mut app, "Plain");
    set(&mut app, json!({"outerCornerTile": "autoCentered"}));
    set(&mut app, json!({"outerCornerTile": "none"}));
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name": "Plain"})).unwrap();
    assert_eq!(def["outer_source"], json!("none"));
    assert!(def.get("inner_source").is_none(), "{def}");
    // A None set to what the tile shows is saved too.
    open(&mut app, "Plain");
    set(&mut app, json!({"innerCornerTile": "none"}));
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name": "Plain"})).unwrap();
    assert_eq!(def["inner_source"], json!("none"));
}

/// A level line, selected, painted with brush `brush`.
fn brushed_line(app: &mut VectorcraftApp, y: f64, brush: &str) -> u64 {
    let id = app.run("shape.line", json!({"x1": 20, "y1": y, "x2": 220, "y2": y})).unwrap()["id"].as_u64().unwrap();
    app.run("brush.apply", json!({"name": brush, "ids": [id]})).unwrap();
    id
}

/// The own brush settings of the first stroke of path `id`.
fn own_options(app: &VectorcraftApp, id: u64) -> Value {
    let st = app.session.active().unwrap().doc.node(NodeId(id)).and_then(|n| n.appearance.stroke().cloned()).unwrap();
    Value::Object(st.brush_options)
}

fn select(app: &mut VectorcraftApp, ids: &[u64]) {
    app.run("select.set", json!({ "ids": ids })).unwrap();
}

/// The keys of the rows Options of Selected Object shows for brush type `ty`.
fn object_keys(ty: &str) -> Vec<String> {
    let source = ArtSource::of(app().session.active().unwrap());
    brush_art_options::rows(ty, true, &source, &OwnerProfiles::default()).into_iter().map(|row| row.key).collect()
}

#[test]
fn options_of_selected_object_set_one_paths_art_brush_settings() {
    let mut app = app();
    let a = brushed_line(&mut app, 50.0, "Arrow");
    let b = brushed_line(&mut app, 100.0, "Arrow");
    select(&mut app, &[a]);
    assert!(object_available(&app));
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    // The object form has the width, flips, overlap and colorization, not the scale or direction.
    let keys = object_keys("art");
    for key in ["width", "flipAlong", "flipAcross", "overlap", "colorization"] {
        assert!(keys.iter().any(|k| k == key), "{key} in {keys:?}");
    }
    for key in ["scaleMode", "direction", "guideStart"] {
        assert!(!keys.iter().any(|k| k == key), "{key} in {keys:?}");
    }
    set(&mut app, json!({"width": 50}));
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(own_options(&app, a), json!({"width": 50.0}));
    assert_eq!(own_options(&app, b), json!({}));
    assert_eq!(app.run("brush.get", json!({"name": "Arrow"})).unwrap()["width"], json!(100.0), "the brush keeps its width");
    // Opened again, it shows the path's own width, and OK without a change changes nothing.
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    assert_eq!(fields_of(&app).number("width"), Some(50.0));
    confirm(&mut app).unwrap();
    assert_eq!(own_options(&app, a), json!({"width": 50.0}));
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

/// With a member of a compound selected, Brush Options opens on the compound's brush and Options of
/// Selected Object edits the compound's stroke.
#[test]
fn a_compounds_member_opens_the_compounds_brush() {
    for make in ["object.compoundPath.make", "object.compoundShape.make"] {
        let mut app = app();
        let members = [50.0, 100.0].map(|y| brushed_line(&mut app, y, "6 pt. Flat"));
        select(&mut app, &members);
        let compound = app.run(make, json!({})).unwrap()["id"].as_u64().unwrap();
        let member_appearance = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(NodeId(members[0])).unwrap().appearance.clone();
        let before = member_appearance(&app);
        app.run("brush.apply", json!({"name": "Arrow", "ids": [compound]})).unwrap();
        app.run("brush.setCurrent", json!({"name": "Dots"})).unwrap();
        select(&mut app, &members[..1]);
        assert_eq!(target(&app).as_deref(), Some("Arrow"), "{make}");
        assert!(object_available(&app), "{make}");
        app.run("ui.brushObjectOptions", json!({})).unwrap();
        set(&mut app, json!({"width": 150}));
        confirm(&mut app).unwrap();
        assert_eq!(own_options(&app, compound), json!({"width": 150.0}), "{make}");
        assert_eq!(member_appearance(&app), before, "{make}: the selected member keeps its appearance");
    }
}

#[test]
fn options_of_selected_object_show_what_a_path_can_set_for_each_type() {
    let mut app = app();
    // Calligraphic: OK without a change leaves the path on the brush's settings.
    let c = brushed_line(&mut app, 40.0, "6 pt. Flat");
    select(&mut app, &[c]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    confirm(&mut app).unwrap();
    assert_eq!(own_options(&app, c), json!({}));
    // Pattern: scale, spacing, flips and fit, not the tiles.
    let keys = object_keys("pattern");
    for key in ["scale", "spacing", "fit", "flipAlong", "flipAcross", "colorization"] {
        assert!(keys.iter().any(|k| k == key), "{key} in {keys:?}");
    }
    assert!(!keys.iter().any(|k| k.ends_with("Tile")), "{keys:?}");
    // Scatter: the four values with their modes, the rotation reference and the hue, saturation and
    // brightness jitter.
    let keys = object_keys("scatter");
    for key in ["sizeMin", "spacingMin", "scatterMin", "rotationMin", "rotationRelativeTo", "hueJitter", "saturationJitter", "brightnessJitter"] {
        assert!(keys.iter().any(|k| k == key), "{key} in {keys:?}");
    }
    let p = brushed_line(&mut app, 80.0, "Diamonds");
    select(&mut app, &[p]);
    app.run("ui.brushObjectOptions", json!({})).unwrap();
    set(&mut app, json!({"scale": 200}));
    confirm(&mut app).unwrap();
    assert_eq!(own_options(&app, p), json!({"scale": 200.0}));
    // Bristle brushes, nothing selected and two brush types are refused.
    let r = brushed_line(&mut app, 120.0, "Bristle Round");
    select(&mut app, &[r]);
    assert!(!object_available(&app));
    assert!(app.run("ui.brushObjectOptions", json!({})).is_err());
    select(&mut app, &[c, p]);
    assert!(!object_available(&app), "the menu item is off for two brush types");
    assert!(app.run("ui.brushObjectOptions", json!({})).is_err());
    assert!(!is_open(&app));
    select(&mut app, &[p, r]);
    assert!(!object_available(&app), "the menu item is off for a pattern and a bristle brush");
    app.run("select.none", json!({})).unwrap();
    assert!(!object_available(&app));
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

#[test]
fn object_options_follow_targeted_layers_selected_objects() {
    let mut app = app();
    let path = NodeId(brushed_line(&mut app, 40.0, "Arrow"));
    app.run("brush.setCurrent", json!({"name": "Dots"})).unwrap();
    let layer = app.session.active().unwrap().doc.parent_of(path).unwrap();
    for (visible, locked, available) in [(true, false, true), (false, false, false), (true, true, false)] {
        app.session
            .edit("Object availability", |d, _| {
                let n = d.node_mut(path).unwrap();
                n.visible = visible;
                n.locked = locked;
                Ok(())
            })
            .unwrap();
        app.run("layer.target", json!({"id": layer.0})).unwrap();
        assert_eq!(object_available(&app), available, "visible={visible}, locked={locked}");
        assert_eq!(target(&app).as_deref(), Some(if available { "Arrow" } else { "Dots" }));
        assert_eq!(app.run("brush.objectOptions", json!({})).is_ok(), available);
    }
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

/// Art Brush Options' Width and Pattern Brush Options' Scale expose an editable percentage field
/// even in Fixed mode, so a user can lower 100 % to 50 % and 10 % and see the stroke thin
/// proportionally; all art-based brush option dialogs also include a live stroke preview row.
#[test]
fn fixed_art_width_and_pattern_scale_can_be_lowered_below_100_percent() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let source = ArtSource::of(app().session.active().unwrap());
    for ty in ["art", "scatter", "pattern"] {
        let keys = rows(ty, false, None, &source, &OwnerProfiles::default(), UnitKind::Points).into_iter().map(|row| row.key).collect::<Vec<_>>();
        assert!(keys.iter().any(|k| k == "preview"), "{ty} Brush Options includes a live stroke preview: {keys:?}");
    }

    let mut app = app();
    let (taper_id, h100) = brushed(&mut app, "Tapered Stroke");
    let (pattern_id, p100) = brushed(&mut app, "Diamonds");
    let mut panel = Panel::new(app, draw_hosted_options);
    panel.room(egui::vec2(1000.0, 1000.0));

    // Lower Tapered Stroke from 100% -> 50% -> 10% in Fixed mode via the Width field.
    let mut heights = vec![h100];
    for typed in ["50", "10"] {
        open(&mut panel.app(), "Tapered Stroke");
        panel.frame();
        assert_eq!(fields_of(&panel.app()).text("widthMode"), Some("fixed"));
        panel.click_role("Width", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(typed);
        panel.key(Key::Tab, Modifiers::NONE);
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!is_open(&panel.app()));
        let def = panel.app().run("brush.get", json!({"name": "Tapered Stroke"})).unwrap();
        assert_eq!(def["width"], json!(typed.parse::<f64>().unwrap()));
        assert!(def.get("width_mode").is_none(), "stays in Fixed mode: {def}");
        heights.push(drawn_height(&panel.app(), taper_id));
    }
    let [h100, h50, h10] = [heights[0], heights[1], heights[2]];
    assert!(h100 > h50 && h50 > h10 && h10 > 0.0, "100%={h100}, 50%={h50}, 10%={h10}");
    assert!((h50 / h100 - 0.5).abs() < 0.02, "50% is half of 100%: {h50} / {h100}");
    assert!((h10 / h100 - 0.1).abs() < 0.02, "10% is a tenth of 100%: {h10} / {h100}");

    // Lower Diamonds Pattern Brush from 100% -> 50% in Fixed mode via the Scale field.
    open(&mut panel.app(), "Diamonds");
    panel.frame();
    assert_eq!(fields_of(&panel.app()).text("scaleMode"), Some("fixed"));
    panel.click_role("Scale", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("50");
    panel.key(Key::Tab, Modifiers::NONE);
    panel.click("OK");
    panel.frame();
    panel.frame();
    assert!(!is_open(&panel.app()));
    let p50 = drawn_height(&panel.app(), pattern_id);
    assert!((p50 / p100 - 0.5).abs() < 0.02, "50% pattern scale halves height: {p50} / {p100}");
}
