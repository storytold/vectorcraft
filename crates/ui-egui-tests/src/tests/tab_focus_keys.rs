//! Which focus keeps the window's shortcuts from a key: a text field's focus does, while focus on a control that types
//! no text (a document tab) and an icon column's flyout do not (#11312).

use craft::ui::contract::Role;
use egui::{Key, Modifiers, Ui};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::chrome;
use crate::tests::panel_harness::Panel;

include!("../../../ui-egui/src/tests/support/tests/tab_focus_keys.rs");

/// The status Cmd+G (Group, dimmed with nothing selected) leaves.
fn group_status(p: &mut Panel) -> String {
    p.app().ui.status.clear();
    p.key(Key::G, cmd());
    p.app().ui.status.clone()
}

/// A dimmed command's shortcut says why it can't run while a document tab has the keyboard focus, as it does with
/// nothing focused; while a text field has the keys it runs nothing.
#[test]
fn a_dimmed_shortcut_says_why_with_a_document_tab_focused() {
    let mut p = Panel::new(two_docs(), tabs_and_field);
    let unfocused = group_status(&mut p);
    assert!(!unfocused.is_empty(), "with nothing focused the key says why Group can't run");

    p.click_role("Alpha", Role::TAB);
    assert!(p.ctx().memory(|m| m.focused()).is_some(), "the click focuses the tab");
    assert_eq!(group_status(&mut p), unfocused, "a focused tab leaves the key to the window");

    p.ctx().memory_mut(|m| m.request_focus(field_id()));
    p.frame();
    assert_eq!(group_status(&mut p), "", "a focused text field keeps the key");
}
