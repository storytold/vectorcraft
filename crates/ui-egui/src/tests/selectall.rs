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

struct App {
    app: VectorcraftApp,
    ctx: egui::Context,
    time: f64,
    /// The window has the keyboard.
    focused: bool,
    /// The accessibility nodes of the latest frame, and the one with the keyboard.
    nodes: Vec<(NodeId, Node)>,
    focus: NodeId,
    /// The text on the platform's clipboard, which the host sends as a paste event in the frame after the app asks for
    /// it (`ViewportCommand::RequestPaste`), as egui-winit does.
    paste: Option<String>,
    asked_paste: bool,
}

impl App {
    /// A document with a 37 pt wide rectangle (selected) and a second, unselected one.
    fn new() -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        Self::over(app)
    }

    /// The same document over `app`, which already has a new document.
    fn over(mut app: VectorcraftApp) -> Self {
        app.run("shape.rectangle", json!({"x": 200, "y": 150, "width": 20, "height": 20})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 37, "height": 40})).unwrap();
        let mut a = Self::bare(app);
        for _ in 0..3 {
            a.frame(vec![]);
        }
        a
    }

    /// `app` in a window of its own, with the access tree on; no frame has run.
    fn bare(app: VectorcraftApp) -> Self {
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        Self { app, ctx, time: 0.0, focused: true, nodes: Vec::new(), focus: NodeId(0), paste: None, asked_paste: false }
    }

    /// One whole app frame with `events`, as the hosts run it; `menu`: a system menu item chosen first, as the macOS
    /// host dispatches it before the app's logic.
    fn frame_with(&mut self, mut events: Vec<Event>, menu: Option<&str>) -> egui::FullOutput {
        self.time += 0.1;
        if std::mem::take(&mut self.asked_paste)
            && let Some(text) = &self.paste
        {
            events.insert(0, Event::Paste(text.clone()));
        }
        let raw = egui::RawInput {
            events,
            time: Some(self.time),
            focused: self.focused,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
            ..Default::default()
        };
        let mut out = crate::testing::part_frame(&mut self.app, &self.ctx, raw, |app, ui| {
            if let Some(id) = menu {
                craft::ui::runtime::commands::fire(ui.ctx(), craft::keymap::CommandRef::new(id), craft::ui::runtime::commands::FireSource::Menu);
            }
            app.tick(ui.ctx());
            app.ui(ui);
        });
        if let Some(update) = out.platform_output.accesskit_update.take() {
            self.focus = update.focus;
            self.nodes = update.nodes;
        }
        self.asked_paste = out.viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::RequestPaste));
        out
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.frame_with(events, None)
    }

    fn menu(&mut self, id: &str) -> egui::FullOutput {
        self.frame_with(vec![], Some(id))
    }

    fn selected(&self) -> usize {
        self.app.session.active().unwrap().selection.objects.len()
    }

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

fn press(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

fn click(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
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

/// The copied texts of a frame's output.
fn copied(out: &egui::FullOutput) -> Vec<String> {
    out.platform_output.commands.iter().filter_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None }).collect()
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

/// The rectangle of the text `text` painted last in a frame's output.
fn text_rect(out: &egui::FullOutput, text: &str) -> Rect {
    crate::tests_labels::text_shapes(out)
        .into_iter()
        .rev()
        .find(|(shape, ..)| shape.galley.text() == text)
        .map(|(shape, transform)| transform * shape.galley.rect.translate(shape.pos.to_vec2()))
        .unwrap_or_else(|| panic!("no {text:?} painted"))
}

/// Document Info open on its Objects category, after a few frames to lay it out: the last frame.
fn show_document_info(a: &mut App) -> egui::FullOutput {
    a.app.ui.doc_info.category = "objects".into();
    a.app.run("window.panel", json!({"panel": "docInfo"})).unwrap();
    let mut out = a.frame(vec![]);
    for _ in 0..3 {
        out = a.frame(vec![]);
    }
    out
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

/// Drag across a label in a window of its own (a floating panel's), selecting its text there. The
/// main window's labels then copy nothing on Copy or Cut, which run on the art a pass later.
fn select_label_text_in_another_window(a: &mut App) {
    let window = egui::ViewportId::from_hash_of("floating panel");
    let rect = std::cell::Cell::new(Rect::NOTHING);
    let pass = |a: &mut App, events: Vec<Event>| {
        a.time += 0.1;
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0));
        let mut input = egui::RawInput { viewport_id: window, events, time: Some(a.time), screen_rect: Some(screen), ..Default::default() };
        input.viewports.insert(window, egui::ViewportInfo { parent: Some(egui::ViewportId::ROOT), ..Default::default() });
        a.ctx.run_ui(input, |ui| rect.set(ui.label("234 pt").rect)).drop_without_applying_deltas();
    };
    pass(a, vec![]);
    let (from, to) = (rect.get().left_center() + vec2(1.0, 0.0), rect.get().right_center() - vec2(1.0, 0.0));
    pass(a, vec![Event::PointerMoved(from)]);
    pass(a, vec![click(from, true)]);
    for k in 1..=4 {
        pass(a, vec![Event::PointerMoved(from + (to - from) * k as f32 / 4.0)]);
    }
    pass(a, vec![click(to, false)]);
    pass(a, vec![]);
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
