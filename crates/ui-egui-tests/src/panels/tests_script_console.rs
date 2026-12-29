//! The Script Console panel's commands: Clear works during a run, Copy Selected and Copy All through
//! `ui.scriptConsole.copySelected` and `ui.copyScriptConsole`.

use serde_json::json;
use vectorcraft_engine::Session;

use super::script_console::show;
use crate::tests::panel_harness::Panel;
use crate::{Services, VectorcraftApp, script_runs};

include!("../../../ui-egui/src/tests/support/panels/tests_script_console.rs");

#[test]
fn the_focused_console_row_opens_its_menu_from_the_keyboard() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut app = app();
    run(&mut app, "$.writeln('one')");
    let mut panel = Panel::new(app, show);
    panel.click("#1 c.js: one");
    let list_focus = panel.ctx().memory(|memory| memory.focused()).expect("the console list has focus");

    panel.key(Key::F10, Modifiers::SHIFT);
    assert!(panel.menu_item_enabled("Copy Line"));
    assert!(panel.menu_item_enabled("Copy Selected"));
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(!panel.shows_role("Copy Line", Role::MENU_ITEM));
    assert_eq!(panel.ctx().memory(|memory| memory.focused()), Some(list_focus));
}
