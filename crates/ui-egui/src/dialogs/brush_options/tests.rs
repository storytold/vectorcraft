use super::*;
use craft::ui::dialog::{DialogId, HeldOk};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog};
use vectorcraft_color::Color;
use vectorcraft_engine::Session;

include!("../../tests/support/dialogs/brush_options/tests.rs");

/// The tiles form one row of equal menus in a wide window, and the lower menus work in a narrow window.
#[test]
fn every_pattern_tile_shows_in_a_wide_and_in_a_narrow_dialog() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let tiles = ["Outer Corner Tile", "Side Tile", "Inner Corner Tile", "Start Tile", "End Tile"];
    for (window, in_first_row) in [(1200.0, 5), (420.0, 2)] {
        let mut panel = Panel::new(app(), draw_hosted_options);
        panel.exact_window(egui::vec2(window, 1200.0));
        open(&mut panel.app(), "Diamonds");
        for _ in 0..6 {
            panel.advance(0.1);
            panel.frame();
        }
        let menus = tiles.map(|tile| panel.rect_role(tile, Role::COMBO_BOX));
        for (tile, menu) in tiles.iter().zip(menus) {
            let seen = panel.seen_rect_role(tile, Role::COMBO_BOX).unwrap_or(egui::Rect::NOTHING);
            assert!((seen.width() - menu.width()).abs() < 1.0, "{tile} in a window {window} wide: {seen:?} of {menu:?}");
            assert!((menu.width() - menus[0].width()).abs() < 1.0, "{tile} in a window {window} wide: {menus:?}");
        }
        let level = menus.iter().filter(|menu| (menu.top() - menus[0].top()).abs() < 1.0).count();
        assert_eq!(level, in_first_row, "a window {window} wide: {menus:?}");

        if in_first_row < tiles.len() {
            let tile = "innerCornerTile";
            let mut expected = fields_of(&panel.app());
            let (label, choice) = if brush_art_options::tile_choice(&expected, tile) == "autoCentered" {
                ("Auto-Between", "autoBetween")
            } else {
                ("Auto-Centered", "autoCentered")
            };
            expected.set(tile, choice);
            assert!(menus[2].top() > menus[0].bottom());
            panel.click_role("Inner Corner Tile", Role::COMBO_BOX);
            panel.click_menu_item(label);
            assert_eq!(json!(fields_of(&panel.app())), json!(expected));
        }
    }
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
/// dialog, become the brush's values at OK, the ends of the ranges included. Fixed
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
                vec![json!({"angleMode": "random", "angleVariation": 180, "roundness": 100, "sizeMode": "pressure", "sizeVariation": 4})],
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
                    "rotationMin": -180, "rotationRelativeTo": "path", "colorization": "hueShift", "hueJitter": 180, "saturationJitter": 100,
                    "brightnessJitter": 100})],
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
                    json!({"width": 250, "guideStart": 10, "guideEnd": 100, "direction": "bottomToTop", "flipAcross": true, "colorization": "none"}),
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

/// Setting `keyColorPick` to false ends the pick: the tool that was active returns and the Key Color stays.
#[test]
fn setting_the_key_color_pick_to_false_returns_to_the_tool() {
    let mut app = app();
    open(&mut app, "Confetti");
    let back = app.session.tool_id().to_string();
    set(&mut app, json!({"colorization": "hueShift", "keyColor": "#446688", "keyColorPick": true}));
    frame(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), "eyedropper");
    set(&mut app, json!({"keyColorPick": false}));
    frame(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), back);
    assert!(app.ui.brush_key_color_pick.is_none());
    assert_eq!(preview_key_color(&fields_of(&app)), Color::rgb8(0x44, 0x66, 0x88));
}

#[test]
fn the_key_color_eyedropper_samples_the_original_art_in_the_brush_preview() {
    // The preview shows at its own size in the first window and is smaller in the second.
    for window in [1200.0, 420.0] {
        sample_the_brush_preview(window);
    }
}

/// Samples the key color from the art in the preview of Brush Options, in a window `width` wide.
fn sample_the_brush_preview(width: f32) {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.run("paint.setFill", json!({"color": "#d03368"})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let shape = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 70, "height": 20})).unwrap()["id"].clone();
    app.run("brush.new", json!({"name": "Preview color", "type": "art", "ids": [shape]})).unwrap();
    app.select_tool("paintbrush");
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.exact_window(vec2(width, 1200.0));
    open(&mut panel.app(), "Preview color");
    set(&mut panel.app(), json!({"colorization": "hueShift", "keyColor": "#446688", "keyColorPick": true}));
    assert_eq!(preview_key_color(&fields_of(&panel.app())), Color::rgb8(0x44, 0x66, 0x88));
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
    assert_eq!(preview_key_color(&fields_of(&panel.app())), Color::rgb8(0x44, 0x66, 0x88));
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

fn preview_key_color(fields: &DialogFields) -> Color {
    serde_json::from_value(brush_art_options::params(fields)["colorization"]["key"].clone()).expect("the preview supplied a color")
}

/// The Key Color takes each form of a color that the commands read, and OK saves that color.
#[test]
fn a_key_color_set_in_any_form_is_saved() {
    let mut app = app();
    for (given, want) in [
        (json!("#446688"), Color::rgb8(0x44, 0x66, 0x88)),
        (json!({"model": "rgb", "r": 0.25, "g": 0.5, "b": 0.75}), Color::rgb(0.25, 0.5, 0.75)),
        (json!({"c": 100, "m": 50, "y": 0, "k": 25}), Color::cmyk(1.0, 0.5, 0.0, 0.25)),
        // A color object holds inks from 0 to 1, so an ink above 1 is not a percentage.
        (json!({"model": "cmyk", "c": 1.5, "m": 0.5, "y": 0, "k": 0}), Color::cmyk(1.5, 0.5, 0.0, 0.0)),
    ] {
        open(&mut app, "Confetti");
        set(&mut app, json!({"colorization": "hueShift", "keyColor": given}));
        confirm(&mut app).unwrap();
        let brush = app.run("brush.get", json!({"name": "Confetti"})).unwrap();
        assert_eq!(brush["colorization"], json!({"method": "hueShift", "key": want}), "{given}");
        // The color as the dialog reports it can be set again.
        open(&mut app, "Confetti");
        let reported = json!(fields_of(&app))["keyColor"].clone();
        set(&mut app, json!({"keyColor": reported}));
        assert_eq!(preview_key_color(&fields_of(&app)), want, "{given}");
        cancel(&mut app);
    }
}

/// The Key Color refuses a value that is not a color and its eyedropper a value that is not a switch. The dialog keeps
/// the values it had. A brush that is a nib has no Key Color.
#[test]
fn a_key_color_that_is_not_a_color_is_refused() {
    let mut app = app();
    open(&mut app, "Confetti");
    set(&mut app, json!({"colorization": "hueShift", "keyColor": "#446688"}));
    let (before, id, ctx) = (json!(fields_of(&app)), open_id(&app), ctx(&app));
    for (key, bad) in [
        ("keyColor", json!("mauvish")),
        ("keyColor", json!("#44668880")),
        ("keyColor", json!({"model": "rgb", "r": 0.5})),
        ("keyColor", json!({"model": "gray", "k": 1e300})),
        ("keyColor", json!({"model": "rgb", "c": 100, "m": 50, "y": 0, "k": 25})),
        ("keyColor", json!(5)),
        ("keyColor", json!(null)),
        ("keyColorPick", json!("yes")),
        ("keyColors", json!("#446688")),
        ("preview", json!(true)),
    ] {
        let refused = app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, bad.clone()));
        assert_eq!(refused, Err(FieldRefusal::Rejects(&bad).message(key)));
        assert_eq!(json!(fields_of(&app)), before, "{key} {bad}");
    }
    cancel(&mut app);

    for nib in ["6 pt. Flat", "Bristle Round"] {
        open(&mut app, nib);
        let id = open_id(&app);
        for (key, value) in [("keyColor", json!("#446688")), ("keyColorPick", json!(true))] {
            let refused = app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, value));
            assert_eq!(refused, Err(FieldRefusal::Unknown.message(key)), "{nib}");
        }
        cancel(&mut app);
    }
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
    assert_eq!(preview_key_color(&fields_of(&panel.app())), Color::rgb8(0x44, 0x66, 0x88));
    panel.frame();
    panel.click("Sample Key Color from Brush Preview");

    let actual = json!(preview_key_color(&fields_of(&panel.app())));
    for channel in ["r", "g", "b"] {
        let expected = source[channel].as_f64().unwrap();
        let got = actual[channel].as_f64().unwrap();
        assert!((got - expected).abs() < 0.01, "Display P3 channel {channel}: got {got}, expected {expected}");
    }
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
        let tiles = panel.uploaded_pictures(brush_art_options::TILE_SIZE);
        assert!(!tiles.is_empty(), "the side tile is drawn, spot inks: {spot}");
        assert!(tiles.iter().all(|tile| overprints(tile) == spot), "the side tile, spot inks: {spot}");
        cancel(&mut panel.app());

        open(&mut panel.app(), "Copies");
        set(&mut panel.app(), json!({"tips": true}));
        let samples = panel.uploaded_pictures(brush_art_options::TIP_SIZE);
        assert!(samples.len() >= 4, "a sample per method, spot inks: {spot}: {}", samples.len());
        assert!(samples.iter().all(|sample| overprints(sample) == spot), "Colorization Tips, spot inks: {spot}");
        cancel(&mut panel.app());
        panel.frame();
    }
}

/// A tile's picture and the samples of Colorization Tips that lack a CMYK image, for want of memory for its inks, are made
/// again while they show, and stay once they have the image.
#[test]
fn art_pictures_without_an_image_are_made_again() {
    use crate::canvas::INKS_RETRY_SECS;
    use crate::tests::panel_harness::Panel;
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::cmyk::with_image_room;
    use vectorcraft_doc::{Appearance, Node, PatternDef};

    // A plug-in that another test installs or removes would make the pictures again.
    let _steady = vectorcraft_plugins::steady::steady_plugins();
    for (name, size, ink) in [("Tiles", brush_art_options::TILE_SIZE, [0, 197, 43, 97]), ("Copies", brush_art_options::TIP_SIZE, [0, 199, 41, 89])] {
        let mut app = app();
        edit_document(&mut app, |doc| {
            let id = doc.alloc_id();
            let photo = crate::testing::cmyk_photo(doc, id, ink);
            doc.patterns.push(PatternDef::new("Photo", vec![Arc::new(photo)]));
        });
        let fill = vectorcraft_doc::pattern::pattern_paint("Photo");
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0));
        let art = serde_json::to_value(Node::path(NodeId(1), square, Appearance::basic(fill, Paint::None, 0.0))).unwrap();
        let (kind, slot) = if name == "Tiles" { ("pattern", "side") } else { ("scatter", "art") };
        app.run("brush.new", json!({"type": kind, "name": name, "params": {slot: art}})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(vec2(1200.0, 1200.0));
        // The pictures made `waits` waits after the last ones.
        let pictures = |panel: &mut Panel, waits: f64| {
            panel.advance(waits * (INKS_RETRY_SECS + 0.1));
            panel.uploaded_pictures(size)
        };
        let without = with_image_room(1, || {
            open(&mut panel.app(), name);
            if name == "Copies" {
                set(&mut panel.app(), json!({"tips": true}));
            }
            let first = pictures(&mut panel, 0.0);
            assert!(!first.is_empty(), "{name}: the art is drawn");
            assert_eq!(pictures(&mut panel, 0.0).len(), 0, "{name}: and its picture is kept");
            assert!(!pictures(&mut panel, 1.0).is_empty(), "{name}: it is made again without the image");
            first
        });
        let with = pictures(&mut panel, 1.0);
        assert!(with.iter().any(|picture| !without.contains(picture)), "{name}: it is made again with the image");
        assert_eq!(pictures(&mut panel, 1.0).len(), 0, "{name}: which stays");
    }
}

/// A tile's picture shows the pattern its art is filled with, and fits a symbol's own art.
#[test]
fn art_pictures_use_the_documents_patterns_and_symbols() {
    use crate::tests::panel_harness::Panel;
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::Paint;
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
        let tiles = panel.uploaded_pictures(brush_art_options::TILE_SIZE);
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

/// A menu field refuses a value its menu does not offer, and a number field refuses a value outside its range. The
/// dialog keeps the values it had, and OK changes nothing.
#[test]
fn values_a_field_does_not_offer_are_refused() {
    let mut app = app();
    for (brush, key, bad) in [
        ("6 pt. Flat", "sizeMode", json!("wobble")),
        ("6 pt. Flat", "angleMode", json!("stylusWheel")),
        ("6 pt. Flat", "sizeVariation", json!("wide")),
        ("6 pt. Flat", "angleVariation", json!(181)),
        ("6 pt. Flat", "roundness", json!(-1)),
        ("Bristle Round", "length", json!(24)),
        ("Confetti", "spacingMin", json!(0)),
        ("Arrow", "widthMax", json!(1001)),
        ("Bristle Round", "shape", json!("wobble")),
        ("Bristle Round", "density", json!("thick")),
        ("Confetti", "spacingMode", json!("wobble")),
        ("Confetti", "sizeMax", json!(null)),
        ("Confetti", "hueJitter", json!("much")),
        ("Arrow", "widthMode", json!("random")),
        ("Arrow", "width", json!("wide")),
        ("Arrow", "direction", json!("sideways")),
        ("Diamonds", "scaleMode", json!("random")),
        ("Diamonds", "innerCornerTile", json!("autoWobble")),
        ("Diamonds", "outerCornerTile", json!("pattern:Missing")),
        ("Diamonds", "outerCornerTile", json!("original")),
        ("Diamonds", "innerCornerTile", json!(null)),
        ("Diamonds", "sideTile", json!("Missing")),
        ("Diamonds", "startTile", json!("autoBetween")),
    ] {
        let saved = app.run("brush.get", json!({ "name": brush })).unwrap();
        open(&mut app, brush);
        let (before, id, ctx) = (json!(fields_of(&app)), open_id(&app), ctx(&app));
        let refused = app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, bad.clone()));
        // A number field also names its range.
        assert!(refused.is_err_and(|refusal| refusal.starts_with(&FieldRefusal::Rejects(&bad).message(key))), "{brush} {key}");
        assert_eq!(json!(fields_of(&app)), before, "{brush} {key}");
        confirm(&mut app).unwrap();
        assert_eq!(app.run("brush.get", json!({ "name": brush })).unwrap(), saved, "{brush} {key}");
    }
}

/// An empty tile value goes back to the brush's own tile, and a menu field takes the value it holds, so the values read
/// from the dialog can be set again.
#[test]
fn a_tile_takes_empty_and_a_menu_takes_the_value_it_holds() {
    let mut app = app();
    app.run("brush.options", json!({"name": "6 pt. Flat", "params": {"modes": ["stylusWheel", "fixed", "fixed"]}})).unwrap();
    open(&mut app, "6 pt. Flat");
    assert_eq!(fields_of(&app).text("angleMode"), Some("stylusWheel"), "a mode the menu does not offer");
    set(&mut app, json!({"angleMode": "stylusWheel"}));
    assert_eq!(fields_of(&app).text("angleMode"), Some("stylusWheel"));
    cancel(&mut app);

    open(&mut app, "Chain");
    set(&mut app, json!({"innerCornerTile": "autoSliced"}));
    assert_eq!(brush_art_options::tile_choice(&fields_of(&app), "innerCornerTile"), "autoSliced");
    set(&mut app, json!({"innerCornerTile": ""}));
    assert_eq!(brush_art_options::tile_choice(&fields_of(&app), "innerCornerTile"), "original");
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

/// Adds pattern "Wide", whose tile is a clip group with its compound clipping path on top; the group.
fn wide_pattern(app: &mut VectorcraftApp) -> vectorcraft_doc::Node {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_doc::{Node, NodeKind, PatternDef};

    app.session
        .edit("Pattern", |doc, _| {
            let art =
                Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)), vectorcraft_doc::Appearance::default_art());
            let contour =
                Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 4.0)), vectorcraft_doc::Appearance::default());
            let mut mask = Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(contour)], rule: craft_geom::FillRule::EvenOdd });
            mask.set_clipping_path(true);
            let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(art), Arc::new(mask)]);
            clip.set_clips(true);
            let original = clip.clone();
            doc.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 4.0), ..PatternDef::new("Wide", vec![Arc::new(clip)]) });
            Ok(original)
        })
        .unwrap()
}

fn assert_wide_pattern_preview(app: &VectorcraftApp, original: &vectorcraft_doc::Node) {
    let preview = brush_art_options::edited_def(&fields_of(app));
    // Follow the tile row's edited definition and Node deserialization, rather than just the snapshot.
    let tile: vectorcraft_doc::Node = serde_json::from_value(preview["side"].clone()).unwrap();
    let root = &tile.children().unwrap()[0];
    let mask = root.clipping_path().unwrap();
    let expected_mask = original.clipping_path().unwrap();
    assert_eq!(mask.id, expected_mask.id, "the compound mask still clips the preview tile");
    assert_eq!(mask.kind, expected_mask.kind);
    assert_eq!(root.children().unwrap().last().unwrap().id, original.children().unwrap()[0].id, "the artwork survives behind the mask");
    assert_eq!(original.clipping_path_index(), Some(1), "the fixture's marked mask starts on top");
    assert_eq!(app.session.active().unwrap().doc.patterns[0].art[0].as_ref(), original, "the source retains its original order and mask mark");
}

#[test]
fn pattern_tile_menus_use_document_patterns_and_side_none_keeps_dialog_open() {
    use craft_geom::Rect;

    let mut app = app();
    let original = wide_pattern(&mut app);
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
    assert_wide_pattern_preview(&app, &original);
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

    let mut app = app();
    app.run("shape.rectangle", json!({"x":0,"y":0,"width":20,"height":4})).unwrap();
    let original = wide_pattern(&mut app);
    super::open_new(&mut app, "pattern", None).unwrap();
    let name = fields_of(&app).text("name").unwrap().to_string();
    set(&mut app, json!({"sideTile": "Wide"}));
    assert_wide_pattern_preview(&app, &original);
    confirm(&mut app).unwrap();
    let def = app.run("brush.get", json!({"name":name})).unwrap();
    assert_eq!(def["side_swatch"], "Wide");
    assert_eq!(def["side_frame"], json!(Rect::new(0.0, 0.0, 10.0, 4.0)));
}

/// The name that a new brush starts with has a number when a stored brush that this version can't read has that name,
/// and OK makes the brush under it.
#[test]
fn a_new_brush_is_not_named_like_one_that_cant_be_read() {
    let mut app = app();
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    doc.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!([{"name": "New Bristle Brush", "type": "later"}]));
    super::open_new(&mut app, "bristle", None).unwrap();
    assert_eq!(fields_of(&app).text("name"), Some("New Bristle Brush 2"));
    confirm(&mut app).unwrap();
    assert_eq!(app.run("brush.get", json!({"name": "New Bristle Brush 2"})).unwrap()["type"], "bristle");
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

/// The pictures of a brush's art are made again when a plug-in, whose effect the art can hold, is installed or removed.
#[test]
fn the_pictures_of_a_brushs_art_follow_the_installed_plugins() {
    use vectorcraft_plugins::{registry, steady::steady_plugins, wat as tpl};
    let _steady = steady_plugins();
    let source = ArtSource::of(app().session.active().unwrap());
    let (before, id) = (source.picture_revision(), "test.ui.brush.art");
    let effect = tpl::module(&tpl::manifest(id, "effect", "{}"), tpl::ECHO, "", 1);
    registry::install_bytes(&wat::parse_str(effect).unwrap()).unwrap();
    let installed = source.picture_revision();
    assert!(registry::remove(id));
    assert_ne!(installed, before, "the plug-in is installed");
    assert_ne!(source.picture_revision(), installed, "the plug-in is removed");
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

/// A panel in a window `width` wide with the dialog that `open` opens.
fn dialog_in_window(app: VectorcraftApp, width: f32, open: impl FnOnce(&mut VectorcraftApp)) -> crate::tests::panel_harness::Panel {
    let mut panel = crate::tests::panel_harness::Panel::new(app, draw_hosted_options);
    panel.exact_window(vec2(width, 1200.0));
    open(&mut panel.app());
    for _ in 0..6 {
        panel.advance(0.1);
        panel.frame();
    }
    panel
}

/// The rect of the control of `role` named `name`, which has to show whole.
fn uncut(panel: &crate::tests::panel_harness::Panel, name: &str, role: craft::ui::contract::Role) -> Rect {
    let rect = panel.rect_role(name, role);
    let seen = panel.seen_rect_role(name, role).unwrap_or(Rect::NOTHING);
    assert!((seen.size() - rect.size()).abs().max_elem() < 1.0, "{name}: {seen:?} of {rect:?}");
    rect
}

/// The right edge of the dialog's content: the edge of its last button, which is OK or Cancel by platform.
fn right_edge(panel: &crate::tests::panel_harness::Panel) -> f32 {
    panel.rect("OK").right().max(panel.rect("Cancel").right())
}

/// A field that has the keyboard focus keeps it when the window becomes too narrow for its row.
#[test]
fn typing_in_scale_continues_after_the_window_gets_narrow() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut panel = dialog_in_window(app(), 1200.0, |app| open(app, "Diamonds"));
    panel.click_role("Scale", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.exact_window(vec2(420.0, 1200.0));
    for _ in 0..6 {
        panel.advance(0.1);
        panel.frame();
    }
    panel.type_text("50");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(fields_of(&panel.app()).number("scale"), Some(50.0));
}

/// The controls of a value stand on one line in a wide window and continue on the next line in a narrow window, and
/// the preview keeps its shape in both.
#[test]
fn the_rows_and_the_preview_show_in_full_in_a_wide_and_in_a_narrow_dialog() {
    use craft::ui::contract::Role;

    // The brush, the first and the last control of a row of it, and the ratio of its preview.
    let rows = [
        ("Diamonds", ("Scale", Role::SPIN_BUTTON), ("Scale: Maximum", Role::SPIN_BUTTON), STROKE_SAMPLE),
        ("Tapered Stroke", ("Width", Role::SPIN_BUTTON), ("Width: Maximum", Role::SPIN_BUTTON), STROKE_SAMPLE),
        ("Confetti", ("Size", Role::SPIN_BUTTON), ("Size", Role::COMBO_BOX), STROKE_SAMPLE),
        ("6 pt. Flat", ("Angle:", Role::SPIN_BUTTON), ("Variation:", Role::SPIN_BUTTON), NIB_STROKE_SAMPLE),
    ];
    for (brush, (first, first_role), (last, last_role), (wide, high)) in rows {
        let [open_wide, narrow] = [1200.0, 420.0].map(|window| {
            let panel = dialog_in_window(app(), window, |app| open(app, brush));
            let (first, last) = (uncut(&panel, first, first_role), uncut(&panel, last, last_role));
            let preview = uncut(&panel, "Brush Preview", Role::IMAGE);
            let ratio = preview.width() / preview.height();
            assert!((ratio - f32::from(wide) / f32::from(high)).abs() < 0.05, "{brush} in a window {window} wide: {preview:?}");
            (last.top() >= first.bottom(), preview.width(), right_edge(&panel) - preview.right())
        });
        assert_eq!((open_wide.0, narrow.0), (false, true), "{brush}: whether the last control is on another line");
        assert!(narrow.1 < open_wide.1, "{brush}: {} and {}", narrow.1, open_wide.1);
        assert!(narrow.2.abs() < 1.5, "{brush}: the preview ends {} before the edge of the narrow dialog", narrow.2);
    }
}

/// Each value of a Calligraphic brush has its name before its number, in a wide and in a narrow window.
#[test]
fn the_calligraphic_values_have_their_names_before_them() {
    use craft::ui::contract::Role;

    for window in [1200.0, 420.0] {
        let panel = dialog_in_window(app(), window, |app| open(app, "6 pt. Flat"));
        for name in ["Angle:", "Roundness:", "Size:"] {
            // The colon is a text of its own.
            let runs = panel.painted_runs(name.trim_end_matches(':'));
            let [(caption, clip, false)] = runs[..] else { panic!("{name} in a window {window} wide: {runs:?}") };
            let number = uncut(&panel, name, Role::SPIN_BUTTON);
            assert!(clip.contains_rect(caption), "{name}: {caption:?} in {clip:?}");
            assert!(caption.right() <= number.left(), "{name}: {caption:?} and {number:?}");
            assert!(number.y_range().contains(caption.center().y), "{name}: {caption:?} and {number:?}");
        }
    }
}

/// The help line under a Variation of 0 shows in full and does not widen the dialog, in a wide and in a narrow window.
#[test]
fn the_help_of_a_zero_variation_keeps_the_dialogs_width() {
    let help = tl!("At a Variation of 0, the value does not change.");
    for window in [1200.0, 420.0] {
        let mut panel = dialog_in_window(app(), window, |app| open(app, "6 pt. Flat"));
        assert_eq!(panel.painted(help), []);
        let edge = right_edge(&panel);
        set(&mut panel.app(), json!({"angleMode": "random"}));
        for _ in 0..6 {
            panel.advance(0.1);
            panel.frame();
        }
        let runs = panel.painted_runs(help);
        let [(shown, clip, false)] = runs[..] else { panic!("in a window {window} wide: {runs:?}") };
        assert!(clip.contains_rect(shown), "in a window {window} wide: {shown:?} in {clip:?}");
        assert!((right_edge(&panel) - edge).abs() < 1.0, "in a window {window} wide: {} and {edge}", right_edge(&panel));
    }
}

/// The colors of a brush continue on the next line in a narrow window, with the eyedropper after them.
#[test]
fn many_key_colors_show_in_full_in_a_narrow_dialog() {
    use craft::ui::contract::Role;

    let mut app = app();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let ids: Vec<Value> = (0..12)
        .map(|i| {
            let id = app.run("shape.rectangle", json!({"x": 10 + 20 * i, "y": 40, "width": 15, "height": 20})).unwrap()["id"].clone();
            app.run("paint.setFill", json!({"color": format!("#{:02x}4080", 20 * i)})).unwrap();
            id
        })
        .collect();
    app.run("brush.new", json!({"name": "Many colors", "type": "art", "ids": ids})).unwrap();
    let panel = dialog_in_window(app, 420.0, |app| {
        open(app, "Many colors");
        set(app, json!({"colorization": "hueShift"}));
    });
    let colors = json_colors(&fields_of(&panel.app()));
    assert_eq!(colors.len(), 12);
    let wells: Vec<Rect> = colors.iter().map(|color| panel.rect(&color.to_hex())).collect();
    let dropper = uncut(&panel, "Eyedropper: click the art to sample the key color", Role::BUTTON);
    assert!(dropper.top() >= wells[0].bottom(), "{dropper:?} and {:?}", wells[0]);
    assert!(wells.iter().all(|well| well.right() <= right_edge(&panel)), "{wells:?}");
}

/// The colors that the open dialog offers as the key color.
fn json_colors(fields: &DialogFields) -> Vec<vectorcraft_color::Color> {
    serde_json::from_value(json(fields, "__colors").unwrap().clone()).unwrap()
}

/// New Brush's sample shows in full and keeps its shape.
#[test]
fn the_new_brush_sample_shows_in_full_in_a_wide_and_in_a_narrow_dialog() {
    use craft::ui::contract::Role;

    let [wide, narrow] = [1200.0, 420.0].map(|window| {
        let panel = dialog_in_window(app(), window, |app| drop(app.run("ui.newBrush", json!({})).unwrap()));
        let sample = uncut(&panel, "Brush Preview", Role::IMAGE);
        assert!((sample.width() / sample.height() - 4.0).abs() < 0.05, "in a window {window} wide: {sample:?}");
        (sample.width(), right_edge(&panel) - sample.right())
    });
    assert!(narrow.0 < wide.0, "{narrow:?} and {wide:?}");
    assert!(narrow.1.abs() < 1.5, "the sample ends {} before the edge of the narrow dialog", narrow.1);
}
