//! Headless frames of every panel the Window menu opens: each control a screen reader reaches has a name, and each
//! control that takes a value reports it.

use serde_json::json;

use super::tests_appearance::{app_with_rect, run};
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

/// A document with one selected rectangle, in a canvas view the Navigator panel shows.
fn rectangle() -> VectorcraftApp {
    let mut app = app_with_rect();
    if let Some(view) = app.view_mut() {
        view.rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(460.0, 260.0));
    }
    app
}

/// A document with selected point type, which the type panels edit.
fn type_selected() -> VectorcraftApp {
    let mut app = rectangle();
    let id = run(&mut app, "text.create", json!({"x": 20, "y": 150, "text": "Ab", "size": 20}))["id"].clone();
    run(&mut app, "select.set", json!({ "ids": [id] }));
    app
}

/// The rectangle made into a pattern tile, in pattern editing mode, which the Pattern Options panel edits.
fn pattern_editing() -> VectorcraftApp {
    let mut app = rectangle();
    app.run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20})).unwrap_or_else(|e| panic!("object.pattern.make: {e}"));
    app
}

/// The rectangle laid on a photo as a selected Mockup, which the Mockup panel edits.
fn mockup() -> VectorcraftApp {
    let mut app = rectangle();
    let selected = |app: &VectorcraftApp| app.session.active().unwrap().selection.objects[0].0;
    let artwork = selected(&app);
    let png = vectorcraft_format::base64_encode(&crate::testing::clipboard::blue_png());
    run(&mut app, "file.place", json!({"name": "wall.png", "dataBase64": png, "link": false}));
    let photo = selected(&app);
    run(&mut app, "object.setBounds", json!({"x": 0, "y": 0, "width": 400, "height": 200, "reference": 0}));
    run(&mut app, "select.set", json!({ "ids": [photo, artwork] }));
    run(&mut app, "object.mockup.make", json!({}));
    app
}

/// A scene's name, the app it builds, and the one panel it is for or `None` for every panel.
type Scene = (&'static str, fn() -> VectorcraftApp, Option<&'static str>);

/// What each panel is shown over. The color panels show no color for a selected Mockup, so their sliders have no value to
/// report: that scene is for the Mockup panel alone.
const SCENES: [Scene; 4] = [
    ("rectangle", rectangle, None),
    ("type", type_selected, None),
    ("pattern editing", pattern_editing, None),
    ("mockup", mockup, Some(super::mockup::ID)),
];

#[test]
fn every_panel_names_its_controls_and_reports_their_values() {
    let mut found = Vec::new();
    let mut without_controls: Vec<&str> = crate::state::all_panels().map(|(id, _)| id).collect();
    for (scene, app, only) in SCENES {
        for (id, _) in crate::state::all_panels().filter(|(id, _)| only.is_none_or(|only| only == *id)) {
            let mut app = app();
            // This panel shows its controls once a job has read the font list, which these frames do not wait for.
            #[cfg(not(target_arch = "wasm32"))]
            if id == super::FONTS_ID {
                super::fonts::tests::open_sample(&mut app);
            }
            // This one shows its controls to a person who is signed in.
            #[cfg(not(target_arch = "wasm32"))]
            if id == crate::artcraft_generate::ID {
                crate::artcraft_generate::open_sample(&mut app);
            }
            let mut panel = Panel::showing(app, move |app, ui| crate::dock::panel_body(app, ui, id));
            panel.frame();
            found.extend(panel.unannounced().into_iter().map(|problem| format!("{id} ({scene}): {problem}")));
            if panel.controls() > 0 {
                without_controls.retain(|other| *other != id);
            }
        }
    }
    assert!(found.is_empty(), "controls a screen reader cannot announce in full:\n{}", found.join("\n"));
    assert!(without_controls.is_empty(), "panels that showed no control in any scene, so none of theirs was checked: {without_controls:?}");
}
