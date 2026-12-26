//! Select All (Cmd+A) follows the keyboard, from the window and from the system menu bar (macOS):
//! a focused text field selects its own text, the Type tool editing selects the text being edited,
//! the Artboards panel selects every artboard after a click on one of its rows with the Artboard
//! tool, and only otherwise are all the objects selected. The clipboard keys follow it too: Copy
//! and Cut copy the text selected in a field or in a panel's label before the art. Tab while the
//! Type tool edits types a tab and leaves the panels.

use egui::accesskit::{Node, NodeId};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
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

/// With the Artboard tool, Cmd+A after a click on an Artboards panel row selects every artboard
/// and leaves the active artboard and the art as they are; so does the macOS menu bar's Select All.
/// After a press on the canvas, with the panel closed, or with the Selection tool, Cmd+A selects
/// every object.
#[test]
fn cmd_a_after_a_click_in_the_artboards_panel_selects_every_artboard() {
    let mut a = App::new();
    for x in [500, 1000] {
        a.app.run("artboard.new", json!({"x": x, "y": 0, "width": 400, "height": 300})).unwrap();
    }
    a.app.run("window.panel", json!({"panel": "artboards"})).unwrap();
    a.app.select_tool("artboard");
    let picked = |a: &App| (crate::panels::artboards::picked(&a.app, 3), crate::panels::artboards::selected(&a.app, 3));
    // Artboard 2's row, while Artboard 1 is active (the Control bar and the navigator show its name).
    let row = |a: &mut App| {
        crate::panels::artboards::select(&mut a.app, 0);
        a.frame(vec![]);
        text_at(&a.frame(vec![]), "Artboard 2", false)
    };
    let at = row(&mut a);
    click_at(&mut a, at);
    assert_eq!(picked(&a), (vec![1], 1));
    let art = a.selected();
    a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
    assert_eq!(picked(&a), (vec![0, 1, 2], 1), "Cmd+A selects every artboard, and Artboard 2 stays active");
    assert_eq!(a.selected(), art, "and not the art");
    // So does Select All in the macOS menu bar.
    click_at(&mut a, at);
    assert_eq!(picked(&a), (vec![1], 1));
    a.menu("select.all");
    assert_eq!(picked(&a), (vec![0, 1, 2], 1), "the menu's Select All selects every artboard");
    assert_eq!(a.selected(), art, "and not the art");
    // A press on the canvas gives the keys back to the art.
    let canvas = a.app.canvas_view().unwrap().rect;
    click_at(&mut a, canvas.left_top() + vec2(20.0, 20.0));
    a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
    assert_eq!(a.selected(), 2, "after a press on the canvas, Cmd+A selects every object");
    // So does closing the panel after the click on a row.
    a.app.run("select.none", json!({})).unwrap();
    let at = row(&mut a);
    click_at(&mut a, at);
    a.app.run("window.panel", json!({"panel": "artboards", "toggle": true})).unwrap();
    a.frame(vec![]);
    a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
    assert_eq!(a.selected(), 2, "with the panel closed, Cmd+A selects every object");
    // With the Selection tool, Cmd+A after a click on a row selects every object.
    a.app.run("select.none", json!({})).unwrap();
    a.app.run("window.panel", json!({"panel": "artboards"})).unwrap();
    a.app.select_tool("selection");
    let at = row(&mut a);
    click_at(&mut a, at);
    a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
    assert_eq!(a.selected(), 2, "with the Selection tool, Cmd+A selects every object");
}

/// A paste key into a focused field after a Copy whose formats could not be written: the field takes that copy's text,
/// not the older text the paste event brought, and nothing, with the reason in the status bar, while another app holds
/// the clipboard open. Other text is another app's copy and goes in.
#[test]
fn a_paste_key_into_a_focused_field_takes_a_failed_copy() {
    use super::sysclip;
    const BUSY: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
    let cases = [("99", false, "25", ""), ("99", true, "37 pt", BUSY), ("12", false, "12", ""), ("12", true, "12", "")];
    let pasted = cases.map(|(delivered, busy, ..)| {
        let text = |text: &str| vec![(vectorcraft_engine::cmd::clipboard::TEXT, text.as_bytes().to_vec())];
        let (mut app, board) = sysclip::app();
        sysclip::copy_elsewhere(&board, text("99"));
        sysclip::refuse_writes(&board, true);
        let copied = app.run("text.create", json!({"x": 20, "y": 250, "text": "25"})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [copied]})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        crate::background::wait_all(&mut app);
        let mut a = App::over(app);
        let (id, rect) = a.field("37 pt");
        a.frame(vec![Event::PointerMoved(rect.center()), click(rect.center(), true)]);
        a.frame(vec![click(rect.center(), false)]);
        a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
        assert!(a.has_keyboard(id), "the field has the keyboard");
        if delivered != "99" {
            sysclip::copy_elsewhere(&board, text(delivered));
        }
        sysclip::set_busy(&board, busy);
        a.app.status("");
        a.frame(vec![Event::Paste(delivered.into())]);
        assert_eq!(a.selected(), 1, "nothing is pasted onto the canvas");
        (delivered, busy, a.field_text(id).unwrap_or_default().to_owned(), a.app.ui.status.clone())
    });
    assert_eq!(pasted, cases.map(|(delivered, busy, shown, status)| (delivered, busy, shown.to_owned(), status.to_owned())));
}

/// Drag across the label text `text` painted in `out`, selecting it: the frame after the drag.
fn select_label_text(a: &mut App, out: &egui::FullOutput, text: &str) -> egui::FullOutput {
    let r = text_rect(out, text);
    let (from, to) = (r.left_center() + vec2(1.0, 0.0), r.right_center() - vec2(1.0, 0.0));
    a.frame(vec![Event::PointerMoved(from)]);
    a.frame(vec![click(from, true)]);
    for k in 1..=4 {
        a.frame(vec![Event::PointerMoved(from + (to - from) * k as f32 / 4.0)]);
    }
    a.frame(vec![click(to, false)]);
    a.frame(vec![])
}

/// Cmd+C or Cmd+X (`e`): the chord's frame, then the frame after it, when the keys are let go.
fn clipboard_chord(a: &mut App, e: Event) -> (egui::FullOutput, egui::FullOutput) {
    let out = a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), e]);
    (out, a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]))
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

/// #8432: Copy or Cut with a Document Info value's text selected, by its keys or the menu bar's
/// item, drops the formats an earlier Copy of the art has not written to the system clipboard yet,
/// so they do not replace the copied value.
#[test]
fn panel_text_copied_before_the_art_formats_are_written_stays_on_the_clipboard() {
    // `menu`: the menu bar's item (macOS) while the window does not have the keyboard, else the
    // keys (Cmd+C, Cmd+X).
    for (menu, cut) in [(false, false), (false, true), (true, false), (true, true)] {
        let (id, event) = if cut { ("edit.cut", Event::Cut) } else { ("edit.copy", Event::Copy) };
        let (app, board, hold) = super::sysclip::app_with_busy_worker("");
        let mut a = App::bare(app);
        super::sysclip::copy_rect(&mut a.app);
        let out = show_document_info(&mut a);
        // The rectangle's outline: 2 × (40 + 20).
        let length = "120 pt";
        select_label_text(&mut a, &out, length);
        let copy = if menu {
            a.focused = false;
            let copy = a.menu(id);
            a.focused = true;
            // A fired command reaches the field in the next pass.
            [copied(&copy), copied(&a.frame(vec![]))].concat()
        } else {
            copied(&clipboard_chord(&mut a, event).0)
        };
        assert_eq!(copy, [length], "{id} copies the selected value (menu: {menu})");
        assert_eq!(a.selected(), 1, "{id} leaves the art (menu: {menu})");
        drop(hold);
        crate::background::wait_all(&mut a.app);
        assert_eq!(super::sysclip::writes(&board), 0, "the art's formats were not written over it ({id}, menu: {menu})");
    }
}

/// The centre of the text `label` painted last (in the topmost layer) in a frame's output; with
/// `title`, the first one painted (the menu bar's).
fn text_at(out: &egui::FullOutput, label: &str, title: bool) -> Pos2 {
    let shapes = crate::tests_labels::text_shapes(out);
    let label_matches = |(shape, _): &(&egui::epaint::TextShape, egui::emath::TSTransform)| shape.galley.text().trim() == label;
    let found = if title { shapes.into_iter().find(label_matches) } else { shapes.into_iter().rev().find(label_matches) };
    found
        .map(|(shape, transform)| transform * Rect::from_min_size(shape.pos, shape.galley.size()).center())
        .unwrap_or_else(|| panic!("no {label:?} painted"))
}

/// A click on `at` → the frame after it.
fn click_at(a: &mut App, at: Pos2) -> egui::FullOutput {
    a.frame(vec![Event::PointerMoved(at), click(at, true)]);
    a.frame(vec![click(at, false)]);
    a.frame(vec![])
}

/// The in-window menus' Select › All, Edit › Copy and Edit › Paste act on the text field that had the keyboard
/// when the menu was opened (the click on the menu took it), and give it the keyboard back.
#[test]
fn the_in_window_edit_menu_acts_on_the_field_it_was_opened_from() {
    let (app, board) = super::sysclip::app();
    let mut a = App::over(app);
    // Text on the system clipboard.
    super::sysclip::copy_elsewhere(&board, vec![(vectorcraft_engine::cmd::clipboard::TEXT, b"42 pt".to_vec())]);
    a.paste = Some("42 pt".into());
    let (id, rect) = a.field("37 pt");
    a.frame(vec![Event::PointerMoved(rect.center()), click(rect.center(), true)]);
    a.frame(vec![click(rect.center(), false)]);
    let out = a.frame(vec![press(Key::End, Modifiers::NONE)]);
    let (edit, select) = (text_at(&out, "Edit", true), text_at(&out, "Select", true));
    let menu = |a: &mut App, title: Pos2, item: &str| {
        let out = click_at(a, title);
        assert!(!a.has_keyboard(id), "the menu took the keyboard");
        click_at(a, text_at(&out, item, false))
    };
    menu(&mut a, select, "All");
    assert!(a.has_keyboard(id), "the field has the keyboard back");
    assert_eq!(a.field_selection(id), Some((0, 5)), "Select All selected the field's text");
    assert_eq!(a.selected(), 1, "not the art");
    a.frame(vec![press(Key::End, Modifiers::NONE)]);
    a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
    a.frame(vec![]);
    let out = menu(&mut a, edit, "Copy");
    assert_eq!(copied(&out), ["37 pt"], "Copy copied the field's text");
    assert!(a.app.session.clipboard.is_empty(), "no art copied");
    // Art on the app's clipboard (Paste is enabled): the field still takes the text.
    a.app.run("edit.copy", json!({})).unwrap();
    a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
    menu(&mut a, edit, "Paste");
    // The field holds the pasted text, its unit painted after it.
    assert!(a.field_text(id).is_some_and(|v| v.starts_with("42 pt")), "Paste pasted into the field: {:?}", a.field_text(id));
    assert_eq!(a.selected(), 1, "nothing pasted on the canvas");
    // With no field focused, the menu's Select All selects the art.
    a.frame(vec![press(Key::Escape, Modifiers::NONE)]);
    a.frame(vec![]);
    menu(&mut a, select, "All");
    assert_eq!(a.selected(), 2);
}
