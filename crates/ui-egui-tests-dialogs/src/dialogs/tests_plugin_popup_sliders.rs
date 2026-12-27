//! Popup presentation uses the shared native field/slider through real offscreen dialog input.

use super::*;
use crate::tests::panel_harness::Panel;
use craft::ui::contract::Role;
use vectorcraft_ui_egui::testing::steps::AppSteps;

fn popup_dialog(id: &str, mut spec: Value, expected: Value) -> (Panel, usize) {
    spec["widget"] = json!("popupSlider");
    spec["label"] = json!("Amount");
    let manifest = json!({"id": id, "name": "Popup Test", "version": "1", "kind": "filter", "api": 5, "params": {"amount": spec}});
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;
    let square = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[50,0]},{"p":[50,50]},{"p":[0,50]}]}]}}]}"#;
    let needle = format!(r#""amount":{}"#, expected.as_f64().unwrap());
    let wasm = wat::parse_str(tpl::when_given_else(&manifest.to_string(), tpl::Given::Params, &needle, triangle, square)).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let undo = app.session.doc().unwrap().history.undo.len();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.app().run("plugin.dialog", json!({"id": id})).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.shows("Amount"), "the accepted parameter really has a rendered field");
    assert!(!panel.shows_role("Amount", Role::SLIDER), "a floating popup presentation has no permanently visible inline track");
    (panel, undo)
}

fn open_popup(panel: &mut Panel) {
    panel.click("Amount");
    panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
    assert!(panel.shows_role("Amount", Role::SLIDER), "Alt+Down opens the native labelled slider");
}

fn close_popup(panel: &mut Panel) {
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(panel.app().any_dialog_open(), "Enter in the popup must not accept the parameter dialog");
    assert!(!panel.shows_role("Amount", Role::SLIDER), "Enter closes the floating track");
}

fn drag_and_accept(id: &str, spec: Value, expected: Value) {
    let (mut panel, undo) = popup_dialog(id, spec, expected.clone());
    open_popup(&mut panel);
    let rect = panel.rect_role("Amount", Role::SLIDER);
    panel.drag_hold_between(rect.center(), egui::pos2(rect.right() + 40.0, rect.center().y));
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo, "a held parameter preview is not an undo step");
    panel.release();
    close_popup(&mut panel);
    panel.frame();
    panel.frame();
    assert_eq!(fields(&panel.app())["amount"], expected, "the bounded committed value reaches the dialog model");
    assert_eq!(paths_width(&panel.app()), Some(30.0), "the module really received that value for its preview");
    panel.click("OK");
    panel.frame();
    panel.frame();
    assert!(!panel.app().any_dialog_open());
    assert_eq!(paths_width(&panel.app()), Some(30.0), "the actual filter run uses the edited value");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo + 1, "accepting the entire interaction is one undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(paths_width(&panel.app()), None, "Undo restores the document before its preview");
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// Opening, dragging, closing and accepting a popup is one bounded floating-point filter edit.
#[test]
fn number_popup_drag_previews_and_accepts_as_one_undo_step() {
    drag_and_accept("test.ui.popup.number", json!({"type": "number", "min": 0.25, "max": 7.25, "default": 2.25}), json!(7.25));
}

/// The same popup interaction keeps an integer parameter whole and within its original bounds.
#[test]
fn integer_popup_drag_passes_a_whole_bounded_value() {
    drag_and_accept("test.ui.popup.int", json!({"type": "int", "min": 1, "max": 20, "default": 4}), json!(20));
}

/// Text keeps fractional precision independently of the large-range track's whole-number increment.
#[test]
fn floating_popup_keeps_fractional_typing_on_a_whole_step_track() {
    let id = "test.ui.popup.typed";
    let (mut panel, undo) = popup_dialog(id, json!({"type": "number", "min": 0, "max": 100, "default": 12.345}), json!(54.321));
    panel.click("Amount");
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("54.321");
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
    panel.frame();
    assert_eq!(fields(&panel.app())["amount"].as_f64(), Some(54.321), "committing text does not snap it to the track's step");
    assert_eq!(paths_width(&panel.app()), Some(30.0), "the exact typed fraction reaches the real preview");
    panel.click("OK");
    panel.frame();
    panel.frame();
    assert_eq!(paths_width(&panel.app()), Some(30.0));
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo + 1);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// Cancel restores the original document even after a floating slider preview changed the art.
#[test]
fn cancel_after_popup_preview_restores_the_document_without_undo() {
    let id = "test.ui.popup.cancel";
    let (mut panel, undo) = popup_dialog(id, json!({"type": "number", "min": 0.25, "max": 7.25, "default": 2.25}), json!(7.25));
    open_popup(&mut panel);
    let rect = panel.rect_role("Amount", Role::SLIDER);
    panel.drag_hold_between(rect.center(), egui::pos2(rect.right() + 40.0, rect.center().y));
    panel.release();
    close_popup(&mut panel);
    panel.frame();
    panel.frame();
    assert_eq!(paths_width(&panel.app()), Some(30.0), "the popup really changed the preview before cancellation");
    panel.click("Cancel");
    panel.frame();
    panel.frame();
    assert!(!panel.app().any_dialog_open());
    assert_eq!(paths_width(&panel.app()), None, "cancelling discards the entire live preview");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}
