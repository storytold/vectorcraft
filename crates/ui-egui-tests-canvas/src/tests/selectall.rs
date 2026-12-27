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

include!("../../../ui-egui/src/tests/support/tests/selectall.rs");

impl App {
    /// The node of `id` in the latest frame.
    fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.iter().find(|(n, _)| *n == id).map(|(_, node)| node)
    }

    /// The text field showing `text`: its node and rect. A number field's value is its text and the unit painted after it.
    fn field(&self, text: &str) -> (NodeId, Rect) {
        let shows = |value: &str| value.strip_prefix(text).is_some_and(|unit| unit.is_empty() || unit.starts_with(' '));
        self.nodes
            .iter()
            .find(|(_, n)| !n.is_hidden() && n.supports_action(egui::accesskit::Action::SetValue) && n.value().is_some_and(shows))
            .and_then(|(id, n)| n.bounds().map(|b| (*id, Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))))
            .unwrap_or_else(|| {
                let shown: Vec<_> =
                    self.nodes.iter().filter(|&(_, n)| n.supports_action(egui::accesskit::Action::SetValue)).map(|(_, n)| n.value()).collect();
                panic!("no field shows {text:?} in {shown:?}")
            })
    }

    /// The text field `id` shows.
    fn field_text(&self, id: NodeId) -> Option<&str> {
        self.node(id)?.value()
    }

    /// Whether field `id` has the keyboard.
    fn has_keyboard(&self, id: NodeId) -> bool {
        self.focus == id
    }

    /// The selected character range of text field `id` (its text is one run).
    fn field_selection(&self, id: NodeId) -> Option<(usize, usize)> {
        let r = self.node(id)?.text_selection()?;
        let (a, b) = (r.anchor.character_index, r.focus.character_index);
        Some((a.min(b), a.max(b)))
    }
}

#[test]
fn cmd_a_in_a_panel_field_selects_its_text_and_leaves_the_art() {
    let mut a = App::new();
    assert_eq!(a.selected(), 1);
    let (id, rect) = a.field("37 pt");
    a.frame(vec![Event::PointerMoved(rect.center()), click(rect.center(), true)]);
    a.frame(vec![click(rect.center(), false)]);
    a.frame(vec![]);
    assert!(a.has_keyboard(id), "the W field has the keyboard");
    let all = Some((0, "37 pt".chars().count()));
    // The window's Cmd+A (Windows, Linux, the web, macOS without the system menu).
    a.frame(vec![press(Key::End, Modifiers::NONE)]);
    assert_eq!(a.field_selection(id), Some((5, 5)), "End collapses the selection");
    a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
    assert_eq!(a.field_selection(id), all, "Cmd+A selects the field's text");
    assert_eq!(a.selected(), 1, "and not the art");
    // Select All from the macOS menu bar (its key equivalent or a click): the same.
    a.frame(vec![press(Key::End, Modifiers::NONE)]);
    a.menu("select.all");
    a.frame(vec![]);
    assert_eq!(a.field_selection(id), all, "the menu's Select All selects the field's text");
    assert_eq!(a.selected(), 1, "and not the art");
    // The menu's Copy copies the field's text, not the art.
    let out = a.menu("edit.copy");
    // A fired command reaches the field in the next pass.
    let after = a.frame(vec![]);
    assert_eq!([copied(&out), copied(&after)].concat(), ["37 pt"]);
    assert!(a.app.session.clipboard.is_empty(), "no art copied");
    assert!(a.has_keyboard(id), "the field keeps the keyboard");
}

#[test]
fn cmd_a_while_editing_type_selects_all_of_its_text() {
    let mut a = App::new();
    a.app.select_tool("type");
    let view = a.app.view_info();
    for kind in [PointerKind::Down, PointerKind::Up] {
        a.app.session.pointer(&PointerEvent::new(kind, 100.0, 200.0), view).unwrap();
    }
    // The frame of the click: the edit's text part appears and takes the keys.
    a.frame(vec![]);
    a.frame(vec![Event::Text("abc".into())]);
    let text = a.app.session.active().unwrap().selection.objects.clone();
    let range = |a: &App| {
        let o = a.app.session.tool_options();
        (o["start"].as_u64().unwrap(), o["end"].as_u64().unwrap().min(3))
    };
    assert_eq!(range(&a), (3, 3), "the caret after the text");
    // The window's Cmd+A.
    a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
    assert_eq!(range(&a), (0, 3), "Cmd+A selects the text being edited");
    assert_eq!(a.app.session.active().unwrap().selection.objects, text, "and not the art");
    a.frame(vec![press(Key::End, Modifiers::NONE)]);
    assert_eq!(range(&a), (3, 3));
    // The macOS menu bar's Select All.
    a.menu("select.all");
    assert_eq!(range(&a), (0, 3), "the menu's Select All selects the text being edited");
    assert_eq!(a.app.session.active().unwrap().selection.objects, text);
    // Typing replaces it.
    a.frame(vec![Event::Text("Z".into())]);
    let doc = a.app.session.execute("document.inspect", &json!({})).unwrap();
    let names: Vec<_> = doc["layers"][0]["children"].as_array().unwrap().iter().map(|c| c["name"].clone()).collect();
    assert!(names.contains(&json!("Z")), "{names:?}");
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

/// #516: Ctrl/Cmd+C, X and V in a focused field (the window's own clipboard keys, which egui sends
/// as Copy, Cut and Paste events) edit the field's text, never the art.
#[test]
fn the_clipboard_keys_in_a_focused_field_edit_its_text() {
    let mut a = App::new();
    a.app.run("window.panel", json!({"panel": "color"})).unwrap();
    for _ in 0..3 {
        a.frame(vec![]);
    }
    for text in ["37 pt", "FFFFFF"] {
        let (id, rect) = a.field(text);
        a.frame(vec![Event::PointerMoved(rect.center()), click(rect.center(), true)]);
        a.frame(vec![click(rect.center(), false)]);
        a.frame(vec![press(Key::A, Modifiers::COMMAND)]);
        assert!(a.has_keyboard(id), "{text}: the field has the keyboard");
        let out = a.frame(vec![Event::Copy]);
        assert_eq!(copied(&out), [text], "Copy copies the field's text");
        assert!(a.app.session.clipboard.is_empty(), "{text}: no art copied");
        let out = a.frame(vec![Event::Cut]);
        assert_eq!(copied(&out), [text], "Cut cuts the field's text");
        a.frame(vec![Event::Paste("12".into())]);
        // A number field's value is its text and the unit painted after it.
        let text = a.field_text(id).unwrap_or_default();
        assert!(text.strip_prefix("12").is_some_and(|unit| unit.is_empty() || unit.starts_with(' ')), "Paste pastes into the field: {text:?}");
        assert_eq!(a.selected(), 1, "{text}: the art stays");
        a.frame(vec![press(Key::Escape, Modifiers::NONE)]);
    }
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

/// #8432: a click on a Document Info value copies the whole value and says so in the status bar, and
/// leaves the art. A double click copies it once, and a drag across the value or a Shift-click on
/// it copies nothing. The click's own position and keys count, not where the pointer and the keys
/// are at the end of its frame.
#[test]
fn a_click_on_a_document_info_value_copies_it() {
    let mut a = App::new();
    let out = show_document_info(&mut a);
    let length = "234 pt";
    let at = text_rect(&out, length).center();
    // Each step's frames, and what they copied.
    let copies = |a: &mut App, frames: Vec<Vec<Event>>| frames.into_iter().flat_map(|events| copied(&a.frame(events))).collect::<Vec<_>>();
    let (status, sets) = (a.app.ui.status.clone(), a.app.ui.status_sets);
    let clicked = copies(&mut a, vec![vec![Event::PointerMoved(at)], vec![click(at, true)], vec![click(at, false)], vec![]]);
    assert_eq!(clicked, [length], "a click copies the value, once");
    assert!(a.app.ui.status_sets != sets && a.app.ui.status != status, "the status bar says it was copied");
    assert_eq!(a.selected(), 1, "the art stays selected");
    assert!(a.app.session.clipboard.is_empty(), "no art copied");
    a.time += 1.0;
    let twice = copies(&mut a, vec![vec![click(at, true)], vec![click(at, false)], vec![click(at, true)], vec![click(at, false)], vec![]]);
    assert_eq!(twice, [length], "a double click copies the value once");
    a.time += 1.0;
    let (from, to) = (text_rect(&out, length).left_center() + vec2(1.0, 0.0), text_rect(&out, length).right_center() - vec2(1.0, 0.0));
    let mut drag = vec![vec![Event::PointerMoved(from)], vec![click(from, true)]];
    drag.extend((1..=4).map(|k| vec![Event::PointerMoved(from + (to - from) * k as f32 / 4.0)]));
    drag.extend([vec![click(to, false)], vec![]]);
    assert!(copies(&mut a, drag).is_empty(), "a drag selects and copies nothing");
    a.time += 1.0;
    let shift = Event::ModifiersChanged(Modifiers::SHIFT);
    let shift_click =
        |at: Pos2, pressed: bool| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::SHIFT };
    let extended = copies(
        &mut a,
        vec![
            vec![shift.clone(), Event::PointerMoved(at)],
            vec![shift_click(at, true)],
            vec![shift_click(at, false)],
            vec![Event::ModifiersChanged(Modifiers::NONE)],
        ],
    );
    assert!(extended.is_empty(), "a Shift-click copies nothing");
    a.time += 1.0;
    // Shift let go in the frame of the release: the click was still a Shift-click.
    let let_go = copies(
        &mut a,
        vec![
            vec![shift, Event::PointerMoved(at)],
            vec![shift_click(at, true)],
            vec![shift_click(at, false), Event::ModifiersChanged(Modifiers::NONE)],
            vec![],
        ],
    );
    assert!(let_go.is_empty(), "a Shift-click copies nothing when Shift is let go in the same frame");
    a.time += 1.0;
    // Released on the length, then moved onto the Paths count in the same frame.
    let there = text_rect(&out, "2").center();
    let moved =
        copies(&mut a, vec![vec![Event::PointerMoved(at)], vec![click(at, true)], vec![click(at, false), Event::PointerMoved(there)], vec![]]);
    assert_eq!(moved, [length], "a click copies the value it was released on, not the one the pointer moved to");
    a.time += 1.0;
    // A click on the Paths count, then a drag across the length, in one frame.
    let (from, to) = (text_rect(&out, length).left_center() + vec2(1.0, 0.0), text_rect(&out, length).right_center() - vec2(1.0, 0.0));
    let both = copies(
        &mut a,
        vec![
            vec![Event::PointerMoved(there)],
            vec![click(there, true), click(there, false), Event::PointerMoved(from), click(from, true), Event::PointerMoved(to), click(to, false)],
            vec![],
        ],
    );
    assert!(!both.iter().any(|t| t == length), "a drag after a click in the same frame does not copy the dragged value");
}

/// The objects of the first layer of the active document.
fn objects(a: &App) -> usize {
    a.app.session.active().unwrap().doc.layers[0].children().unwrap().len()
}

/// #8432: with text selected in another window's label, Copy and then Cut in the main window's next
/// frame copy the art and then cut it: the art Copy runs in the frame of its key, and its text is
/// not taken for a label's copy of the Cut.
#[test]
fn copy_then_cut_with_text_selected_in_another_window_copy_and_cut_the_art() {
    let mut a = App::new();
    select_label_text_in_another_window(&mut a);
    let copy = a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Copy]);
    let cut = a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Cut]);
    a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    assert!(!copied(&copy).iter().chain(&copied(&cut)).any(|t| t == "234 pt"), "no label of the main window copied the text");
    assert!(copied(&copy).iter().any(|t| t.starts_with("<?xml")), "Copy copied the art");
    assert_eq!(objects(&a), 1, "Cut cut the selected object");
}

#[test]
fn cut_left_to_labels_is_dropped_if_home_opens_before_the_next_pass() {
    let mut a = App::new();
    a.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    select_label_text_in_another_window(&mut a);
    a.frame(vec![]);
    let st = a.app.session.active().unwrap();
    let doc = st.doc.clone();
    let undo = st.history.undo.len();
    assert_eq!(a.selected(), 1);

    let cut = a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Cut]);
    assert!(copied(&cut).is_empty());
    assert!(std::sync::Arc::ptr_eq(&doc, &a.app.session.active().unwrap().doc), "Cut waits for the next pass");
    a.app.run("app.home", json!({})).unwrap();
    let after = a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    let st = a.app.session.active().unwrap();
    assert!(std::sync::Arc::ptr_eq(&doc, &st.doc), "the queued Cut leaves the covered document intact");
    assert_eq!(st.history.undo.len(), undo);
    assert!(copied(&after).is_empty());
    assert!(a.app.ui.home.is_some());
}

/// #8432: with text selected in another window's label, a Cut that runs a pass later cuts the
/// object selected when it was pressed, not the objects a Select All in the same frame selected.
/// The objects Select All selected stay selected after it.
#[test]
fn a_cut_left_to_the_labels_cuts_the_selection_it_was_given() {
    let mut a = App::new();
    select_label_text_in_another_window(&mut a);
    assert_eq!(a.selected(), 1);
    a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Cut, press(Key::A, Modifiers::COMMAND)]);
    a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    assert_eq!(objects(&a), 1, "Cut cut only the object selected when it was pressed");
    assert_eq!(a.selected(), 1, "the other object Select All selected stays selected");
}

/// #8432: as above, with two opposite sides of a rectangle direct-selected: the Cut leaves the other
/// two sides as separate paths, which join the objects Select All selected.
#[test]
fn a_cut_left_to_the_labels_keeps_the_pieces_of_a_split_path_selected() {
    let mut a = App::new();
    let rect = a.app.session.active().unwrap().selection.objects[0];
    a.app
        .session
        .select(|_, sel| {
            sel.set([rect]);
            sel.anchors.insert(rect, [(0, 0), (0, 1), (0, 2), (0, 3)].into());
            sel.segments.insert(rect, [(0, 0), (0, 2)].into());
        })
        .unwrap();
    select_label_text_in_another_window(&mut a);
    a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Cut, press(Key::A, Modifiers::COMMAND)]);
    a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    assert_eq!(objects(&a), 3, "two sides of the rectangle and the other rectangle remain");
    assert_eq!(a.selected(), 3, "all three are selected after Select All");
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
