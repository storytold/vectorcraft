//! Select All (Cmd+A) follows the keyboard, from the window and from the system menu bar (macOS):
//! a focused text field selects its own text, the Type tool editing selects the text being edited,
//! the Artboards panel selects every artboard after a click on one of its rows with the Artboard
//! tool, and only otherwise are all the objects selected. The clipboard keys follow it too: Copy
//! and Cut copy the text selected in a field or in a panel's label before the art. Tab while the
//! Type tool edits types a tab and leaves the panels.

use egui::accesskit::{Node, NodeId};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, vec2};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::VectorcraftApp;

include!("../tests/support/tests/selectall.rs");

/// #10817: while the Type tool edits, Tab types a tab character and Shift+Tab does nothing; neither
/// hides the panels. Once the edit ends, Tab hides them again.
#[test]
fn tab_while_editing_type_types_a_tab_and_keeps_the_panels() {
    let mut a = App::new();
    a.app.select_tool("type");
    let view = a.app.view_info();
    for kind in [PointerKind::Down, PointerKind::Up] {
        a.app.session.pointer(&PointerEvent::new(kind, 100.0, 200.0), view).unwrap();
    }
    a.frame(vec![]);
    a.frame(vec![Event::Text("abc".into())]);
    let text = |a: &App| {
        let (id, _, _) = crate::panels::character::text_editing(&a.app).expect("the Type tool edits");
        match &a.app.session.active().unwrap().doc.node(id).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
            _ => panic!("not text"),
        }
    };
    assert_eq!(text(&a), "abc");
    assert!(crate::panel_docking::panels_shown(&a.app));
    // A press and its release, as a keyboard sends them.
    let tap = |key, modifiers| [press(key, modifiers), Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }];
    a.frame(tap(Key::Tab, Modifiers::NONE).to_vec());
    a.frame(vec![]);
    assert_eq!(text(&a), "abc\t", "Tab types a tab");
    assert!(crate::panel_docking::panels_shown(&a.app), "Tab leaves the panels");
    a.frame(tap(Key::Tab, Modifiers::SHIFT).to_vec());
    a.frame(vec![]);
    assert_eq!(text(&a), "abc\t", "Shift+Tab types nothing");
    assert!(crate::panel_docking::panels_shown(&a.app), "Shift+Tab leaves the panels");
    // Two taps in one frame type two tabs.
    a.frame([tap(Key::Tab, Modifiers::NONE), tap(Key::Tab, Modifiers::NONE)].concat());
    a.frame(vec![]);
    assert_eq!(text(&a), "abc\t\t\t");
    assert!(crate::panel_docking::panels_shown(&a.app));
    // Escape ends the edit: Tab hides the panels again.
    a.frame(tap(Key::Escape, Modifiers::NONE).to_vec());
    a.frame(vec![]);
    assert!(crate::panels::character::text_editing(&a.app).is_none(), "the edit ended");
    a.frame(tap(Key::Tab, Modifiers::NONE).to_vec());
    a.frame(vec![]);
    assert!(!crate::panel_docking::panels_shown(&a.app), "Tab hides the panels outside an edit");
}

/// #8432: with a Document Info value's text selected, Copy and Cut (Cmd+C and Cmd+X, F3 and F2,
/// or the menu bar's items) copy that text and leave the art. When the selected label is not
/// drawn, Copy copies the art.
#[test]
fn copy_and_cut_copy_the_text_selected_in_a_panel_label() {
    let mut a = App::new();
    let out = show_document_info(&mut a);
    // The two rectangles' outlines: 2 × (20 + 20) + 2 × (37 + 40).
    let length = "234 pt";
    let select = |a: &mut App, out: &egui::FullOutput| select_label_text(a, out, length);
    let chord = clipboard_chord;
    let out = select(&mut a, &out);
    let (copy, after) = chord(&mut a, Event::Copy);
    assert_eq!(copied(&copy), [length], "Copy copies the selected value");
    assert!(copied(&after).is_empty(), "and nothing after it");
    assert!(a.app.session.clipboard.is_empty(), "no art copied");
    let (cut, after) = chord(&mut a, Event::Cut);
    assert_eq!(copied(&cut), [length], "Cut copies the selected value");
    assert!(copied(&after).is_empty(), "and nothing after it");
    assert_eq!(a.selected(), 1, "and leaves the art");
    assert!(a.app.session.clipboard.is_empty(), "no art cut");
    // The menu bar's Edit › Copy and Edit › Cut (macOS).
    for (id, what) in [("edit.copy", "Copy"), ("edit.cut", "Cut")] {
        let menu = a.menu(id);
        // A fired command reaches the selected label in the next pass.
        let after = a.frame(vec![]);
        assert_eq!([copied(&menu), copied(&after)].concat(), [length], "the menu's {what} copies the selected value, once");
        assert_eq!(a.selected(), 1, "the menu's {what} leaves the art");
        assert!(a.app.session.clipboard.is_empty(), "no art copied or cut");
    }
    // Tab hides the panels: the selected value is not drawn, so Copy copies the art, in the frame of
    // its key, and nothing more after it, even when the window has lost the keyboard by then.
    select(&mut a, &out);
    a.frame(vec![press(Key::Tab, Modifiers::NONE)]);
    assert!(!crate::panel_docking::panels_shown(&a.app), "Tab hid the panels");
    let copy = a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Copy]);
    a.focused = false;
    let after = a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    a.focused = true;
    assert!(!copied(&copy).iter().any(|t| t == length), "no label copied {length}");
    assert_eq!(copied(&copy).iter().filter(|t| t.starts_with("<?xml")).count(), 1, "Copy copied the art once");
    assert!(copied(&after).is_empty(), "and nothing after it");
}

/// When Home covers the document and another window has selected label text, Copy in the main window
/// leaves the pending artwork write alone. The main window has no selected label text to copy.
#[test]
fn copy_under_home_preserves_a_pending_write_when_no_label_copies() {
    let (app, board, hold) = super::sysclip::app_with_busy_worker("");
    let mut a = App::bare(app);
    super::sysclip::copy_rect(&mut a.app);
    a.app.run("app.home", json!({})).unwrap();
    a.frame(vec![]);
    assert!(crate::menus::hidden_by_home(&a.app, "edit.copy"));
    select_label_text_in_another_window(&mut a);
    // The key stage reads the main window's previous focus record. Give that window a pass to
    // record the child window's label selection so it leaves the Copy event for the labels.
    a.frame(vec![]);
    assert!(a.ctx.with_plugin(|s: &mut egui::text_selection::LabelSelectionState| s.has_selection()).unwrap_or(false));
    assert!(a.app.clipboard_publishing.is_pending(), "the earlier copy is pending before the chord");

    let (copy, after) = clipboard_chord(&mut a, Event::Copy);
    assert!(copied(&copy).is_empty());
    assert!(copied(&after).is_empty());
    assert!(a.app.clipboard_publishing.is_pending(), "the earlier copy is still pending");
    drop(hold);
    crate::background::wait_all(&mut a.app);
    assert_eq!(super::sysclip::writes(&board), 1, "the earlier copy reached the clipboard");
}

/// A Copy left to the labels of another window keeps an earlier copy's pending write until it copies something: when
/// Home opens before it runs and holds it back, the earlier copy still reaches the clipboard.
#[test]
fn copy_held_back_by_home_before_the_next_pass_keeps_a_pending_write() {
    let (app, board, hold) = super::sysclip::app_with_busy_worker("");
    let mut a = App::bare(app);
    super::sysclip::copy_rect(&mut a.app);
    a.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    a.frame(vec![]);
    select_label_text_in_another_window(&mut a);
    a.frame(vec![]);
    assert!(a.ctx.with_plugin(|s: &mut egui::text_selection::LabelSelectionState| s.has_selection()).unwrap_or(false));
    assert!(a.app.clipboard_publishing.is_pending(), "the earlier copy is pending before the chord");

    let copy = a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Copy]);
    assert!(copied(&copy).is_empty(), "no label of the main window copies");
    a.app.run("app.home", json!({})).unwrap();
    let after = a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    assert!(copied(&after).is_empty(), "the Home screen holds the Copy back");
    assert!(a.app.clipboard_publishing.is_pending(), "the earlier copy is still pending");
    drop(hold);
    crate::background::wait_all(&mut a.app);
    assert_eq!(super::sysclip::writes(&board), 1, "the earlier copy reached the clipboard");
}

/// A Copy left to the labels of another window that does not run because another document became active keeps the
/// pending write of a copy made in that document before the next pass.
#[test]
fn copy_left_to_labels_that_does_not_run_keeps_a_newer_pending_write() {
    let (app, board, hold) = super::sysclip::app_with_busy_worker("");
    let mut a = App::bare(app);
    a.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    a.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    a.frame(vec![]);
    select_label_text_in_another_window(&mut a);
    a.frame(vec![]);
    assert!(a.ctx.with_plugin(|s: &mut egui::text_selection::LabelSelectionState| s.has_selection()).unwrap_or(false));

    let copy = a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Copy]);
    assert!(copied(&copy).is_empty(), "no label of the main window copies");
    a.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    super::sysclip::copy_rect(&mut a.app);
    assert!(a.app.clipboard_publishing.is_pending(), "the copy in the new document is pending");
    a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    assert!(a.app.clipboard_publishing.is_pending(), "the Copy left to the labels does not run and keeps the newer copy");
    drop(hold);
    crate::background::wait_all(&mut a.app);
    assert_eq!(super::sysclip::writes(&board), 1, "the newer copy reached the clipboard");
}

#[test]
fn label_copy_under_home_supersedes_a_pending_artwork_write() {
    let (app, board, hold) = super::sysclip::app_with_busy_worker("");
    let mut a = App::bare(app);
    super::sysclip::copy_rect(&mut a.app);
    a.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    a.app.run("app.home", json!({})).unwrap();
    let out = show_document_info(&mut a);
    let length = "120 pt";
    select_label_text(&mut a, &out, length);
    assert!(crate::menus::hidden_by_home(&a.app, "edit.copy"));
    assert!(a.app.clipboard_publishing.is_pending());

    let copy = a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Copy]);
    assert_eq!(copied(&copy), [length]);
    // Publish the label output as the window host would before the next pass.
    super::sysclip::copy_elsewhere(&board, vec![(vectorcraft_engine::cmd::clipboard::TEXT, length.as_bytes().to_vec())]);
    a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    let pending = a.app.clipboard_publishing.is_pending();
    drop(hold);
    crate::background::wait_all(&mut a.app);
    assert!(!pending, "the label copy cancels the earlier write");
    assert_eq!(super::sysclip::writes(&board), 0);
    assert_eq!(a.app.system_clipboard_text().as_deref(), Some(length));
}
