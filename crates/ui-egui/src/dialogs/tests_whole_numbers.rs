//! The dialog fields and opening parameters tested here accept whole numbers with a zero fraction, such as `1.0`.
//! The dialogs keep integers and refuse fractional values.

use serde_json::{Value, json};
use vectorcraft_doc::{CompositeFont, CustomCharSet};

use super::tests::{app as new_app, cancel, confirm, fields, is_open, num, set};
use super::{action_set_options, composite_fonts, edit_selection, graph_data, kinsoku_sets, mojikumi_sets};
use crate::VectorcraftApp;
use crate::testing::control_reply;

/// An app with a document and a selected rectangle in it, and the rectangle's ID.
fn with_art() -> (VectorcraftApp, u64) {
    let mut app = new_app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    (app, id)
}

/// Whether the open dialog takes `value` for `field`.
fn set_reply(app: &mut VectorcraftApp, field: &str, value: &Value) -> bool {
    control_reply(app, "ui.dialog.set", json!({"field": field, "value": value}))["ok"] == true
}

/// Sets `field` of the open dialog to `given`, which the dialog keeps as `kept`, and then to `refused`, which is an error
/// and changes no field.
fn takes(app: &mut VectorcraftApp, field: &str, given: &Value, kept: &Value, refused: &Value) {
    assert!(set_reply(app, field, given), "{field} takes {given}");
    let after = fields(app);
    assert_eq!(&after[field], kept, "{field} {given}");
    assert!(!set_reply(app, field, refused), "{field} refuses {refused}");
    assert_eq!(fields(app), after, "{field} {refused}");
}

#[test]
fn the_row_picked_in_a_list_can_have_a_zero_fraction() {
    let (mut app, _) = with_art();
    for name in ["One", "Two"] {
        app.run("select.save", json!({"name": name})).unwrap();
    }
    edit_selection::open(&mut app).unwrap();
    takes(&mut app, "selected", &json!(1.0), &json!(1), &json!(0.5));

    let mut app = new_app();
    let sets = ["Alpha", "Beta"].map(|name| json!({"name": name, "cannotStart": "、"}));
    app.run(kinsoku_sets::COMMAND, json!({"sets": sets})).unwrap();
    kinsoku_sets::open(&mut app).unwrap();
    takes(&mut app, "selected", &json!(1.0), &json!(1), &json!(0.5));
    takes(&mut app, "selected", &json!(0), &json!(0), &json!(2));

    let mut app = new_app();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Hi", "font": "Inter"})).unwrap();
    crate::find_font::open(&mut app);
    takes(&mut app, "selected", &json!(0.0), &json!(0), &json!(0.5));

    let mut app = new_app();
    action_set_options::open_action(&mut app, 0, 0);
    takes(&mut app, "action", &json!(1.0), &json!(1), &json!(0.5));
    takes(&mut app, "set", &json!(0.0), &json!(0), &json!(0.5));
}

/// A list of Kinsoku sets that ends before the picked set moves the pick to its last set, whose index the field takes.
#[test]
fn replacing_kinsoku_sets_keeps_the_selection_in_range() {
    let mut app = new_app();
    let sets = ["Alpha", "Beta"].map(|name| json!({"name": name, "cannotStart": "、"}));
    app.run(kinsoku_sets::COMMAND, json!({"sets": sets})).unwrap();
    kinsoku_sets::open(&mut app).unwrap();
    set(&mut app, "selected", json!(1));
    assert_eq!(fields(&app)["name"], "Beta");

    set(&mut app, "sets", json!([{"name": "Marks", "cannotStart": "。"}]));
    let after = fields(&app);
    assert_eq!(after["selected"], 0);
    assert_eq!(after["name"], "Marks");
    assert_eq!(after["cannotStart"], "。");
    set(&mut app, "selected", after["selected"].clone());
    let picked = fields(&app);
    assert_eq!(picked["selected"], after["selected"]);
    assert_eq!(picked["name"], after["name"]);
}

/// Composite Fonts picks a font, a custom character set and a character by an index with a zero fraction. It refuses a
/// fraction and an index past the list, and keeps what is picked.
#[test]
fn composite_fonts_picks_by_an_index_with_a_zero_fraction() {
    let font = |name: &str| {
        let mut font = CompositeFont::new(name, "Inter", "Regular");
        font.custom = ["Marks", "Letters"]
            .map(|name| CustomCharSet { characters: "あい".into(), ..CustomCharSet::new(name, font.parts.kanji.clone()) })
            .to_vec();
        font
    };
    let mut app = new_app();
    composite_fonts::open(&mut app).unwrap();
    takes(&mut app, "zoom", &json!(400.0), &json!(400), &json!(100.5));
    assert!(!set_reply(&mut app, "char", &json!(0)), "a font without a custom set has no character to pick");
    set(&mut app, "fonts", json!([font("One"), font("Two")]));
    for (field, name, picked) in [("selected", "name", "Two"), ("set", "setName", "Letters")] {
        takes(&mut app, field, &json!(1.0), &json!(1), &json!(0.5));
        takes(&mut app, field, &json!(1), &json!(1), &json!(2));
        assert_eq!(fields(&app)[name], picked, "{field}");
    }
    takes(&mut app, "char", &json!(1.0), &json!(1), &json!(0.5));
    takes(&mut app, "char", &json!(1), &json!(1), &json!(2));
}

#[test]
fn spacing_sets_take_percentages_with_a_zero_fraction() {
    let mut app = new_app();
    mojikumi_sets::open(&mut app).unwrap();
    let spacing = |desired: Value| json!({"minimum": 0, "desired": desired, "maximum": 100, "priority": 2});
    for (desired, taken) in [(json!(50.0), true), (json!(60.5), false)] {
        let sets = json!([{"name": "Tight", "base": "tsumeGumi", "rules": {"comma": {"lineEnd": spacing(desired.clone())}}}]);
        let reply = control_reply(&mut app, "ui.dialog.set", json!({"field": "sets", "value": sets}));
        assert_eq!(reply["ok"], taken, "{desired}: {reply}");
        assert_eq!(fields(&app)["sets"][0]["rules"]["comma"]["lineEnd"], spacing(json!(50)), "{desired}");
    }
    takes(&mut app, "selected", &json!(0.0), &json!(0), &json!(0.5));
}

/// Graph Data takes a cell and numbers of digits with a zero fraction. It refuses more digits than a column or a number can
/// have.
#[test]
fn graph_data_takes_a_cell_and_digits_with_a_zero_fraction() {
    let mut app = new_app();
    let graph = json!({"type": "column", "x": 0, "y": 0, "width": 150, "height": 150, "csv": "1,2\n3,4"});
    let id = app.run("graph.create", graph).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    graph_data::open(&mut app).unwrap();
    takes(&mut app, "sel", &json!([1.0, 1.0]), &json!([1, 1]), &json!([0, 0.5]));
    takes(&mut app, "width", &json!(9.0), &json!(9), &json!(9.5));
    takes(&mut app, "width", &json!(20), &json!(20), &json!(21));
    takes(&mut app, "widths", &json!([null, 13.0]), &json!([null, 13]), &json!([null, 21]));
    takes(&mut app, "decimals", &json!(2.0), &json!(2), &json!(11));
}

#[test]
fn export_for_screens_takes_asset_and_layer_ids_with_a_zero_fraction() {
    let (mut app, id) = with_art();
    let asset = app.run("assets.add", json!({"ids": [id]})).unwrap()["assets"][0].as_u64().unwrap();
    let layer = app.run("layer.new", json!({})).unwrap()["id"].as_u64().unwrap();
    super::open_export_for_screens(&mut app);
    for (field, id) in [("assets", asset), ("layers", layer)] {
        takes(&mut app, field, &json!([id as f64]), &json!([id]), &json!([0.5]));
    }
}

/// File Info saves a rating that automation gave with a zero fraction. OK refuses a fraction and saves nothing.
#[test]
fn a_rating_with_a_zero_fraction_is_saved() {
    let mut app = new_app();
    app.run("ui.fileInfoDialog", json!({})).unwrap();
    set(&mut app, "rating", json!(4.0));
    assert_eq!(fields(&app)["rating"], json!(4));
    assert!(confirm(&mut app), "OK saves the rating");
    assert_eq!(app.session.active().unwrap().doc.metadata.rating, 4);
    app.run("ui.fileInfoDialog", json!({})).unwrap();
    set(&mut app, "rating", json!(3.5));
    assert!(!confirm(&mut app), "OK refuses a fraction");
    assert_eq!(app.session.active().unwrap().doc.metadata.rating, 4);
}

/// These dialogs take IDs and indexes with a zero fraction and refuse fractional values.
#[test]
fn commands_open_their_dialog_for_ids_and_indexes_with_a_zero_fraction() {
    let (mut app, rect) = with_art();
    let layer = app.run("layer.new", json!({})).unwrap()["id"].as_u64().unwrap();
    let line = app.run("shape.line", json!({"x1": 10, "y1": 150, "x2": 110, "y2": 150})).unwrap()["id"].as_u64().unwrap();
    app.run("stroke.set", json!({"ids": [line], "weight": 10})).unwrap();
    app.run("stroke.widthPoint.set", json!({"id": line, "t": 0.5, "left": 4, "right": 4})).unwrap();
    app.run("select.set", json!({"ids": [rect]})).unwrap();
    let calls = [
        ("ui.layerOptions", json!({"ids": [layer as f64]}), json!({"ids": [0.5]}), "object ids are non-negative integers, not 0.5"),
        (
            "ui.corners",
            json!({"id": rect as f64, "corners": [0.0, 2.0]}),
            json!({"id": rect, "corners": [0.5]}),
            "`corners` must be an array of anchor indices, not [0.5]",
        ),
        ("ui.widthPointEdit", json!({"id": line as f64, "index": 1.0}), json!({"id": line, "index": 0.5}), "no such width point"),
        ("ui.widthPointEdit", json!({"id": line as f64, "indices": [0.0, 1.0]}), json!({"id": line, "indices": [0.5]}), "no such width point"),
        ("ui.colorPicker", json!({"artboard": 0.0}), json!({"artboard": 0.5}), "no such artboard"),
        (
            "ui.recolorDialog",
            json!({"preset": true, "colors": 2.0}),
            json!({"preset": true, "colors": 1.5}),
            "`colors` must be a count of at least 1",
        ),
    ];
    for (command, given, refused, reason) in calls {
        assert_eq!(app.run(command, refused.clone()).unwrap_err(), reason, "{command} {refused}");
        assert!(!is_open(&app), "{command} {refused} opens nothing");
        app.run(command, given.clone()).unwrap_or_else(|e| panic!("{command} {given}: {e}"));
        assert!(is_open(&app), "{command} {given} opens its dialog");
        assert!(cancel(&mut app), "{command} {given}");
    }
    for (command, refused, reason) in [
        ("ui.corners", json!({"id": 0.5, "corners": [0, 2]}), "object ids are non-negative integers, not 0.5"),
        ("ui.widthPointEdit", json!({"id": 0.5, "index": 1}), "give the path `id`"),
        ("ui.widthPointEdit", json!({"id": 0.5, "indices": [0, 1]}), "give the path `id`"),
    ] {
        assert_eq!(app.run(command, refused.clone()).unwrap_err(), reason, "{command} {refused}");
        assert!(!is_open(&app), "{command} {refused} opens nothing");
    }
}

/// The Artboard tool's Rearrange opens for the artboards `indices` lists, also written with a zero fraction. A fraction is
/// an error that opens nothing and moves no artboard.
#[test]
fn rearrange_takes_artboard_indexes_with_a_zero_fraction() {
    let mut app = new_app();
    app.run("file.new", json!({"width": 60, "height": 40, "artboards": 3})).unwrap();
    app.select_tool("artboard");
    let places = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let before = places(&app);
    crate::menus::invoke(&mut app, "artboard.rearrange", json!({"indices": [0, 1.5]}));
    assert!(app.ui.status.contains("`indices` must contain whole numbers"), "{}", app.ui.status);
    assert!(!is_open(&app), "a fraction opens nothing");
    assert_eq!(places(&app), before);
    crate::menus::invoke(&mut app, "artboard.rearrange", json!({"indices": [0.0, 2.0]}));
    assert_eq!(fields(&app)["indices"], json!([0, 2]));
}

/// The effect dialogs edit the applied effect at an `index` and of an appearance row `item` written with a zero fraction.
/// An `index` or `item` that is not a whole number is an error and opens nothing.
#[test]
fn an_effect_index_and_item_with_a_zero_fraction_edit_that_effect() {
    let refusals = [("index", json!(0.5)), ("index", json!(-1)), ("index", json!("0")), ("item", json!(0.5)), ("item", json!("fill"))];
    for (item, given) in [(json!(null), json!(null)), (json!(0), json!(0.0))] {
        let (mut app, _) = with_art();
        app.run("effect.apply", json!({"effect": "adjust.levels", "item": item, "params": {"inputBlack": 20}})).unwrap();
        app.run("effect.dialog", json!({"effect": "adjust.levels", "item": given, "index": 0.0})).unwrap();
        assert!((num(&app, "inputBlack") - 20.0).abs() < 1e-9, "the values of the applied effect, item {item}: {}", fields(&app));

        let (mut app, _) = with_art();
        app.run("svgFilter.define", json!({"xml": r#"<filter id="Shift"><feOffset dx="3"/></filter>"#})).unwrap();
        app.run("svgFilter.apply", json!({"name": "Shift", "item": item})).unwrap();
        for (command, effect) in [("effect.dialog", json!("adjust.levels")), ("ui.svgFilterDialog", json!(null))] {
            for (key, value) in &refusals {
                let mut params = json!({"effect": effect, "item": given, "index": 0.0});
                params[*key] = value.clone();
                let refused = app.run(command, params).unwrap_err();
                assert_eq!(refused, format!("`{key}` must be a whole number of 0 or more"), "{command} {key} {value}");
                assert!(!is_open(&app), "{command} {key} {value} opens nothing");
            }
        }
        for (command, effect) in [("effect.dialog", json!("svg.filter")), ("ui.svgFilterDialog", json!(null))] {
            let refused = app.run(command, json!({"effect": effect, "item": 0.5})).unwrap_err();
            assert_eq!(refused, "`item` must be a whole number of 0 or more", "{command} without an index");
            assert!(!is_open(&app), "{command} without an index opens nothing");
        }
        app.run("ui.svgFilterDialog", json!({"item": given, "index": 0.0})).unwrap();
        assert_eq!(fields(&app)["selected"], "Shift", "the applied filter is picked, item {item}");
    }
}

/// A null effect index lets Add New open with defaults and keep the existing effect when confirmed.
#[test]
fn a_null_effect_index_allows_adding_another_effect() {
    let (mut app, id) = with_art();
    app.run("effect.apply", json!({"effect": "adjust.levels", "params": {"inputBlack": 20}})).unwrap();
    let opened = app.run("effect.dialog", json!({"effect": "adjust.levels", "index": null})).unwrap();
    assert_eq!(opened, json!({"pending": "effectExists"}));
    set(&mut app, "choice", json!("alternate"));
    assert!(confirm(&mut app));
    assert_eq!(fields(&app)["inputBlack"].as_f64(), Some(0.0));

    set(&mut app, "inputBlack", json!(40));
    assert!(confirm(&mut app));
    let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
    let effects: Vec<_> = node.appearance.effects.iter().map(|effect| (effect.id.as_str(), effect.params["inputBlack"].as_f64())).collect();
    assert_eq!(effects, [("adjust.levels", Some(20.0)), ("adjust.levels", Some(40.0))]);
}
