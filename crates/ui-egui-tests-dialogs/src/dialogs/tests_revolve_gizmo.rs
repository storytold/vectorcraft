//! Pointer gestures drive the real gizmo through the 3D dialog's host: the canvas frame runs `revolve_gizmo::show`,
//! the dialog's pump previews the fields, and Escape is the edit stream's cancel.

use super::*;
use crate::dialogs::three_d::tests_support::ThreeD;
use craft::ui::dialog::{HeldOk, StackDialog};
use egui::{Key, Modifiers};
use serde_json::Value;
use vectorcraft_effects::EXTRUDE;
use vectorcraft_engine::Session;

include!("../../../ui-egui/src/tests/support/dialogs/revolve_gizmo/tests.rs");

fn refused(h: &ThreeD) -> Option<String> {
    match three_d::with_fields(&mut h.app(), |d| d.held_state()).flatten() {
        Some(HeldOk::Refused(reason)) => Some(reason.as_str().to_owned()),
        _ => None,
    }
}

fn an_image() -> Vec<(&'static str, Value)> {
    let data = vectorcraft_format::base64_encode(&crate::tests_sysclip::blue_png());
    vec![("file.place", json!({"name": "blue.png", "dataBase64": data, "link": false, "at": [150, 150]}))]
}

/// #6140: on an object a 3D effect can't take, the dialog says why, and OK, which could only fail, is off.
#[test]
fn a_refused_3d_effect_says_why_and_turns_ok_off() {
    let mut h = dialog(EXTRUDE, &an_image(), true);
    let reason = refused(&h).expect("the dialog is refused");
    assert!(!reason.is_empty());
    assert!(!reason.contains("effect.apply"), "the reason is written without the command's id");
    h.fixture.key(Key::Enter, Modifiers::NONE);
    h.settle();
    assert!(is_open(&h));
}

/// With Preview off, nothing has previewed the effect: the pump still finds the refusal, and trying it leaves no
/// preview open.
#[test]
fn a_refused_3d_effect_is_found_with_preview_off() {
    let h = dialog(EXTRUDE, &an_image(), false);
    assert!(refused(&h).is_some());
    assert!(!h.app().session.in_interaction());
}

/// With Preview off, trying changed values waits for another interaction to end: trying them during one would
/// replace its preview and cancel it.
#[test]
fn a_3d_effect_with_preview_off_leaves_another_interaction_alone() {
    let mut h = dialog(EXTRUDE, &an_image(), false);
    assert!(refused(&h).is_some());
    h.app().session.begin_interaction("Drag").unwrap();
    // A changed value ends the refusal of the values before it.
    h.set("depth", json!(80.0));
    assert!(h.app().session.in_interaction(), "the other interaction goes on");
    assert!(refused(&h).is_none(), "nothing has tried the changed values yet");
    h.app().session.cancel_interaction().unwrap();
    h.settle();
    assert!(refused(&h).is_some());
    assert!(!h.app().session.in_interaction());
}
