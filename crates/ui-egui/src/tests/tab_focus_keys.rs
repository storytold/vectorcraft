//! Which focus keeps the window's shortcuts from a key: a text field's focus does, while focus on a control that types
//! no text (a document tab) and an icon column's flyout do not (#11312).

use craft::ui::contract::Role;
use egui::{Event, Key, Modifiers, Ui};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::chrome;
use crate::tests::panel_harness::Panel;

/// The Cmd key on a Mac, Ctrl elsewhere.
fn cmd() -> Modifiers {
    if crate::keymap::platform().is_mac() { Modifiers::MAC_CMD | Modifiers::COMMAND } else { Modifiers::CTRL | Modifiers::COMMAND }
}

/// Two documents, Alpha and Bravo, with nothing selected: Group is dimmed.
fn two_docs() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "name": "Alpha"})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 200, "name": "Bravo"})).unwrap();
    app.sync_views();
    app
}

/// The id of the text field [`tabs_and_field`] draws.
fn field_id() -> egui::Id {
    egui::Id::unique("tab-focus-keys-field")
}

/// The document tabs with a text field under them.
fn tabs_and_field(app: &mut VectorcraftApp, ui: &mut Ui) {
    chrome::doc_tabs(app, ui);
    let mut text = ui.data_mut(|d| d.get_temp::<String>(field_id()).unwrap_or_default());
    ui.add(egui::TextEdit::singleline(&mut text).id(field_id()));
    ui.data_mut(|d| d.insert_temp(field_id(), text));
}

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

/// The native menu's gate counts a focused text field as text editing and a focused document tab as not, so a key
/// equivalent goes to the app's shortcuts with a tab focused as it does with nothing focused.
#[test]
fn the_native_menu_gate_counts_text_fields_not_tabs() {
    let mut p = Panel::new(two_docs(), tabs_and_field);
    let editing = |p: &Panel| crate::menus::native::gate(&p.app(), p.ctx()).text_editing;
    p.click_role("Alpha", Role::TAB);
    assert!(p.ctx().memory(|m| m.focused()).is_some(), "the click focuses the tab");
    assert!(!editing(&p), "a focused tab is not text editing");

    p.ctx().memory_mut(|m| m.request_focus(field_id()));
    p.frame();
    assert!(editing(&p), "a focused text field is text editing");
}

#[test]
fn a_modal_dialog_blocks_undo_in_the_native_menu() {
    let mut app = crate::testing::windowed(two_docs());
    let ctx = app.ui_ctx.clone().expect("a window");
    let undo = craft::keymap::CommandRef::new("edit.undo");
    assert!(crate::menus::native::gate(&app, &ctx).allows_command(&undo));

    crate::dialogs::confirm::tell(&mut app, "Test dialog", "");
    assert!(app.dialog_has_keys());
    let gate = crate::menus::native::gate(&app, &ctx);
    assert!(!gate.text_editing);
    assert!(!gate.allows_command(&undo));
}

/// A dimmed command's shortcut says why it can't run while an icon column's flyout shows a panel, as it does with
/// the flyout closed.
#[test]
fn a_dimmed_shortcut_says_why_with_a_panel_flyout_showing() {
    let mut app = crate::testing::windowed(two_docs());
    let ctx = app.ui_ctx.clone().expect("a window");
    let mut time = 0.0;
    let mut frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
        time += 0.05;
        crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), events, ..Default::default() });
    };
    let group = |app: &mut VectorcraftApp, frame: &mut dyn FnMut(&mut VectorcraftApp, Vec<Event>)| {
        app.ui.status.clear();
        let mods = cmd();
        frame(app, vec![Event::Key { key: Key::G, physical_key: Some(Key::G), pressed: true, repeat: false, modifiers: mods }]);
        frame(app, vec![Event::Key { key: Key::G, physical_key: Some(Key::G), pressed: false, repeat: false, modifiers: mods }]);
        frame(app, vec![]);
        app.ui.status.clone()
    };
    frame(&mut app, vec![]);
    let closed = group(&mut app, &mut frame);
    assert!(!closed.is_empty(), "with no flyout the key says why Group can't run");

    app.run("window.panel.dock", json!({"panel": "imageTrace", "onto": "gradient"})).unwrap();
    for _ in 0..3 {
        frame(&mut app, vec![]);
    }
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout shows the panel");
    assert!(app.any_dialog_open() && !app.dialog_has_keys(), "the flyout is a popup that leaves the keys to the window");
    assert!(crate::menus::native::gate(&app, &ctx).allows_command(&craft::keymap::CommandRef::new("edit.undo")));
    assert_eq!(group(&mut app, &mut frame), closed);
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stayed open");
}
