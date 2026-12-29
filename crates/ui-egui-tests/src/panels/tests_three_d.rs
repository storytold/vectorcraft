//! The 3D and Materials panel drawn headless: its Window menu entry, the object types applying or
//! changing a 3D effect, the dialogs' controls for the applied effect, and one undo step for a
//! drag or a typed value.
#![allow(clippy::unwrap_used, clippy::panic)]

use serde_json::json;
use vectorcraft_engine::Session;

use super::show;
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/panels/three_d/tests.rs");

/// The Bevel heading's Reset sets every bevel setting back to its default on each selected Extrude &
/// Bevel, as one undo step, and leaves Depth and the rotation as each effect has them. With every
/// bevel setting at its default it is off and records nothing.
#[test]
fn the_bevel_reset_restores_only_the_bevel_settings_of_each_selected_effect() {
    use crate::panels::tests_appearance::click;
    let mut app = app();
    let bevelled = json!({"bevel": "rounded", "bevelWidth": 9.0, "bevelHeight": 6.0, "bevelRepeat": 3, "bevelSpace": 20.0, "bevelInside": true, "bevelBothSides": true, "depth": 70.0, "rotationX": 15.0});
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": bevelled})).unwrap();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"bevel": "cove", "bevelWidth": 2.0, "depth": 30.0}}))
        .unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let nodes = controls(&mut app, &ctx);
    let reset = named(&nodes, "Reset");
    assert!(!reset.is_disabled(), "changed bevel settings turn Reset on");
    let at = reset.bounds().map(|r| egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)).unwrap();
    let history = undo_len(&app);
    click(&ctx, &mut app, at, show);
    assert_eq!(undo_len(&app), history + 1, "one undo step for both objects");
    let defaults = vectorcraft_effects::default_params("threeD.extrude").unwrap();
    let merged = |app: &VectorcraftApp, id: u64| {
        let params = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params.clone();
        vectorcraft_effects::merged_params("threeD.extrude", &params)
    };
    for id in [a, b] {
        for key in ["bevel", "bevelWidth", "bevelHeight", "bevelRepeat", "bevelSpace", "bevelInside", "bevelBothSides"] {
            // A whole number the panel wrote is a JSON integer: the same number as the default's.
            let (got, want) = (&merged(&app, id)[key], &defaults[key]);
            assert!(got == want || got.as_f64().is_some_and(|v| Some(v) == want.as_f64()), "{key} of {id}: {got} for {want}");
        }
    }
    assert_eq!((merged(&app, a)["depth"].as_f64(), merged(&app, b)["depth"].as_f64()), (Some(70.0), Some(30.0)));
    assert_eq!(merged(&app, a)["rotationX"], 15.0);
    let nodes = controls(&mut app, &ctx);
    assert!(named(&nodes, "Reset").is_disabled(), "every bevel setting at its default: Reset is off");
    let history = undo_len(&app);
    click(&ctx, &mut app, at, show);
    assert_eq!(undo_len(&app), history, "an unavailable Reset records nothing");
}

/// Commands can delete the selected graphic and store other art under its name before the panel is
/// drawn again, as while it is closed. That art starts unselected.
#[test]
fn a_graphic_replaced_between_two_frames_starts_unselected() {
    let mut app = app();
    app.run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0));
    panel.frame();
    panel.click("Logo");
    assert!(panel.enabled("Delete Graphic"));
    // An edit that leaves the graphic alone keeps it selected.
    panel.app().run("threeD.addGraphic", json!({"name": "Badge"})).unwrap();
    panel.frame();
    assert!(panel.enabled("Delete Graphic"), "Logo is still selected");
    panel.app().run("symbol.delete", json!({"name": "Logo"})).unwrap();
    panel.app().run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    panel.frame();
    assert_eq!(symbols(&panel.app()), ["Badge", "Logo"]);
    assert!(!panel.enabled("Delete Graphic"), "the new Logo is not the graphic that was selected");
    // Undo takes a graphic away as well.
    panel.click("Logo");
    assert!(panel.enabled("Delete Graphic"));
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    panel.frame();
    assert_eq!(symbols(&panel.app()), ["Badge", "Logo"]);
    assert!(!panel.enabled("Delete Graphic"), "the Logo added after Undo is not the graphic that was selected");
}

#[test]
fn switching_documents_dismisses_a_graphics_context_menu() {
    use craft::ui::contract::Role;

    let mut app = app();
    app.run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0));
    panel.frame();
    panel.secondary_click("Logo");
    assert!(panel.shows_role("Delete Graphic", Role::MENU_ITEM));
    panel.app().run("window.previousDocument", json!({})).unwrap();
    panel.frame();
    panel.frame();
    assert_eq!(symbols(&panel.app()), ["Logo"]);
    assert!(!panel.shows_role("Delete Graphic", Role::MENU_ITEM), "the menu was opened on another document's graphic");
}
