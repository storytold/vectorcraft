//! The Script Console panel's commands: Clear works during a run, Copy Selected and Copy All through
//! `ui.scriptConsole.copySelected` and `ui.copyScriptConsole`.

use serde_json::json;
use vectorcraft_engine::Session;

use super::script_console::show;
use crate::panel_docking::PANEL_MIN_WIDTH;
use crate::tests::panel_harness::{Panel, Place, floated};
use crate::{Services, VectorcraftApp, script_runs};

include!("../../../ui-egui/src/tests/support/panels/tests_script_console.rs");

#[test]
fn the_console_footer_stays_inside_the_panel_at_minimum_width() {
    let names = ["Clear", "Copy Selected", "Copy All"];
    for lang in ["en", "fr", "de"] {
        let mut app = app();
        run(&mut app, "$.writeln('one')");
        let panel = floated(app, "scriptConsole", lang, Place::Floating(PANEL_MIN_WIDTH), &names);
        for name in names {
            let bounds = panel.rects(name);
            assert!(!bounds.is_empty(), "{lang}: {name} shows");
            assert!(
                bounds.iter().all(|rect| panel.body.expand(0.5).contains_rect(*rect)),
                "{lang}: {name} at {bounds:?} is outside {:?}",
                panel.body
            );
        }
    }

    let wide = floated(app(), "scriptConsole", "en", Place::Floating(380.0), &names);
    let middles = wide.middles(&names);
    assert!(middles.len() >= 3, "{middles:?}");
    assert!(middles.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 1.0), "the wide footer uses one row");
}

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
