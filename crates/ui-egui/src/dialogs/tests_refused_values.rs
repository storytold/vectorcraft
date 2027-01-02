//! `ui.dialog.set` refuses a value that a row the app draws itself cannot use, names what the row takes and keeps the
//! fields of the dialog as they were.

use craft::ui::patterns::form_dialogs::DialogFields;
use serde_json::{Value, json};

use super::row_color::ColorForm;
use super::tests::{app, fields, set, settle};
use super::{color_balance, color_guide_options, path_ops, png_options, saturate};
use crate::VectorcraftApp;
use crate::testing::control_reply;

/// An app with a document and a filled, selected rectangle in it.
fn with_art() -> VectorcraftApp {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 80})).unwrap();
    app.run("paint.setFill", json!({"color": "#cc6666"})).unwrap();
    app
}

/// Sets each of `values` in the open dialog and checks that the reply refuses it, names the field and has the text
/// beside it.
fn refuses(app: &mut VectorcraftApp, values: &[(&str, Value, &str)]) {
    for (field, value, takes) in values {
        let before = fields(app);
        let reply = control_reply(app, "ui.dialog.set", json!({"field": field, "value": value}));
        assert_eq!(reply["ok"], false, "{field} {value}: {reply}");
        let reason = reply["error"].to_string();
        assert!(reason.contains(&format!("`{field}`")) && reason.contains(takes), "{field} {value}: {reason}");
        assert_eq!(fields(app), before, "{field} {value}");
    }
}

/// An app whose open dialog edits a new effect `id`.
fn effect(id: &str) -> VectorcraftApp {
    let mut app = with_art();
    app.run("effect.dialog", json!({"effect": id, "item": null})).unwrap();
    settle(&mut app);
    app
}

#[test]
fn color_edit_sliders_name_their_range() {
    let mut app = with_art();
    color_balance::open(&mut app);
    refuses(&mut app, &[("r", json!(101), "from -100 to 100"), ("r", json!("much"), "from -100 to 100")]);
    set(&mut app, "r", json!(20));

    let mut app = with_art();
    saturate::open(&mut app);
    refuses(&mut app, &[("intensity", json!(-101), "from -100 to 100")]);
}

#[test]
fn adjustment_and_duotone_rows_refuse_values_they_cannot_show() {
    let mut app = effect("adjust.levels");
    refuses(&mut app, &[("inputBlack", json!(256), "from 0 to 255"), ("inputBlack", json!(null), "from 0 to 255")]);

    let mut app = effect("adjust.curves");
    refuses(&mut app, &[("points", json!("0,0 half"), "two or more points"), ("points", json!([[0, 0]]), "two or more points")]);
    set(&mut app, "points", json!("0,0 128,160;255,255"));

    let mut app = effect(vectorcraft_effects::addons::duotone::DUOTONE);
    refuses(
        &mut app,
        &[
            ("__tone", json!(4), "from 0 to 3"),
            ("tones", json!([]), "1 to 4 tones"),
            ("tones", json!([{"color": "reddish"}]), "1 to 4 tones"),
            ("tones", json!([{"color": "#ff000080"}]), "1 to 4 tones"),
            ("tones", json!([{"color": "#ff0000", "active": "yes"}]), "1 to 4 tones"),
            ("tones", json!([{"color": "#ff0000", "curve": [[0, 0], [50]]}]), "1 to 4 tones"),
            ("tones", json!([{"color": "#ff0000", "curve": "not a curve"}]), "1 to 4 tones"),
        ],
    );
    set(&mut app, "tones", json!([{"color": "#ff0000", "active": true, "curve": [[0, 0], [50, 70], [100, 100]]}]));
    assert_eq!(fields(&app)["tones"].as_array().map(Vec::len), Some(4), "the tones not given are added");
}

#[test]
fn curves_need_two_inputs_after_normalization_on_the_effects_scale() {
    let mut app = effect("adjust.curves");
    refuses(&mut app, &[("points", json!([[50, 0], [50, 100]]), "distinct inputs"), ("points", json!("50,0 50.00001,100"), "distinct inputs")]);
    let above_duotone_scale = json!([[110, 0], [140, 100]]);
    set(&mut app, "points", above_duotone_scale.clone());

    let mut app = effect(vectorcraft_effects::addons::duotone::DUOTONE);
    refuses(&mut app, &[("tones", json!([{"color": "#ff0000", "curve": above_duotone_scale}]), "1 to 4 tones")]);
}

#[test]
fn curves_refuse_points_outside_the_scale_or_over_the_limit() {
    use vectorcraft_effects::CURVE_POINT_LIMIT;
    use vectorcraft_effects::addons::duotone::{DUOTONE, MAX_CURVE_POINTS};

    let mut app = effect("adjust.curves");
    let too_many = Value::Array((0..=CURVE_POINT_LIMIT).map(|x| json!([x % CURVE_POINT_LIMIT, 0])).collect());
    refuses(&mut app, &[("points", json!([[0, -1], [255, 255]]), "0 to 255"), ("points", too_many, "0 to 255")]);

    let mut app = effect(DUOTONE);
    let tones = |curve| json!([{"color": "#ff0000", "curve": curve}]);
    let too_many = (0..=MAX_CURVE_POINTS).map(|x| format!("{x},0")).collect::<Vec<_>>().join(" ");
    refuses(&mut app, &[("tones", tones("0,0 100,101"), "1 to 4 tones"), ("tones", tones(too_many.as_str()), "1 to 4 tones")]);
}

#[test]
fn duotone_refuses_a_color_component_too_large_to_store() {
    let mut app = effect(vectorcraft_effects::addons::duotone::DUOTONE);
    let tones = |r: f64| json!([{"color": {"model": "rgb", "r": r, "g": 0, "b": 0}}]);
    set(&mut app, "tones", tones(1.0));
    refuses(&mut app, &[("tones", tones(1e100), "1 to 4 tones")]);
}

#[test]
fn scribble_and_texture_menus_refuse_a_name_they_do_not_list() {
    let mut app = effect("stylize.scribble");
    refuses(&mut app, &[("__scribbleSetting", json!("wobbly"), ""), ("__scribbleSetting", json!(3), "")]);
    let opened = fields(&app);
    let another = vectorcraft_effects::scribble_settings().iter().find(|preset| {
        let values = preset.params.as_object().unwrap();
        values.iter().any(|(key, value)| opened.get(key).is_some_and(|held| held.as_f64() != value.as_f64()))
    });
    set(&mut app, "__scribbleSetting", json!(another.expect("a setting other than the opening one").id));
    assert_ne!(fields(&app), opened, "a setting fills the rows");

    let mut app = effect("texture.texturizer");
    refuses(&mut app, &[("texture", json!("velvet"), ""), ("textureImage", json!("not an image"), "")]);
    set(&mut app, "texture", json!("Loaded"));
    assert_eq!(fields(&app)["texture"], "loaded", "the image can follow in the same call");
}

#[test]
fn a_warp_style_set_from_outside_counts_as_chosen() {
    let mut app = effect("warp.arc");
    refuses(&mut app, &[("style", json!("spiral"), "")]);
    set(&mut app, "style", json!("flag"));
    assert_eq!((&fields(&app)["style"], &fields(&app)["styleChosen"]), (&json!("flag"), &json!(true)));
}

#[test]
fn revolve_and_tip_rows_name_their_range() {
    let mut app = effect("threeD.classicRevolve");
    // The Object page, which has no row for a rotation, then the page that has them.
    for page in ["object", "rotation"] {
        set(&mut app, "__page", json!(page));
        settle(&mut app);
        refuses(&mut app, &[("rotationX", json!(181), "from -180 to 180")]);
    }

    let mut app = with_art();
    app.run("tool.options", json!({"tool": "blobBrush"})).unwrap();
    refuses(
        &mut app,
        &[
            ("roundness", json!(101), "from 0 to 100"),
            ("angleVariation", json!(-1), "from 0 to 180"),
            ("sizeMode", json!("wobble"), ""),
            ("size", json!(0), "from 0.1 to 1000"),
        ],
    );
    set(&mut app, "roundness", json!(0));
}

#[test]
fn three_d_numbers_use_the_same_bounds_off_their_page() {
    let mut app = effect("threeD.classicRevolve");
    refuses(&mut app, &[("perspectiveAngle", json!(161), "from 0 to 160"), ("ambient", json!(101), "from 0 to 100")]);
    set(&mut app, "perspectiveAngle", json!(160));
    set(&mut app, "__page", json!("rotation"));
    settle(&mut app);
    refuses(&mut app, &[("perspectiveAngle", json!(161), ""), ("offset", json!(1001), "from 0 to 1000")]);
}

#[test]
fn selected_light_must_exist_in_modern_and_classic_dialogs() {
    for id in [vectorcraft_effects::REVOLVE, vectorcraft_effects::CLASSIC_REVOLVE] {
        let mut app = effect(id);
        set(&mut app, "__page", json!("lighting"));
        settle(&mut app);
        refuses(&mut app, &[("__light", json!(1), "from 0 to 0")]);
        set(&mut app, "lights", json!([{"intensity": 50}, {"intensity": 60}]));
        set(&mut app, "__light", json!(1));
        refuses(&mut app, &[("__light", json!(2), "from 0 to 1")]);
        assert_eq!(fields(&app)["__light"], 1);
    }
}

#[test]
fn guide_and_grid_counts_name_their_range() {
    let mut app = with_art();
    color_guide_options::open(&mut app);
    refuses(
        &mut app,
        &[("steps", json!(0), "a whole number from 1"), ("steps", json!(2.5), "a whole number"), ("amount", json!(101), "from 0 to 100")],
    );

    let mut app = with_art();
    path_ops::open_split(&mut app);
    refuses(&mut app, &[("rows", json!(501), "from 1 to 500"), ("columns", json!(0), "from 1 to 500"), ("rowGutter", json!(-1), "from 0")]);
    set(&mut app, "rows", json!(3));
    assert_eq!(fields(&app)["rows"], 3);
}

#[test]
fn drawing_export_rows_refuse_a_scale_a_unit_and_pens_they_cannot_write() {
    let mut app = with_art();
    app.run("ui.dxfOptionsDialog", json!({"path": "/out/a.dxf"})).unwrap();
    refuses(&mut app, &[("scale", json!(0), "it takes a number from"), ("unit", json!("cubits"), "")]);

    let mut app = with_art();
    app.run("ui.hpglOptionsDialog", json!({"path": "/out/a.plt"})).unwrap();
    refuses(&mut app, &[("pens", json!([]), "#rrggbb"), ("pens", json!(["red"]), "#rrggbb"), ("pens", json!(["#+f0000"]), "#rrggbb")]);
    set(&mut app, "pens", json!(["#ff0000"]));
    refuses(&mut app, &[("__pens", json!(["#00ff00"]), "read only")]);
    set(&mut app, "pens", Value::Null);
    assert_eq!(fields(&app).get("pens"), Some(&Value::Null));
}

#[test]
fn shape_counts_and_flare_numbers_are_whole_and_within_their_range() {
    for (tool, field, past) in [
        ("rectangularGrid", "rows", 1000),
        ("rectangularGrid", "columns", -1),
        ("polarGrid", "radial", 1000),
        ("ellipse", "anchors", 1),
        ("flare", "rays", 51),
    ] {
        let mut app = app();
        app.run("tool.options", json!({"tool": tool})).unwrap();
        refuses(&mut app, &[(field, json!(past), ""), (field, json!(4.5), "")]);
        set(&mut app, field, json!(5));
        assert_eq!(fields(&app)[field], 5, "{tool}");
    }
}

#[test]
fn the_star_size_dialog_creates_two_point_stars() {
    let mut app = app();
    super::shapes::open(&mut app, "star", Some(super::shapes::Click { at: craft_geom::Point::new(50.0, 50.0), alt: false }));
    set(&mut app, "points", json!(2));
    assert!(super::tests::confirm(&mut app));
    let state = app.session.active().unwrap();
    let star = state.doc.node(state.selection.objects[0]).unwrap();
    assert!(matches!(star.live_shape(), Some(vectorcraft_doc::LiveShape::Star { points: 2, .. })));

    super::shapes::open(&mut app, "star", Some(super::shapes::Click { at: craft_geom::Point::new(50.0, 50.0), alt: false }));
    refuses(&mut app, &[("points", json!(1), "")]);
}

#[test]
fn a_color_menu_takes_its_names_and_any_color() {
    const NAMES: [&str; 2] = ["transparent", "white"];
    let mut fields = DialogFields::new();
    for (value, held) in [
        (json!("White"), "white"),
        (json!("none"), "transparent"),
        (json!("#FF0000"), "#ff0000"),
        (json!({"gray": 0}), "#ffffff"),
        (json!(null), "transparent"),
        (json!([0.0, 0.0, 1.0]), "#0000ff"),
    ] {
        assert_eq!(png_options::set_color_choice(&mut fields, "background", &value, &NAMES, ColorForm::Command), Ok(()), "{value}");
        assert_eq!(fields.text("background"), Some(held), "{value}");
    }
    for value in [json!("mauve"), json!("#ff000080"), json!([0.0, 1.0]), json!(3)] {
        let refusal = png_options::set_color_choice(&mut fields, "background", &value, &NAMES, ColorForm::Command).unwrap_err();
        assert!(refusal.contains("transparent, white"), "{refusal}");
        assert_eq!(fields.text("background"), Some("#0000ff"), "{value}");
    }
}

/// In a working space wider than sRGB, a color menu keeps the numbers of an RGB color that is set from outside. A color
/// of another model becomes the RGB color that shows as it, which a setting that holds text takes as text.
#[test]
fn a_color_menu_keeps_the_numbers_of_an_rgb_color_in_a_wide_space() {
    use vectorcraft_color::{cms, value::color_value};

    let held = |value: &Value, colors: ColorForm| {
        let mut fields = DialogFields::new();
        png_options::set_color_choice(&mut fields, "background", value, &["white"], colors).unwrap();
        super::form::json_of(&[], &fields)["background"].clone()
    };
    let shown = |value: &Value| color_value(value).expect("a color").to_rgba8(1.0);
    let ink = json!({"c": 50, "m": 20, "y": 30, "k": 10});
    let settings = cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
        for colors in [ColorForm::Command, ColorForm::WorkingText] {
            assert_eq!(held(&json!("#2a7b9d"), colors), "#2a7b9d", "{colors:?}");
            assert_eq!(held(&json!([0.2, 0.4, 0.6]), colors), "#336699", "{colors:?}");
        }
        assert_eq!(shown(&held(&ink, ColorForm::Command)), shown(&ink));
        assert!(held(&ink, ColorForm::WorkingText).is_string());
    });
}
