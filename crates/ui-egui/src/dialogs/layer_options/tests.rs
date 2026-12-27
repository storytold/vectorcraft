use super::*;
use crate::VectorcraftApp;
use craft::ui::contract::Props as _;
use craft::ui::dialog::{DialogId, HeldOk};
use serde_json::{Value, json};
use vectorcraft_doc::{LayerColor, Node, NodeId, NodeKind};
use vectorcraft_engine::Session;

include!("../../tests/support/dialogs/layer_options/tests.rs");

/// The command and params OK would run for the open dialog.
fn current_params(app: &VectorcraftApp) -> Value {
    app.dialogs().unwrap().with(|host| params(&host.get::<LayerOptionsDialog>().unwrap().value).1)
}

/// A refused batch marks no field as set, so OK writes none.
#[test]
fn a_refused_batch_marks_no_field_as_set() {
    let mut app = app();
    app.run("ui.layerOptions", json!({})).unwrap();
    crate::dialogs::batch::refused_in::<LayerOptionsDialog>(&app, &[("name", json!("Sky")), ("color", json!(5))]);
    let set = app.dialogs().unwrap().with(|host| host.get::<LayerOptionsDialog>().map(|d| d.value.set.clone()));
    assert_eq!(set, Some(Vec::new()));
}

/// Leaving the Dim Images percentage on text that is not a number cancels the typing: the field goes back to the
/// percentage it had before it, and for several layers OK still leaves each layer's own percentage alone.
#[test]
fn a_canceled_dim_percentage_restores_it_and_sends_nothing_for_several_layers() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for many in [false, true] {
        let mut app = app();
        app.run("layer.new", json!({})).unwrap();
        let ids: Vec<u64> = app.session.active().unwrap().doc.layers.iter().map(|l| l.id.0).collect();
        for (id, percent) in ids.iter().zip([30, 70]) {
            app.run("layer.setProps", json!({"ids": [id], "dimImages": percent})).unwrap();
        }
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 900.0));
        let edited = if many { ids.clone() } else { vec![ids[0]] };
        panel.app().run("ui.layerOptions", json!({"ids": edited})).unwrap();
        panel.frame();
        let state = |panel: &Panel| {
            let app = panel.app();
            (fields(&app), current_params(&app))
        };
        let before = state(&panel);
        panel.click_role("Dim Images to:", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("45");
        assert_ne!(state(&panel).0, before.0, "typing proposes a percentage");
        panel.type_text("x");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert!(panel.app().any_dialog_open(), "leaving the field keeps the dialog open");
        assert_eq!(state(&panel), before, "leaving the field on text that is not a number restores the percentage, several layers: {many}");
    }
}

/// An outside percentage replaces a running edit and stays marked for every layer on OK.
#[test]
fn an_outside_dim_percentage_survives_a_running_edit() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut app = app();
    app.run("layer.new", json!({})).unwrap();
    let ids: Vec<u64> = app.session.active().unwrap().doc.layers.iter().map(|l| l.id.0).collect();
    for (id, percent) in ids.iter().zip([30, 70]) {
        app.run("layer.setProps", json!({"ids": [id], "dimImages": percent})).unwrap();
    }
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(800.0, 900.0));
    panel.app().run("ui.layerOptions", json!({"ids": ids})).unwrap();
    panel.frame();
    panel.click_role("Dim Images to:", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("45");
    set(&mut panel.app(), "dimPercent", json!(60));
    let assigned = current_params(&panel.app());
    panel.frame();
    assert_eq!(current_params(&panel.app()), assigned, "the host's percentage stays marked after cancellation");
    ok(&mut panel.app());
    for id in ids {
        assert!(matches!(layer(&panel.app(), NodeId(id)).kind, NodeKind::Layer { dim_images: Some(60), .. }), "OK applies the host's percentage");
    }
}

#[test]
fn layer_options_and_new_layers_follow_their_document() {
    for (command, arguments) in [("ui.layerOptions", json!({})), ("ui.newLayer", json!({})), ("ui.newLayer", json!({"sublayer": true}))] {
        let mut app = app();
        let source_id = app.session.active().unwrap().doc.layers[0].id;
        app.run("file.new", json!({"width": 160, "height": 160})).unwrap();
        let destination_id = app.session.active().unwrap().doc.layers[0].id;
        assert_eq!(destination_id, source_id, "the two documents reuse a layer ID");
        let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
        activate(&mut app, 0);
        app.run(command, arguments).unwrap();
        set(&mut app, "name", json!("Source Draft"));
        let ctx = app.ui_ctx.clone().unwrap();
        let dialog = open_id(&app);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog));

        let layers = |app: &VectorcraftApp| {
            let mut names = vec![];
            app.session.active().unwrap().doc.walk(|node| {
                if node.is_layer() {
                    names.push(node.display_name());
                }
            });
            names
        };
        activate(&mut app, 1);
        let before = layers(&app);
        let b_undo = app.session.active().unwrap().history.undo.len();
        pump(&mut app, &ctx);
        assert_eq!(layers(&app), before, "the destination's layers stay unchanged for {command}");
        assert_eq!(app.session.active().unwrap().history.undo.len(), b_undo);
        assert!(matches!(app.dialogs().unwrap().with(|host| host.held_state(dialog)), Some(HeldOk::Refused(_))));

        activate(&mut app, 0);
        let a_undo = app.session.active().unwrap().history.undo.len();
        ok(&mut app);
        assert!(!app.any_dialog_open());
        assert!(layers(&app).iter().any(|name| name == "Source Draft"));
        assert_eq!(app.session.active().unwrap().history.undo.len(), a_undo + 1);
    }
}

/// Two layers with different options, the first plain and the second green, locked, in
/// outline view and dimmed to 30%.
fn two_layers(app: &mut VectorcraftApp) -> (NodeId, NodeId) {
    let first = app.session.doc().unwrap().doc.layers[0].id;
    let p = json!({"color": "#00ff00", "locked": true, "preview": false, "dimImages": 30});
    let second = NodeId(app.session.execute("layer.new", &p).unwrap()["id"].as_u64().unwrap());
    app.run("ui.layerOptions", json!({"ids": [first.0, second.0]})).unwrap();
    (first, second)
}

fn layer(app: &VectorcraftApp, id: NodeId) -> Node {
    app.session.doc().unwrap().doc.node(id).unwrap().clone()
}

/// A setting set to the first layer's own value still goes to every layer.
#[test]
fn layer_options_for_several_layers_send_only_the_settings_set() {
    let mut app = app();
    let (first, second) = two_layers(&mut app);
    set(&mut app, "printable", json!(false));
    set(&mut app, "color", json!("Light Blue"));
    assert_eq!(current_params(&app), json!({"printable": false, "color": "Light Blue", "ids": [first.0, second.0]}));
    ok(&mut app);
    let (a, b) = (layer(&app, first), layer(&app, second));
    assert!(matches!(a.kind, NodeKind::Layer { color: LayerColor::Preset(0), printable: false, preview: true, dim_images: None, .. }));
    assert!(!a.locked);
    let NodeKind::Layer { color, printable, preview, dim_images, .. } = b.kind else { panic!("not a layer") };
    assert_eq!((color, printable, preview, dim_images, b.locked), (LayerColor::Preset(0), false, false, Some(30), true));
}

/// Template locks and dims to 50% each layer whose Template it changes; a Dim Images
/// percentage set as well goes to every layer.
#[test]
fn template_for_several_layers_leaves_lock_and_dimming_to_each_layer() {
    let mut app = app();
    let (first, second) = two_layers(&mut app);
    app.run("layer.setProps", json!({"ids": [second.0], "template": true, "dimImages": 30})).unwrap();
    app.run("ui.layerOptions", json!({"ids": [first.0, second.0]})).unwrap();
    set(&mut app, "template", json!(true));
    assert_eq!(current_params(&app), json!({"template": true, "ids": [first.0, second.0]}));
    ok(&mut app);
    let (a, b) = (layer(&app, first), layer(&app, second));
    assert!(a.is_template() && a.locked && matches!(a.kind, NodeKind::Layer { dim_images: Some(50), .. }));
    assert!(b.is_template() && b.locked && matches!(b.kind, NodeKind::Layer { dim_images: Some(30), .. }));
    // The first layer is dimmed to 50% now; 50% set again goes to both.
    app.run("ui.layerOptions", json!({"ids": [first.0, second.0]})).unwrap();
    set(&mut app, "dimPercent", json!(50));
    assert_eq!(current_params(&app), json!({"dimImages": 50.0, "ids": [first.0, second.0]}));
    ok(&mut app);
    assert!(matches!(layer(&app, second).kind, NodeKind::Layer { dim_images: Some(50), .. }));
    // A percentage set while Dim Images is off is sent once Dim Images is on.
    app.run("layer.setProps", json!({"ids": [first.0], "template": false, "dimImages": false})).unwrap();
    app.run("ui.layerOptions", json!({"ids": [first.0, second.0]})).unwrap();
    set(&mut app, "dimPercent", json!(20));
    assert_eq!(current_params(&app), json!({"ids": [first.0, second.0]}));
    set(&mut app, "dimImages", json!(true));
    assert_eq!(current_params(&app), json!({"dimImages": 20.0, "ids": [first.0, second.0]}));
}

/// A percentage set while Dim Images is off is sent when Template turns Dim Images on.
#[test]
fn a_percentage_set_before_template_turns_dimming_on_goes_to_every_layer() {
    let mut app = app();
    let (first, second) = two_layers(&mut app);
    set(&mut app, "dimPercent", json!(20));
    set(&mut app, "template", json!(true));
    assert_eq!(current_params(&app), json!({"template": true, "dimImages": 20.0, "ids": [first.0, second.0]}));
    ok(&mut app);
    for id in [first, second] {
        assert!(matches!(layer(&app, id).kind, NodeKind::Layer { template: true, dim_images: Some(20), .. }));
    }
}

/// Template set through `ui.dialog.set` locks and dims as its checkbox does, and set back it
/// shows the first layer's Lock and Dim Images again and sends neither.
#[test]
fn template_set_and_set_back_leaves_lock_and_dimming_alone() {
    let mut app = app();
    let (first, second) = two_layers(&mut app);
    app.run("layer.setProps", json!({"ids": [first.0], "locked": true})).unwrap();
    app.run("ui.layerOptions", json!({"ids": [first.0, second.0]})).unwrap();
    set(&mut app, "template", json!(true));
    let f = fields(&app);
    assert!(f["locked"] == json!(true) && f["dimImages"] == json!(true));
    assert_eq!(current_params(&app), json!({"template": true, "ids": [first.0, second.0]}));
    set(&mut app, "template", json!(false));
    let f = fields(&app);
    assert!(f["locked"] == json!(true) && f["dimImages"] == json!(false));
    assert_eq!(current_params(&app), json!({"template": false, "ids": [first.0, second.0]}));
    ok(&mut app);
    assert!(layer(&app, first).locked && layer(&app, second).locked);
    assert!(matches!(layer(&app, second).kind, NodeKind::Layer { dim_images: Some(30), .. }));
}

/// Template turned on shows the 50% that `layer.setProps` dims each new template to, and
/// turned back off shows the first layer's own percentage again.
#[test]
fn template_shows_the_percentage_it_dims_to() {
    let mut app = app();
    let (first, second) = two_layers(&mut app);
    app.run("layer.setProps", json!({"ids": [first.0], "dimImages": 30})).unwrap();
    app.run("ui.layerOptions", json!({"ids": [first.0, second.0]})).unwrap();
    set(&mut app, "template", json!(true));
    assert_eq!(fields(&app)["dimPercent"].as_f64(), Some(50.0));
    set(&mut app, "template", json!(false));
    let f = fields(&app);
    assert_eq!(f["dimImages"], json!(true));
    assert_eq!(f["dimPercent"].as_f64(), Some(30.0));
    assert_eq!(current_params(&app), json!({"template": false, "ids": [first.0, second.0]}));
    set(&mut app, "template", json!(true));
    ok(&mut app);
    assert!(matches!(layer(&app, first).kind, NodeKind::Layer { template: true, dim_images: Some(50), .. }));
}

/// A percentage set while Dim Images is on stays sent when Template is then set on and off,
/// since Template leaves Dim Images on.
#[test]
fn a_percentage_typed_before_template_goes_to_every_layer() {
    let mut app = app();
    let (first, second) = two_layers(&mut app);
    app.run("layer.setProps", json!({"ids": [first.0], "dimImages": 30})).unwrap();
    app.run("ui.layerOptions", json!({"ids": [first.0, second.0]})).unwrap();
    set(&mut app, "dimPercent", json!(40));
    set(&mut app, "template", json!(true));
    assert_eq!(current_params(&app), json!({"template": true, "dimImages": 40.0, "ids": [first.0, second.0]}));
    // Template off again shows the first layer's Dim Images, on, and the percentage still
    // goes to every layer.
    set(&mut app, "template", json!(false));
    assert_eq!(current_params(&app), json!({"template": false, "dimImages": 40.0, "ids": [first.0, second.0]}));
}

/// A Dim Images set in the dialog stays as set when Template is set after it, so
/// `ui.dialog.set` gives the same result in either order. Template still locks the layers.
#[test]
fn template_keeps_dim_images_that_was_set() {
    for dim_first in [true, false] {
        let mut app = app();
        let (first, second) = two_layers(&mut app);
        if dim_first {
            set(&mut app, "dimImages", json!(false));
            set(&mut app, "template", json!(true));
        } else {
            set(&mut app, "template", json!(true));
            set(&mut app, "dimImages", json!(false));
        }
        let f = fields(&app);
        assert!(f["template"] == json!(true) && f["locked"] == json!(true) && f["dimImages"] == json!(false), "dim first: {dim_first}");
        assert_eq!(current_params(&app), json!({"template": true, "dimImages": false, "ids": [first.0, second.0]}), "dim first: {dim_first}");
        ok(&mut app);
        for id in [first, second] {
            let n = layer(&app, id);
            assert!(n.locked && matches!(n.kind, NodeKind::Layer { template: true, dim_images: None, .. }), "{id:?}, dim first: {dim_first}");
        }
    }
}

#[test]
fn new_layer_options_make_a_layer_and_objects_get_name_show_and_lock() {
    let mut app = app();
    app.run("ui.newLayer", json!({})).unwrap();
    assert_eq!(fields(&app)["name"], json!("Layer 2"));
    set(&mut app, "name", json!("Ink"));
    // Template locks the layer and takes Lock out of the dialog's reach.
    set(&mut app, "locked", json!(true));
    set(&mut app, "template", json!(true));
    assert!(try_set(&mut app, "locked", json!(false)).is_err());
    ok(&mut app);
    let d = &app.session.doc().unwrap().doc;
    let top = d.layers.last().unwrap();
    assert_eq!(top.display_name(), "Ink");
    assert!(top.is_template() && top.locked);
    // An object's row: Name, Show and Lock.
    app.session.execute("layer.setCurrent", &json!({"id": app.session.doc().unwrap().doc.layers[0].id.0})).unwrap();
    let rect = app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("ui.layerOptions", json!({"id": rect})).unwrap();
    assert_eq!(fields(&app)["layer"], json!(false));
    assert!(try_set(&mut app, "template", json!(true)).is_err(), "an object has no Template");
    set(&mut app, "name", json!("Box"));
    set(&mut app, "locked", json!(true));
    assert_eq!(current_params(&app)["template"], Value::Null);
    ok(&mut app);
    let n = app.session.doc().unwrap().doc.node(NodeId(rect)).unwrap().clone();
    assert_eq!((n.display_name(), n.locked), ("Box".to_string(), true));
}

/// `ui.layerOptions` and `ui.newLayer` open the dialog whose `key` their params text names, as `ui.inspect`
/// lists it.
#[test]
fn layer_options_params_text_names_the_dialog_key_ui_inspect_lists() {
    for (command, arguments) in [("ui.layerOptions", json!({})), ("ui.newLayer", json!({})), ("ui.newLayer", json!({"sublayer": true}))] {
        let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == command).expect("registered").3;
        let mut app = app();
        app.run(command, arguments).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let ui = crate::control::inspect(&app, &ctx);
        let key = ui["dialogs"].as_array().and_then(|d| d.last()).and_then(|d| d["key"].as_str()).expect("a dialog with a key");
        assert_eq!(key, KEY);
        assert!(doc.contains(&format!("dialog `{key}`")), "{command} opens `{key}`, which its params text does not name");
    }
}
