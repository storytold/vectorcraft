use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;
use vectorcraft_ui_egui::panels::mockup::show;

use crate::tests::panel_harness::Panel;
use crate::tests::sysclip::blue_png;

/// A photo with a square on it, both selected.
fn photo_and_square() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let png = vectorcraft_format::base64_encode(&blue_png());
    app.run("file.place", json!({"name": "wall.png", "dataBase64": png, "link": false})).unwrap();
    let photo = app.session.active().unwrap().selection.objects[0].0;
    app.run("object.setBounds", json!({"x": 0, "y": 0, "width": 400, "height": 200, "reference": 0})).unwrap();
    let square = app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 100, "height": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [photo, square]})).unwrap();
    app
}

fn info(panel: &Panel) -> Result<Value, String> {
    panel.app().session.execute("object.mockup.info", &json!({})).map_err(|e| e.to_string())
}

#[test]
fn the_panel_makes_a_mockup_turns_its_artwork_and_releases_it() {
    let mut panel = Panel::new(photo_and_square(), show);
    panel.click("Make Mockup");
    assert_eq!(info(&panel).unwrap()["placement"]["rotation"], 0.0);
    panel.type_into("Rotation:", "30");
    let turned = info(&panel).unwrap();
    assert_eq!(turned["placement"]["rotation"], 30.0);
    assert_eq!(turned["placement"]["x"], 50.0, "the other values stay");
    panel.app().run("document.setUnits", json!({"units": "pt"})).unwrap();
    panel.type_into("Top Right X:", "240");
    let corners = info(&panel).unwrap()["corners"].clone();
    assert_eq!(corners, json!([[100.0, 50.0], [240.0, 50.0], [200.0, 150.0], [100.0, 150.0]]));
    panel.click("Release");
    assert!(info(&panel).is_err());
    assert!(panel.shows("Make Mockup"));
}

/// Edit Artwork opens the flat artwork, and Done Editing Artwork selects the Mockup again.
#[test]
fn edit_artwork_selects_the_flat_artwork_and_then_the_mockup() {
    let mut app = photo_and_square();
    let mockup = app.run("object.mockup.make", json!({})).unwrap()["id"].clone();
    let mut panel = Panel::new(app, show);
    let selected = |panel: &Panel| -> Vec<Value> { panel.app().session.active().unwrap().selection.objects.iter().map(|id| json!(id.0)).collect() };
    panel.click("Edit Artwork");
    let made = info(&panel).unwrap();
    assert_eq!(made["editing"], true);
    let inside = selected(&panel);
    assert!(!inside.is_empty() && !inside.contains(&mockup) && !inside.contains(&made["artwork"]), "{inside:?}");
    panel.click("Done Editing Artwork");
    assert_eq!(info(&panel).unwrap()["editing"], false);
    assert_eq!(selected(&panel), [mockup]);
}
