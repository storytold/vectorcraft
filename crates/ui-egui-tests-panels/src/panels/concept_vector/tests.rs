//! The Concept to Vector panel drawn headless: its routes (Window, Object, the context menu,
//! Properties and the Control bar), why it can't run, the style limit, the disabled prompt,
//! Generate at once and off the UI thread, Cancel, and Insert Selected as one undo step.

use serde_json::json;
use vectorcraft_engine::Session;

use super::{ID, OPEN, generate, insert, show};
use crate::tests_labels::painted_text;
use crate::tests_removeanchors::{at, click_control, control_frame, has, properties_frame};
use crate::{VectorcraftApp, menus};

include!("../../../../ui-egui/src/tests/support/panels/concept_vector/tests.rs");

#[test]
fn the_panel_is_registered_with_a_bundled_icon_and_opens_from_window() {
    let row = crate::state::ICON_PANELS.iter().find(|(id, ..)| *id == ID).expect("registered");
    assert_eq!(row.1, "Concept to Vector");
    crate::icons::register();
    assert!(craft::ui::primitives::has_icon(&craft::behavior::IconId::new(row.2)), "{}", row.2);
    let mut app = app();
    let item = menus::menu_entries(&app).into_iter().find(|e| e.path == ["Window", "Images"] && e.label == "Concept to Vector").expect("Window item");
    let (id, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(&mut app, &id, p);
    assert!(crate::panel_docking::showing(&app.ui, ID));
}

/// Object › Concept to Vector… and the context menu need one image (or Image Trace object) that is
/// shown and unlocked; without one the Object item is disabled, the context menu leaves it out and
/// the command says why.
#[test]
fn object_and_context_menus_open_it_for_one_image_only() {
    let mut app = app();
    let object = |app: &VectorcraftApp| {
        menus::menu_entries(app).into_iter().find(|e| e.path == ["Object"] && e.label == "Concept to Vector…").expect("Object item")
    };
    let in_context = |app: &VectorcraftApp| menus::context_entries(app).iter().any(|e| e.label == "Concept to Vector…");
    assert!(object(&app).enabled && in_context(&app));
    let item = object(&app);
    let (id, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(&mut app, &id, p);
    assert!(crate::panel_docking::showing(&app.ui, ID), "{}", app.ui.status);

    app.run("object.lock", json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert!(!object(&app).enabled && !in_context(&app));
    let e = app.run(OPEN, json!({})).unwrap_err();
    assert!(e.contains("select one image or an unexpanded Image Trace object"), "{e}");

    app.run("object.unlockAll", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 250, "y": 200, "width": 20, "height": 20})).unwrap();
    assert!(!object(&app).enabled && !in_context(&app), "a rectangle is not a source");
    app.run("select.all", json!({})).unwrap();
    assert!(!object(&app).enabled, "two objects are not one source");
}

/// Properties' Quick Actions and the Control bar offer it for a selected image, and the Control
/// bar's button opens the panel.
#[test]
fn properties_and_the_control_bar_offer_it() {
    let mut app = app();
    assert!(has(&properties_frame(&mut app, 280.0), "Concept to Vector"));
    let ctx = crate::testing::ui_context();
    let bar = control_frame(&mut app, &ctx, vec![]);
    click_control(&mut app, &ctx, at(&bar, "Concept to Vector"));
    assert!(crate::panel_docking::showing(&app.ui, ID), "{}", app.ui.status);
}

/// The panel says its styles are offline Image Trace styles, disables the prompt, allows 1 to 8
/// styles, and shows why it can't run with nothing to use.
#[test]
fn the_panel_shows_offline_styles_a_disabled_prompt_and_why_it_cannot_run() {
    let mut app = app();
    let text = painted_text(&mut app, show);
    // The provider's first and last styles stand for the check box of each.
    let shown = [
        "Offline Image Trace styles, made on this computer",
        "Offline styles do not use prompts",
        "Outline",
        "Gray Tones",
        "Detail",
        "5 / 8",
        "Generate",
    ];
    for s in shown {
        assert!(text.contains(s), "{s}: {text}");
    }
    app.run("select.none", json!({})).unwrap();
    let text = painted_text(&mut app, show);
    assert!(text.contains("select one image or an unexpanded Image Trace object"), "{text}");
}

/// The results show only while the document they were made in is the active one: in another
/// document neither they nor Insert Selected show, and they show again on going back.
#[test]
fn results_show_only_in_the_document_they_were_made_in() {
    let mut app = app();
    generate(&mut app).unwrap();
    assert!(painted_text(&mut app, show).contains("Insert Selected"));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let text = painted_text(&mut app, show);
    assert!(!text.contains("Insert Selected"), "{text}");
    assert!(app.concept_runs.job().is_some(), "the job is kept");
    assert!(app.session.set_active(0));
    assert!(painted_text(&mut app, show).contains("Insert Selected"));
}

/// Insert Selected after the image moved: the job no longer applies, and nothing changes.
#[test]
fn insert_after_the_image_moved_changes_nothing() {
    let mut app = app();
    generate(&mut app).unwrap();
    app.run("object.transform", json!({"matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    let (steps, roots) = (undo_steps(&app), root_count(&app));
    let e = insert(&mut app).unwrap_err();
    assert!(e.contains("no longer applies"), "{e}");
    assert_eq!((undo_steps(&app), root_count(&app)), (steps, roots));
}
