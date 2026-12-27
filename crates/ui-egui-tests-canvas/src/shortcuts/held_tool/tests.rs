use egui::Key;
use serde_json::json;
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::*;

include!("../../../../ui-egui/src/tests/support/shortcuts/held_tool/tests.rs");

/// With S held and then V held, a click with the Selection tool uses Selection only: V let go
/// quickly returns to Scale, and S let go quickly then keeps Scale.
#[test]
fn a_click_uses_only_the_tool_of_the_key_held_last() {
    let mut app = pen_app();
    let keys = Keyboard::new();
    keys.press_s(&mut app, 0.0);
    keys.press(&mut app, 0.02, Key::V, "v");
    let view = app.view_info();
    for kind in [PointerKind::Down, PointerKind::Up] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, 150.0, 125.0), view);
    }
    keys.release(&mut app, 0.05, Key::V);
    assert_eq!(app.session.tool_id(), "scale", "V was used, so Scale is back");
    keys.release_s(&mut app, 0.1);
    assert_eq!(app.session.tool_id(), "scale", "Scale was not used, so it stays");
}

/// Enter with S down opens the Scale dialog, and with V down the Move dialog; the key let go quickly
/// while the dialog is open returns to the Pen once the dialog closes.
#[test]
fn a_dialog_opened_during_the_hold_counts_as_using_the_tool() {
    for (key, letter, tool, dialog) in [(Key::S, "s", "scale", "scale"), (Key::V, "v", "selection", "move")] {
        let mut app = pen_app();
        let keys = Keyboard::new();
        keys.press(&mut app, 0.0, key, letter);
        let enter =
            egui::Event::Key { key: Key::Enter, physical_key: Some(Key::Enter), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        keys.frame(&mut app, 0.05, vec![enter]);
        let top = crate::tests::picks::open_dialogs(&app).pop().and_then(|d| d.key);
        assert_eq!(top, Some(format!("object.{dialog}")), "Enter opens the {dialog} dialog");
        keys.release(&mut app, 0.1, key);
        assert_eq!(app.session.tool_id(), tool, "{tool} stays while its dialog is open");
        crate::shortcuts::tests::close_top_dialog(&mut app, false);
        keys.frame(&mut app, 0.15, vec![]);
        assert_eq!(app.session.tool_id(), "pen", "after the {dialog} dialog");
    }
}

/// Another dialog (New Document) opened while S is down and S let go quickly while it is open: Scale
/// was not used, so it stays once the dialog closes.
#[test]
fn another_dialog_opened_during_the_hold_does_not_use_the_tool() {
    let mut app = pen_app();
    let keys = Keyboard::new();
    keys.press_s(&mut app, 0.0);
    // PLAN: Preferences is its own viewport and `any_dialog_open()` does not count it; New Document is a dialog of the host.
    app.run("file.newDialog", json!({})).unwrap();
    keys.frame(&mut app, 0.05, vec![]);
    keys.release_s(&mut app, 0.1);
    crate::shortcuts::tests::close_top_dialog(&mut app, false);
    keys.frame(&mut app, 0.15, vec![]);
    assert_eq!(app.session.tool_id(), "scale");
}

/// With General › Hold a Tool Shortcut to Use the Tool Temporarily off, a held S chooses Scale for
/// good, as a quick press does.
#[test]
fn with_the_preference_off_a_held_tool_key_chooses_the_tool_for_good() {
    let mut app = pen_app();
    app.run("prefs.set", json!({"key": "holdToolKeys", "value": false})).unwrap();
    let keys = Keyboard::new();
    hold_s(&mut app, &keys, &[0.1, 0.2, 0.3, 0.4], 0.5);
    assert_eq!(app.session.tool_id(), "scale");
}

/// With the preference off, each repeat of a held S chooses Scale again, as before: a tool chosen in
/// between gives way to Scale. With it on, a repeat chooses nothing.
#[test]
fn with_the_preference_off_each_repeat_chooses_the_tool_again() {
    for hold in [false, true] {
        let mut app = pen_app();
        app.run("prefs.set", json!({"key": "holdToolKeys", "value": hold})).unwrap();
        let keys = Keyboard::new();
        keys.press_s(&mut app, 0.0);
        app.select_tool("rectangle");
        keys.press_s(&mut app, 0.3);
        let chosen = if hold { "rectangle" } else { "scale" };
        assert_eq!(app.session.tool_id(), chosen, "holdToolKeys: {hold}");
    }
}

/// Scale chosen again on the toolbar while S is held stays chosen when S is let go.
#[test]
fn the_held_tool_chosen_again_stays_when_the_key_is_let_go() {
    let mut app = pen_app();
    let keys = Keyboard::new();
    keys.press_s(&mut app, 0.0);
    app.select_tool("scale");
    // The repeats of S, still down, choose nothing.
    keys.press_s(&mut app, 0.3);
    keys.release_s(&mut app, 0.5);
    assert_eq!(app.session.tool_id(), "scale");
}

/// [`pen_app`] in a window that has drawn its first frame, which builds the keymap the shortcuts are set in, with hold
/// shortcuts on: L chooses Rectangle, and holding L chooses `held`.
fn hold_l_app(held: &str) -> (VectorcraftApp, Keyboard) {
    let mut app = pen_app();
    let keys = Keyboard::new();
    keys.frame(&mut app, 0.0, vec![]);
    app.run("prefs.set", json!({"values": {"holdShortcuts": true, "holdToolKeys": true}})).unwrap();
    app.run("shortcuts.set", json!({"id": "tool:rectangle", "shortcut": "L", "force": true})).unwrap();
    app.run("shortcuts.set", json!({"id": format!("tool:{held}"), "hold": "L"})).unwrap();
    keys.frame(&mut app, 0.05, vec![]);
    (app, keys)
}

/// Another key pressed after the delay, before any pass saw the delay end, runs L's Hold shortcut: the tool it
/// chooses stays when L is let go.
#[test]
fn a_hold_shortcut_run_by_another_keys_press_keeps_its_tool() {
    let (mut app, keys) = hold_l_app("ellipse");
    app.run("shortcuts.set", json!({"id": "select.none", "shortcut": "K", "force": true})).unwrap();
    keys.press(&mut app, 0.1, Key::L, "l");
    assert_eq!(app.session.tool_id(), "pen", "L waits for its release or its delay");
    keys.press(&mut app, 2.0, Key::K, "k");
    assert_eq!(app.session.tool_id(), "ellipse", "K's press ends the wait past the delay");
    keys.release(&mut app, 2.5, Key::K);
    keys.release(&mut app, 3.0, Key::L);
    assert_eq!(app.session.tool_id(), "ellipse", "the Hold shortcut's tool stays");
}

/// Alt pressed before the delay runs L's ordinary shortcut: its tool is a held key's, and the Pen comes back when L is
/// let go.
#[test]
fn an_ordinary_shortcut_run_by_alt_returns_when_its_key_is_let_go() {
    let (mut app, keys) = hold_l_app("ellipse");
    keys.press(&mut app, 0.1, Key::L, "l");
    keys.frame(&mut app, 0.15, vec![egui::Event::ModifiersChanged(egui::Modifiers::ALT)]);
    assert_eq!(app.session.tool_id(), "rectangle", "Alt ends the wait before the delay");
    keys.frame(&mut app, 0.2, vec![]);
    keys.release(&mut app, 2.0, Key::L);
    assert_eq!(app.session.tool_id(), "pen", "the held key's tool goes back");
}

/// Scale, held with S, chosen again by a Hold shortcut stays chosen when S is let go.
#[test]
fn a_hold_shortcut_for_the_held_tool_keeps_it() {
    let (mut app, keys) = hold_l_app("scale");
    keys.press_s(&mut app, 0.1);
    assert_eq!(app.session.tool_id(), "scale");
    keys.press(&mut app, 0.2, Key::L, "l");
    keys.frame(&mut app, 2.0, vec![]);
    keys.release(&mut app, 2.5, Key::L);
    keys.release_s(&mut app, 3.0);
    assert_eq!(app.session.tool_id(), "scale", "neither release goes back to the Pen");
}

/// L let go after its Hold shortcut chose Scale does not end S's own hold of Scale.
#[test]
fn a_hold_shortcuts_release_leaves_another_keys_hold_of_the_same_tool() {
    let (mut app, keys) = hold_l_app("scale");
    keys.press(&mut app, 0.1, Key::L, "l");
    keys.frame(&mut app, 1.0, vec![]);
    assert_eq!(app.session.tool_id(), "scale", "the Hold shortcut chooses Scale");
    app.select_tool("ellipse");
    keys.press_s(&mut app, 1.5);
    keys.release(&mut app, 2.5, Key::L);
    assert_eq!(app.session.tool_id(), "scale", "S is still down");
    keys.release_s(&mut app, 3.0);
    assert_eq!(app.session.tool_id(), "ellipse", "S goes back once it is let go");
}

/// The window losing the keyboard while S is held, also during a drag, ends the hold: Scale stays.
#[test]
fn losing_the_keyboard_ends_the_hold() {
    for drag in [false, true] {
        let mut app = pen_app();
        let keys = Keyboard::new();
        keys.press_s(&mut app, 0.0);
        let view = app.view_info();
        if drag {
            app.session.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 150.0), view).unwrap();
            app.session.pointer(&PointerEvent::new(PointerKind::Drag, 260.0, 190.0), view).unwrap();
        }
        keys.frame_with_focus(&mut app, 0.3, vec![egui::Event::WindowFocused(false)], false);
        if drag {
            app.session.pointer(&PointerEvent::new(PointerKind::Up, 260.0, 190.0), view).unwrap();
        }
        keys.frame(&mut app, 0.5, vec![egui::Event::WindowFocused(true)]);
        keys.release_s(&mut app, 0.6);
        assert_eq!(app.session.tool_id(), "scale", "drag {drag}: Scale stays");
    }
}

/// Another tool chosen while S is held stays chosen when S is let go.
#[test]
fn a_tool_chosen_during_the_hold_stays_when_the_key_is_let_go() {
    let mut app = pen_app();
    let keys = Keyboard::new();
    keys.press_s(&mut app, 0.0);
    app.select_tool("rectangle");
    keys.frame(&mut app, 0.3, vec![]);
    keys.release_s(&mut app, 0.5);
    assert_eq!(app.session.tool_id(), "rectangle");
}
