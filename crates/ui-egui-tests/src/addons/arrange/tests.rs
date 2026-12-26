use craft::ui::contract::Role;
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::ZOOM;
use crate::tests::panel_harness::Panel as Harness;
use crate::{VectorcraftApp, menus};

include!("../../../../ui-egui/src/tests/support/addons/arrange/tests.rs");

#[test]
fn real_opacity_edits_drive_validation_confirmation_and_cancel() {
    let (app, a, b) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Randomize Opacity…");
    type_number(&mut panel, "Minimum", "80");
    type_number(&mut panel, "Maximum", "20");
    assert!(!panel.enabled("OK"), "a minimum above the maximum disables confirmation");
    type_number(&mut panel, "Maximum", "80");
    assert!(panel.enabled("OK"));
    panel.click("OK");
    panel.frame();
    let opacity = |panel: &Harness, id| panel.app().session.doc().unwrap().doc.node(id).unwrap().opacity;
    assert!((opacity(&panel, a) - 0.8).abs() < 1e-6 && (opacity(&panel, b) - 0.8).abs() < 1e-6);
    click(&mut panel.app(), "Randomize Opacity…");
    type_number(&mut panel, "Minimum", "25");
    type_number(&mut panel, "Maximum", "25");
    assert!((opacity(&panel, a) - 0.25).abs() < 1e-6);
    panel.click("Cancel");
    panel.frame();
    assert!((opacity(&panel, a) - 0.8).abs() < 1e-6 && (opacity(&panel, b) - 0.8).abs() < 1e-6);
}

/// Set Size of Each's number fields are named Width and Height for assistive technology, and the words stay drawn once,
/// beside their check boxes.
#[test]
fn set_size_of_each_names_its_number_fields() {
    let (app, _, _) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Set Size of Each…");
    panel.frame();
    for side in ["Width", "Height"] {
        assert!(panel.shows_role(side, Role::SPIN_BUTTON), "no number field named {side}");
        let drawn = panel.texts().iter().filter(|(t, _)| t.trim_end_matches(':') == side).count();
        assert_eq!(drawn, 1, "{side} drawn once");
    }
}

#[test]
fn zoom_to_selection_fits_the_selection_in_the_view() {
    let (mut app, _, b) = app();
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(560.0, 460.0));
    app.run("select.set", json!({"ids": [b.0]})).unwrap();
    assert!(menus::enabled(&app, ZOOM));
    // The view fits at once, in the canvas it was laid out in.
    app.run(ZOOM, json!({})).unwrap();
    let (canvas, view) = (app.view().unwrap().rect, app.canvas_view().unwrap());
    let selected = bounds(&app, b);
    let (min, max) =
        (view.to_screen(craft_geom::Point::new(selected.x0, selected.y0)), view.to_screen(craft_geom::Point::new(selected.x1, selected.y1)));
    assert!(canvas.contains(min) && canvas.contains(max), "the selection lies in the canvas");
    assert!((view.to_screen(selected.center()) - canvas.center()).length() < 1.0, "and is centred");
    app.run("select.none", json!({})).unwrap();
    assert!(!menus::enabled(&app, ZOOM));
    assert!(app.run(ZOOM, json!({})).is_err());
}
