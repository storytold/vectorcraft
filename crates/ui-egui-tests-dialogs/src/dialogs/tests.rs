//! The dialogs the window's dialog host shows, driven through the whole-window frame.

use egui::accesskit::Role;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::*;
use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/dialogs/tests.rs");

pub(super) use crate::testing::windowed as window;

#[test]
fn effect_preview_is_kept_as_one_undo_step() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let before = app.session.doc().unwrap().doc.clone();
    app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap();
    set(&mut app, "preview", json!(true));
    frame(&mut app, vec![]);
    assert!(app.session.in_interaction(), "the preview runs as an interaction");
    assert!(confirm(&mut app));
    assert!(!is_open(&app) && !app.session.in_interaction());
    assert_eq!(app.last_effect.as_ref().map(|e| e.0.as_str()), Some("distort.roughen"));
    assert_ne!(app.session.doc().unwrap().doc, before);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, before);
}

/// A guide that a command from outside adds while a dialog previews is an undo step of its own. The dialog previews again
/// over it, and Cancel takes only the dialog's preview away.
#[test]
fn a_guide_added_during_a_dialogs_preview_survives_its_cancel() {
    let mut app = app();
    let ctx = app.ui_ctx().clone().expect("a window app");
    let square = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [square], "color": "#ff0000"})).unwrap();
    let text = app.run("text.create", json!({"x": 10, "y": 100, "text": "One\nTwo"})).unwrap()["id"].as_u64().unwrap();
    app.run("charStyle.new", json!({"name": "Body", "attrs": {"size": 24.0}})).unwrap();
    app.run("charStyle.apply", json!({"name": "Body", "id": text})).unwrap();
    let previews = |app: &VectorcraftApp| {
        app.session.active().and_then(|state| state.interaction.as_ref()).is_some_and(|interaction| interaction.preview.is_some())
    };
    let gallery = json!([{"filter": "artistic.cutout", "visible": true, "params": {"levels": 3}}]);
    for (art, command, params, field, value) in [
        (square, "effect.dialog", json!({"effect": "distort.roughen"}), "preview", json!(true)),
        (square, "effect.dialog", json!({"effect": "threeD.extrude"}), "preview", json!(true)),
        (square, "ui.effectGalleryDialog", json!({}), "effects", gallery),
        (square, "object.path.offsetPath", json!({}), "preview", json!(true)),
        (square, "object.path.splitIntoGrid", json!({}), "preview", json!(true)),
        (square, "ui.recolorDialog", json!({"colors": ["#00ff00"]}), "preview", json!(true)),
        (text, "ui.bulletsAndNumbering", json!({}), "list", json!("bullet")),
        (text, "ui.charStyleOptions", json!({"name": "Body"}), "size", json!(18)),
    ] {
        app.run("select.set", json!({"ids": [art]})).unwrap();
        let state = app.session.doc().unwrap();
        let (before, steps) = (state.doc.clone(), state.history.undo.len());
        crate::menus::invoke(&mut app, command, params);
        set(&mut app, field, value);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(previews(&app), "{command}: {}", app.ui.status);

        app.run("guide.add", json!({"vertical": true, "pos": 33})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(previews(&app), "{command} previews again: {}", app.ui.status);

        let id = top(&app).0;
        assert!(app.dialogs().expect("a window app").with(|host| host.cancel_by_id(&ctx, id)), "{command}");
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(!is_open(&app) && !app.session.in_interaction(), "{command}");
        let state = app.session.doc().unwrap();
        assert_eq!((state.doc.ruler_guides().len(), state.history.undo.len()), (1, steps + 1), "{command}");
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.doc().unwrap().doc == before, "{command}: the preview left something behind");
    }
}

/// Drop Shadow's Color as text the effect can't draw: the row refuses it as it is set, and the value put in the dialog
/// directly is refused by the engine at OK, which keeps the dialog open, with Preview on or off, and leaves the
/// document and the last effect as they were.
#[test]
fn effect_dialog_refuses_a_color_it_cannot_draw() {
    use craft::ui::patterns::form_dialogs::{FieldValue, HostedParamDialog};
    for preview in [true, false] {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        app.run("effect.dialog", json!({"effect": "stylize.dropShadow"})).unwrap();
        set(&mut app, "preview", json!(preview));
        let (id, ctx) = (top(&app).0, app.ui_ctx().clone().expect("a window app"));
        let host = app.dialogs().expect("a window app");
        assert!(host.with(|h| h.set_json_field(&ctx, id, "color", json!("not-a-color"))).is_err(), "preview {preview}");
        host.with(|h| h.get_mut_by_id::<HostedParamDialog>(id).map(|d| d.set_field("color", FieldValue::from("not-a-color"))))
            .expect("a parameter dialog");
        frame(&mut app, vec![]);
        confirm(&mut app);
        // PLAN: the reason the dialog shows is the framework's row for a refused answer; it is not read here.
        assert!(is_open(&app) && app.last_effect.is_none(), "preview {preview}");
        assert_eq!(app.session.doc().unwrap().doc, before, "preview {preview}");
    }
}

/// Confirming an untouched legacy mode keeps the file's value and does not add an undo step.
/// Choosing a different mode updates the stored value.
#[test]
fn unchanged_effect_dialog_preserves_legacy_blend_modes() {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    let effect = "stylize.dropShadow";
    app.run("effect.apply", json!({"ids": [id], "effect": effect, "item": null})).unwrap();
    for (old_mode, shown_mode) in [(Value::Null, "multiply"), (json!("multipy"), "normal")] {
        app.session.replay("effect.setParams", &json!({"ids": [id], "index": 0, "item": null, "params": {"mode": old_mode}})).unwrap();
        let before = app.session.doc().unwrap().history.undo.len();
        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        settle(&mut app);
        assert_eq!(fields(&app)["mode"], json!(shown_mode));
        assert!(confirm(&mut app));
        let state = app.session.doc().unwrap();
        let n = state.doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        assert_eq!(n.appearance.effects[0].params.get("mode"), Some(&old_mode));
        assert_eq!(state.history.undo.len(), before);

        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        settle(&mut app);
        let ctx = app.ui_ctx().clone().expect("a window app");
        crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.set", json!({"field": "mode", "value": "Screen"}));
        frame(&mut app, vec![]);
        assert!(confirm(&mut app));
        let state = app.session.doc().unwrap();
        let n = state.doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        assert_eq!(n.appearance.effects[0].params["mode"], json!("screen"));
        assert_eq!(state.history.undo.len(), before + 1);
    }
}

/// After File › Document Color Mode, a Drop Shadow's, an Outer Glow's and a Shift to Color's dialog open on the
/// converted color, and OK without editing it keeps the color.
#[test]
fn effect_dialogs_edit_a_color_that_document_color_mode_converted() {
    for effect in ["stylize.dropShadow", "stylize.outerGlow", "adjust.shiftToColor"] {
        let mut app = app();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("effect.apply", json!({"ids": [id], "effect": effect, "item": null, "params": {"color": "#ff0000"}})).unwrap();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        let color = |app: &VectorcraftApp| {
            app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params["color"].clone()
        };
        let converted = color(&app);
        let hex = serde_json::from_value::<vectorcraft_doc::color::Color>(converted.clone())
            .unwrap_or_else(|e| panic!("{effect}: {converted}: {e}"))
            .to_hex();
        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        settle(&mut app);
        // A colour row reads as the framework's `[r, g, b]`.
        // Shift to Color's own colour row keeps the document's colour.
        let shown = fields(&app)["color"].clone();
        let shown_hex = match serde_json::from_value::<[f64; 3]>(shown.clone()) {
            Ok(rgb) => format!("#{:02x}{:02x}{:02x}", (rgb[0] * 255.0).round() as u8, (rgb[1] * 255.0).round() as u8, (rgb[2] * 255.0).round() as u8),
            Err(_) => {
                serde_json::from_value::<vectorcraft_doc::color::Color>(shown.clone()).unwrap_or_else(|e| panic!("{effect}: {shown}: {e}")).to_hex()
            }
        };
        assert_eq!(shown_hex.to_lowercase(), hex.to_lowercase(), "{effect}: {shown}");
        assert!(confirm(&mut app));
        assert_eq!(color(&app), converted, "{effect}");
    }
}

#[test]
fn effect_dialog_applies_to_its_appearance_item() {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("effect.dialog", json!({"effect": "distort.roughen", "item": 1})).unwrap();
    frame(&mut app, vec![]);
    assert!(confirm(&mut app));
    let n = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    assert_eq!(n.appearance.items[1].effects().len(), 1, "the effect goes to the stroke");
    assert!(n.appearance.effects.is_empty() && n.appearance.items[0].effects().is_empty());
}

#[test]
fn scribble_dialog_settings_presets_load_parameters() {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("effect.dialog", json!({"effect": "stylize.scribble"})).unwrap();
    let tight = vectorcraft_effects::scribble_settings().iter().find(|p| p.id == "tight").unwrap();
    for (k, v) in tight.params.as_object().unwrap() {
        set(&mut app, k, v.clone());
    }
    frame(&mut app, vec![]);
    assert_eq!(num(&app, "spacing"), 2.0, "the preset's values read as the preset");
    assert!(confirm(&mut app));
    assert_eq!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params["spacing"].as_f64(), Some(2.0));
}

#[test]
fn the_transform_effect_dialog_has_its_controls_previews_them_and_shows_them_again() {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("effect.dialog", json!({"effect": "distort.transform"})).unwrap();
    settle(&mut app);
    assert!(app.session.in_interaction(), "the preview runs");
    // The options start at the catalog defaults (#885).
    assert_eq!((flag(&app, "objects"), flag(&app, "patterns"), flag(&app, "strokes")), (true, false, false));
    let effect = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].clone();
    // The reference point and Random update the preview.
    set_all(&mut app, [("moveH", json!(30)), ("copies", json!(3)), ("reference", json!(8))]);
    frame(&mut app, vec![]);
    assert_eq!((effect(&app).params["reference"].clone(), effect(&app).params["copies"].clone()), (json!(8), json!(3)));
    set(&mut app, "random", json!(true));
    frame(&mut app, vec![]);
    assert_eq!(effect(&app).params["random"], json!(true));
    // So does Scale Strokes & Effects.
    set(&mut app, "strokes", json!(true));
    frame(&mut app, vec![]);
    assert_eq!(effect(&app).params["strokes"], json!(true));
    assert!(confirm(&mut app));
    assert!(!app.session.in_interaction());
    assert_eq!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects.len(), 1);
    // Editing it from the Appearance panel shows the same values.
    app.run("effect.dialog", json!({"effect": "distort.transform", "index": 0})).unwrap();
    assert_eq!((num(&app, "reference"), num(&app, "copies"), num(&app, "moveH"), flag(&app, "random")), (8.0, 3.0, 30.0, true));
    assert_eq!((flag(&app, "objects"), flag(&app, "strokes")), (true, true));
}

/// The Transform effect's dialog refuses a value its rows cannot hold, and takes a length as text for a distance.
#[test]
fn the_transform_effect_dialog_refuses_values_its_rows_cannot_hold() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("effect.dialog", json!({"effect": "distort.transform"})).unwrap();
    settle(&mut app);
    // Text may have white space around it.
    set_all(&mut app, [("reference", json!(8)), ("moveH", json!("1 in")), ("scaleH", json!("50\n")), ("rotate", json!("\t30"))]);
    for (field, value) in [
        ("reference", json!("bottomRight")),
        ("reference", json!(9)),
        ("reference", json!(4.5)),
        ("moveH", json!("far")),
        ("moveH", json!(2.0e7)),
        ("scaleV", json!(true)),
        ("scaleV", json!("2 in")),
        ("scaleV", json!(100_001)),
        ("rotate", json!("1 in")),
    ] {
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": value}));
        assert_eq!(r["error"], format!("`{field}` can't take {value}"), "{r}");
    }
    // The Scale, Move and Rotate row holds no value of its own.
    let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "transform", "value": 1}));
    assert_eq!(r["error"], "unknown field `transform`", "{r}");
    let kept = ["reference", "moveH", "scaleH", "scaleV", "rotate"].map(|key| num(&app, key));
    assert_eq!(kept, [8.0, 72.0, 50.0, 100.0, 30.0]);
}

/// The names of the sliders and number fields in the window's access tree.
fn slider_and_field_names(app: &mut VectorcraftApp) -> Vec<String> {
    let out = frame(app, vec![]);
    let update = out.platform_output.accesskit_update.expect("an accessibility tree");
    update
        .nodes
        .iter()
        .filter(|(_, node)| matches!(node.role(), Role::TextInput | Role::SpinButton | Role::Slider))
        .filter_map(|(_, node)| node.label())
        .map(str::to_owned)
        .collect()
}

/// Each Scale and Move slider and number field carries its row in its name, so the two Horizontal and two Vertical
/// labels are told apart; the visible labels only describe them.
fn assert_scale_and_move_names(names: &[String]) {
    for name in ["Scale Horizontal:", "Scale Vertical:", "Move Horizontal:", "Move Vertical:"] {
        let count = names.iter().filter(|n| n.as_str() == name).count();
        assert_eq!(count, 2, "a slider and a number field named {name}: {names:?}");
    }
    for bare in ["Horizontal:", "Vertical:"] {
        assert!(!names.iter().any(|n| n == bare), "no control named only {bare}: {names:?}");
    }
}

/// Effect > Distort & Transform > Transform names its Scale and Move controls by their row.
#[test]
fn the_transform_effect_names_scale_and_move_controls_by_their_row() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("effect.dialog", json!({"effect": "distort.transform"})).unwrap();
    settle(&mut app);
    assert_scale_and_move_names(&slider_and_field_names(&mut app));
}

/// Object > Transform > Transform Each shares the rows, and so the names.
#[test]
fn transform_each_names_scale_and_move_controls_by_their_row() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    open_each(&mut app, false);
    settle(&mut app);
    assert_scale_and_move_names(&slider_and_field_names(&mut app));
}

/// Transform Each opened by its menu item, on Absolute when `absolute` (as it was last confirmed).
fn open_each(app: &mut VectorcraftApp, absolute: bool) {
    if absolute {
        let ctx = app.ui_ctx().clone().expect("a window app");
        let mut kept = craft::ui::patterns::form_dialogs::DialogFields::new();
        kept.set("relative", false);
        craft::ui::runtime::memory::set_saved_value(&ctx, &super::transform_each::EACH_KEY, Some(kept));
    }
    crate::menus::invoke(app, "object.transformEach", json!({}));
}

/// The Scale section's Relative and Absolute modes: Absolute shows the width and height the selected objects share, OK
/// sends `relative: false` with the sizes typed, and Relative keeps its own percentages.
#[test]
fn transform_each_switches_between_relative_and_absolute_scale() {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    open_each(&mut app, false);
    settle(&mut app);
    assert_eq!(fields(&app)["relative"], json!(true), "Relative at first");
    assert_eq!((num(&app, "scaleH"), num(&app, "scaleV")), (100.0, 100.0));
    set(&mut app, "relative", json!(false));
    assert_eq!((fields(&app)["relative"].clone(), num(&app, "absH"), num(&app, "absV")), (json!(false), 60.0, 20.0), "the size the rectangle has");
    // Exact sizes: 40 × 30 pt about the centre, as Absolute takes them.
    set_all(&mut app, [("absH", json!(40)), ("absV", json!(30))]);
    assert!(confirm(&mut app));
    let b = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    assert_eq!((b.x0, b.y0, b.x1, b.y1), (20.0, 5.0, 60.0, 35.0));
    let (cmd, p) = app.session.journal.last().unwrap();
    assert_eq!((cmd.as_str(), &p["relative"], &p["scaleH"], &p["scaleV"]), ("object.transformEach", &json!(false), &json!(40.0), &json!(30.0)));
    // The dialog opens on Absolute again, with the size the objects have now; Relative keeps its own percentages.
    open_each(&mut app, false);
    settle(&mut app);
    assert_eq!(
        (fields(&app)["relative"].clone(), num(&app, "absH"), num(&app, "absV")),
        (json!(false), 40.0, 30.0),
        "Absolute is kept, at the size they have"
    );
    set(&mut app, "relative", json!(true));
    assert_eq!(
        (fields(&app)["relative"].clone(), num(&app, "scaleH"), num(&app, "scaleV")),
        (json!(true), 100.0, 100.0),
        "the percentages are the dialog's own"
    );
}

/// Switching to Absolute with Preview on shows the size the objects have without the preview, not the size it has scaled
/// them to.
#[test]
fn transform_each_switching_to_absolute_ignores_the_preview() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    open_each(&mut app, false);
    settle(&mut app);
    set_all(&mut app, [("scaleH", json!(50)), ("preview", json!(true))]);
    frame(&mut app, vec![]);
    let width = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].geometric_bounds().unwrap().width();
    assert_eq!(width(&app), 30.0, "the preview scaled it");
    set(&mut app, "relative", json!(false));
    frame(&mut app, vec![]);
    assert_eq!((fields(&app)["relative"].clone(), num(&app, "absH"), num(&app, "absV")), (json!(false), 60.0, 20.0), "the size before the preview");
}

/// `ui.dialog.set` switching to Absolute shows the size the objects share, and the Absolute sizes a request sets after the
/// mode stay as set.
#[test]
fn transform_each_control_set_of_relative_keeps_the_sizes_after_it() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    open_each(&mut app, false);
    set(&mut app, "relative", json!(false));
    assert_eq!((num(&app, "absH"), num(&app, "absV")), (60.0, 20.0), "the size the rectangle has");
    set_all(&mut app, [("absH", json!(40)), ("absV", json!(30))]);
    assert_eq!((fields(&app)["relative"].clone(), num(&app, "absH"), num(&app, "absV")), (json!(false), 40.0, 30.0));
}

/// With the link on, switching to Absolute keeps the proportions the fields then show, and a scale set over the control
/// channel follows the link as a typed one does.
#[test]
fn transform_each_scale_link_follows_a_mode_switch_and_control_sets() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    open_each(&mut app, false);
    set_all(&mut app, [("__constrain", json!(true)), ("relative", json!(false))]);
    assert_eq!((num(&app, "absH"), num(&app, "absV")), (60.0, 20.0), "the size the rectangle has");
    // The link keeps the 3 : 1 the fields show: 30 wide is 10 high.
    set(&mut app, "absH", json!(30));
    assert_eq!((num(&app, "absH"), num(&app, "absV")), (30.0, 10.0));
}

/// Absolute reads the size the selected objects share, not the bounds of the selection: two rectangles of the same size
/// show it, and a size typed makes every object that size.
#[test]
fn transform_each_absolute_shows_the_size_the_objects_share() {
    let mut app = app();
    for x in [10, 120] {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 60, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    open_each(&mut app, false);
    set(&mut app, "relative", json!(false));
    assert_eq!((num(&app, "absH"), num(&app, "absV")), (60.0, 20.0), "not the 170 pt the two together span");
}

/// Each object is measured by its own box, rotated with it: rotated circles of one size
/// read as that size, though their axis-aligned bounds differ by a hair (a rotated Bezier circle's bounding box runs
/// slightly larger than the circle).
#[test]
fn transform_each_absolute_measures_each_object_its_own_way() {
    let mut app = app();
    app.run("document.setUnits", json!({"units": "millimeters"})).unwrap();
    let size = 11.8 * 72.0 / 25.4;
    for (x, angle) in [(10.0, 0.0), (100.0, 30.0)] {
        let id = app.run("shape.ellipse", json!({"x": x, "y": 10, "width": size, "height": size})).unwrap()["id"].as_u64().unwrap();
        if angle != 0.0 {
            app.run("select.none", json!({})).unwrap();
            app.run("select.add", json!({"ids": [id]})).unwrap();
            app.run("object.rotate", json!({"angle": angle})).unwrap();
        }
    }
    app.run("select.all", json!({})).unwrap();
    open_each(&mut app, true);
    assert_eq!((num(&app, "absH"), num(&app, "absV")), (size, size), "11.8 mm each");
}

/// Objects of different sizes read "Mixed", and a size typed sets every one of them to it.
#[test]
fn transform_each_absolute_reads_mixed_and_sets_every_object() {
    let mut app = app();
    let small = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let large = app.run("shape.rectangle", json!({"x": 120, "y": 10, "width": 40, "height": 80})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    // The dialog opens in Absolute, as it was last confirmed.
    open_each(&mut app, true);
    settle(&mut app);
    assert_eq!((field(&app, "absH"), field(&app, "absV")), (None, None), "no size they share");
    // A width set sets every object to it, and the side left Mixed keeps its size.
    set(&mut app, "absH", json!(50));
    assert!(confirm(&mut app));
    assert!(!is_open(&app));
    let size = |id: u64| app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    assert_eq!((size(small).width(), size(small).height()), (50.0, 20.0));
    assert_eq!((size(large).width(), size(large).height()), (50.0, 80.0));
}

/// A line's height of 0 reads Mixed, as the command refuses a scale of 0: the dialog can still move or rotate it, and
/// typing a height sets it.
#[test]
fn transform_each_absolute_reads_mixed_for_a_side_of_zero() {
    let mut app = app();
    let id = app.run("path.create", json!({"anchors": [{"x": 10, "y": 50}, {"x": 110, "y": 50}], "closed": false})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    open_each(&mut app, true);
    assert_eq!((num(&app, "absH"), field(&app, "absV")), (100.0, None), "its width, and Mixed for its height");
    set(&mut app, "moveH", json!(10));
    assert!(confirm(&mut app));
    let b = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    assert_eq!((b.x0, b.y0, b.x1), (20.0, 50.0, 120.0));
}

/// `ui.dialog.set` takes an Absolute size as text in a unit ("10 mm"), as the dialog's fields do, and reaches the fields
/// while they read Mixed.
#[test]
fn transform_each_control_set_takes_a_size_in_units() {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("shape.rectangle", json!({"x": 120, "y": 10, "width": 40, "height": 80})).unwrap();
    app.run("select.all", json!({})).unwrap();
    open_each(&mut app, true);
    assert_eq!(field(&app, "absH"), None, "Mixed");
    set(&mut app, "absH", json!("10 mm"));
    assert!((num(&app, "absH") - 10.0 * 72.0 / 25.4).abs() < 1e-6, "the unit reader gives points: {}", num(&app, "absH"));
    assert!(confirm(&mut app));
    let b = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    assert!((b.width() - 10.0 * 72.0 / 25.4).abs() < 1e-6, "10 mm wide: {}", b.width());
}

/// Absolute measures the objects the command transforms: a compound path's member stands for its compound, so the size
/// shown is the compound's.
#[test]
fn transform_each_absolute_measures_the_compound_a_member_stands_for() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap();
    let inner = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("object.compoundPath.make", json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("select.add", json!({"ids": [inner]})).unwrap();
    open_each(&mut app, true);
    assert_eq!((num(&app, "absH"), num(&app, "absV")), (100.0, 100.0), "the compound's size, not the member's");
}

/// Leaving a Transform Each number field on text that is not a number cancels the typing, and the field goes back to
/// the value it had before it.
#[test]
fn a_canceled_transform_each_number_restores_the_value_before_it() {
    use craft::ui::contract::Role as Control;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    open_each(&mut panel.app(), false);
    panel.frame();
    let state = |panel: &Panel| fields(&panel.app());
    for name in ["Scale Horizontal:", "Move Vertical:", "Angle:"] {
        let before = state(&panel);
        panel.click_role(name, Control::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("30");
        assert_ne!(state(&panel), before, "typing into {name} proposes a value");
        panel.type_text("x");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert!(is_open(&panel.app()), "leaving {name} keeps the dialog open");
        assert_eq!(state(&panel), before, "leaving {name} on text that is not a number restores it");
    }
}

/// The Transform effect's Scale fields keep a fraction of a percent: the field shows it, the dialog holds it and the
/// applied effect scales by it (#11123).
#[test]
fn the_transform_effect_scale_keeps_a_fraction_of_a_percent() {
    use craft::ui::contract::Role as Control;

    use crate::tests::panel_harness::Panel;

    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("effect.dialog", json!({"effect": "distort.transform"})).unwrap();
    panel.frame();
    type_scale(&mut panel, "Scale Horizontal:", "99.8");
    type_scale(&mut panel, "Scale Vertical:", "50.25");
    assert_eq!(panel.value_role("Scale Horizontal:", Control::SPIN_BUTTON).as_deref(), Some("99.8%"));
    assert_eq!(panel.value_role("Scale Vertical:", Control::SPIN_BUTTON).as_deref(), Some("50.25%"));
    let held = fields(&panel.app());
    assert_eq!((held["scaleH"].as_f64(), held["scaleV"].as_f64()), (Some(99.8), Some(50.25)));
    panel.click("OK");
    panel.frame();
    let app = panel.app();
    assert!(!is_open(&app), "OK closes the dialog");
    let params = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params;
    assert_eq!((params["scaleH"].as_f64(), params["scaleV"].as_f64()), (Some(99.8), Some(50.25)));
}

/// Object > Transform > Transform Each's Scale fields keep a fraction of a percent, as the Transform effect's do.
#[test]
fn transform_each_scale_keeps_a_fraction_of_a_percent() {
    use craft::ui::contract::Role as Control;

    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    open_each(&mut panel.app(), false);
    panel.frame();
    type_scale(&mut panel, "Scale Horizontal:", "99.8");
    assert_eq!(panel.value_role("Scale Horizontal:", Control::SPIN_BUTTON).as_deref(), Some("99.8%"));
    assert_eq!(num(&panel.app(), "scaleH"), 99.8);
}

/// Free Distort's corners, set on the dialog, preview and apply as one undo step. The drag of a handle and the arrow keys
/// that move it are the transform box's (its own trials).
#[test]
fn free_distort_drags_one_corner_and_previews_it() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let before = app.session.doc().unwrap().doc.clone();
    app.run("effect.dialog", json!({"effect": "distort.freeDistort"})).unwrap();
    settle(&mut app);
    let want = json!([[0.0, 0.0], [1.15, 0.1], [1.0, 1.0], [-0.01, 1.1]]);
    set(&mut app, "corners", want.clone());
    frame(&mut app, vec![]);
    assert_eq!(free_distort_corners(&app), (want.clone(), want.clone()), "the preview follows the corners");
    assert!(confirm(&mut app));
    assert!(!is_open(&app) && !app.session.in_interaction());
    let s = app.session.active().unwrap();
    assert_eq!(s.doc.node(s.selection.objects[0]).unwrap().appearance.effects[0].params["corners"], want);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, before, "one undo step");
}

/// The id of the last object drawn on the first layer: the group a grid dialog made.
fn last_group(app: &VectorcraftApp) -> vectorcraft_doc::Node {
    vectorcraft_doc::Node::clone(app.session.doc().unwrap().doc.layers[0].children().unwrap().last().unwrap())
}

#[test]
fn polar_grid_shared_canvas_click_defaults_units_counts_and_history() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = app();
    app.select_tool("polarGrid");
    app.run("tool.setOption", json!({"tool": "polarGrid", "values": {"concentric": 2, "radial": 3}})).unwrap();
    let before = app.session.doc().unwrap().doc.clone();
    let undo = app.session.doc().unwrap().history.undo.len();
    for kind in [PointerKind::Down, PointerKind::Up] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, 30.0, 40.0), Default::default());
    }
    assert!(is_open(&app), "a canvas click opens the grid form");
    let f = fields(&app);
    assert_eq!((&f["width"], &f["height"]), (&json!(100.0), &json!(100.0)), "100 pt");
    assert_eq!((&f["concentric"], &f["radial"]), (&json!(2), &json!(3)));
    // 25.4 mm and 0.5 in, in points: the rows take numbers.
    set_all(&mut app, [("width", json!(72.0)), ("height", json!(36.0))]);
    assert!(confirm(&mut app));
    assert!(!is_open(&app));
    let group = last_group(&app);
    let children = group.children().unwrap();
    assert_eq!(children.len(), 6);
    assert_eq!(children.iter().filter(|n| n.path_data().unwrap().is_closed()).count(), 3);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
    let made = app.session.doc().unwrap().doc.clone();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, before);
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, made);
}

/// Part of gap G11: an Arc tool click opens its options at the pointer; OK draws an arc there.
#[test]
fn arc_click_opens_options_and_ok_draws() {
    use vectorcraft_doc::NodeKind;
    let mut app = app();
    open_tool_dialog(&mut app, "arc", json!({"x": 100.0, "y": 50.0}));
    let f = fields(&app);
    assert!(f.get("lengthX").is_some() && f.get("lengthY").is_some());
    assert!(confirm(&mut app));
    let n = last_group(&app);
    assert!(matches!(n.kind, NodeKind::Path { .. }));
    let pd = n.path_data().unwrap();
    let a0 = pd.subpaths[0].anchors[0].p;
    let a1 = pd.subpaths[0].anchors[1].p;
    assert!((a0.x - 100.0).abs() < 1e-6 && (a0.y - 50.0).abs() < 1e-6);
    assert!((a1.x - 200.0).abs() < 1e-6 && (a1.y - 150.0).abs() < 1e-6);
}

#[test]
fn polar_grid_shared_cancel_reopen_zero_counts_and_failed_creation() {
    let mut app = app();
    app.run("tool.setOption", json!({"tool": "polarGrid", "values": {"concentric": 2, "radial": 3}})).unwrap();
    let before = app.session.doc().unwrap().doc.clone();
    open_tool_dialog(&mut app, "polarGrid", json!({"x": 10, "y": 20}));
    set(&mut app, "concentric", json!(8));
    cancel(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, before);
    open_tool_dialog(&mut app, "polarGrid", json!({"x": 10, "y": 20}));
    assert_eq!(fields(&app)["concentric"], json!(2), "Cancel discards and the dialog reopens from the saved values");
    set_all(&mut app, [("concentric", json!(0)), ("radial", json!(0))]);
    assert!(confirm(&mut app));
    let group = last_group(&app);
    assert_eq!(group.children().unwrap().len(), 1);
    assert!(group.children().unwrap()[0].path_data().unwrap().is_closed());
    open_tool_dialog(&mut app, "polarGrid", json!({"x": 10, "y": 20}));
    assert_eq!(fields(&app)["radial"], json!(0));
    cancel(&mut app);
    // A creation the locked layer refuses keeps the dialog open and saves nothing.
    let layer = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.setProps", json!({"ids": [layer.0], "locked": true})).unwrap();
    let options = app.session.tool_options_of("polarGrid");
    let before = app.session.doc().unwrap().doc.clone();
    open_tool_dialog(&mut app, "polarGrid", json!({"x": 10, "y": 20}));
    set(&mut app, "radial", json!(9));
    confirm(&mut app);
    assert!(is_open(&app));
    assert_eq!(app.session.tool_options_of("polarGrid"), options);
    assert_eq!(app.session.doc().unwrap().doc, before);
}

/// Color Halftone's Max Radius is in pixels of the raster effects resolution whatever the document's units (#3260): in a
/// document in centimetres a value still commits as pixels, within the documented 4 to 127 px: the row refuses a value
/// outside them as it is set (the framework's `FieldRefusal::Rejects`) and keeps the one it had.
#[test]
fn color_halftones_max_radius_stays_in_pixels_whatever_the_units() {
    for (typed, applied) in [(10.0, Some(10.0)), (2.0, None), (500.0, None), (4.5, Some(4.5))] {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        app.run("document.setup", json!({"units": "Centimeters"})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("effect.dialog", json!({"effect": "pixelate.colorHalftone"})).unwrap();
        settle(&mut app);
        let before = field(&app, "maxRadius");
        let (id, ctx) = (top(&app).0, app.ui_ctx().clone().expect("a window app"));
        let set = app.dialogs().expect("a window app").with(|host| host.set_json_field(&ctx, id, "maxRadius", json!(typed)));
        assert_eq!(set.is_ok(), applied.is_some(), "{typed}: {set:?}");
        assert_eq!(field(&app, "maxRadius"), applied.or(before), "{typed}");
    }
}

/// The transform, selection and Type on a Path tools' `tool.options` open dialogs whose `key` its params text names.
#[test]
fn tool_options_opens_the_dialog_keys_its_params_text_names() {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == "tool.options").expect("registered").3;
    let plain = doc.replace('`', "");
    assert!(plain.contains("key in ui.inspect"), "the params text must say the dialog names are the `key` in ui.inspect");
    let field = clause(&plain, "returned dialog field holds ", &['.']);
    // The `dialog` value the params text gives for `tool`: "<values> for <tools>" pairs, where <values> names the tool
    // itself (with <tools> a phrase rather than a `|` list of tool ids, and every value in the transform group) or one
    // value for every tool in <tools>.
    let documented_dialog = |tool: &str| -> Option<String> {
        let mut mappings = field.split(", ").map(|part| part.trim_start_matches("and ")).filter_map(|part| {
            let (values, tools) = part.split_once(" for ")?;
            if tools.contains(' ') && values.split('|').any(|v| v == tool) {
                Some(tool.to_string())
            } else if tools.split('|').any(|t| t == tool) {
                Some(values.to_string())
            } else {
                None
            }
        });
        let mapping = mappings.next();
        assert!(mappings.next().is_none(), "{tool}: the params text gives more than one `dialog` mapping");
        mapping
    };
    let groups = ["rotate|scale|reflect|shear", "selection|directSelection|groupSelection|sharedPoints", "typeOnPath|verticalTypeOnPath"];
    let checked: Vec<&str> = groups.iter().flat_map(|g| g.split('|')).collect();
    let mut named_tools = Vec::new();
    for part in field.split(", ").map(|part| part.trim_start_matches("and ")) {
        let (values, tools) = part.split_once(" for ").unwrap_or_else(|| panic!("`{part}` pairs no dialog value with tools"));
        let named = if tools.contains(' ') {
            // test-lint: allow all-unguarded a split always gives at least one value, and an empty one is no tool
            assert!(values.split('|').all(|value| groups[0].split('|').any(|tool| tool == value)), "`{part}` names a non-transform tool");
            values
        } else {
            tools
        };
        for tool in named.split('|') {
            assert!(checked.contains(&tool), "the params text gives a `dialog` value for {tool}, which this test does not check");
            assert!(!named_tools.contains(&tool), "{tool}: the params text gives more than one `dialog` mapping");
            named_tools.push(tool);
        }
    }
    for group in groups {
        let documented = clause(doc, &format!("{group} → "), &[';']);
        let keys: Vec<&str> = documented.split('`').skip(1).step_by(2).collect();
        let tools: Vec<&str> = group.split('|').collect();
        assert!(keys.len() == 1 || keys.len() == tools.len(), "{group}: the params text must pair tools with dialog keys");
        for (index, tool) in tools.into_iter().enumerate() {
            let expected = keys[if keys.len() == 1 { 0 } else { index }];
            let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let path = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap()["id"].as_u64().unwrap();
            if tool.ends_with("OnPath") {
                let text = app.session.execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Along"})).unwrap();
                app.session.execute("select.set", &json!({"ids": [text["id"]]})).unwrap();
            }
            let response = app.run("tool.options", json!({"tool": tool})).unwrap_or_else(|e| panic!("{tool}: {e}"));
            let expected_dialog =
                documented_dialog(tool).unwrap_or_else(|| panic!("{tool}: the params text does not say which `dialog` its response holds"));
            assert_eq!(response["dialog"], expected_dialog.as_str(), "{tool}: its response names a `dialog` other than the params text's");
            settle(&mut app);
            let keys = dialog_keys(&app);
            let key = keys.last().unwrap_or_else(|| panic!("{tool} opens no dialog"));
            assert_eq!(key, expected, "{tool}: its dialog key differs from the params text");
            assert!(doc.contains(&format!("`{key}`")), "{tool} opens `{key}`, which the tool.options params text does not name");
        }
    }
}
