//! Letters that are tool shortcuts, typed while the Type tool edits text: they go into the text, unless a field, a popup
//! or a control the keyboard reached has the keys. Enter is the tool's only while no popup or dialog is open.

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind, TextObject};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::VectorcraftApp;

/// The app's window and the accessibility tree of its last frame.
struct Win {
    app: VectorcraftApp,
    ctx: egui::Context,
    time: f64,
    tree: Option<egui::accesskit::TreeUpdate>,
}

fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
}

fn press(at: Pos2, pressed: bool) -> Event {
    button(at, PointerButton::Primary, pressed)
}

fn key(key: Key, pressed: bool) -> Event {
    Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: Modifiers::NONE }
}

impl Win {
    fn new() -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.prefs.placeholder_text = false;
        app.session.execute("file.new", &json!({"width": 640, "height": 480})).unwrap();
        let app = crate::testing::windowed(app);
        let ctx = app.ui_ctx().clone().unwrap();
        let mut w = Win { app, ctx, time: 0.0, tree: None };
        w.settle();
        w
    }

    /// A window with the Type tool's caret in the type "Seed word", and the type's id.
    fn editing() -> (Self, u64) {
        let mut w = Self::new();
        let id = w.add_type(200.0);
        w.app.select_tool("type");
        w.settle();
        w.click(w.in_text(id));
        w.settle();
        w.assert_types(id, "the click");
        (w, id)
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let out = crate::testing::app_frame(&mut self.app, &self.ctx, raw);
        self.tree = out.platform_output.accesskit_update.or(self.tree.take());
    }

    fn settle(&mut self) {
        for _ in 0..5 {
            self.frame(vec![]);
        }
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at), press(at, true)]);
        self.frame(vec![press(at, false)]);
    }

    fn tap(&mut self, k: Key) {
        self.tap_with(k, Modifiers::NONE);
    }

    fn tap_with(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers }]);
        }
        self.settle();
    }

    /// The centers of the controls the accessibility tree names `name`, in no order.
    fn centers(&self, role: Role, name: &str) -> Vec<Pos2> {
        let nodes = &self.tree.as_ref().unwrap().nodes;
        let bounds = nodes.iter().filter(|(_, n)| n.role() == role && n.label() == Some(name)).filter_map(|(_, n)| n.bounds());
        bounds.map(|b| Pos2::new(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)).collect()
    }

    /// The center of the one control the accessibility tree names `name`.
    #[track_caller]
    fn center(&self, role: Role, name: &str) -> Pos2 {
        let found = self.centers(role, name);
        assert_eq!(found.len(), 1, "one {role:?} is named {name:?}: {found:?}");
        found[0]
    }

    #[track_caller]
    fn click_control(&mut self, role: Role, name: &str) {
        self.click(self.center(role, name));
        self.settle();
    }

    /// The role and name of the focused control.
    fn focused(&self) -> Option<(Role, &str)> {
        let tree = self.tree.as_ref()?;
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus)?;
        Some((node.role(), node.label().unwrap_or_default()))
    }

    /// Adds the type "Seed word" at the height `y` and returns its id.
    fn add_type(&mut self, y: f64) -> u64 {
        let made = self.app.session.execute("text.create", &json!({"x": 260, "y": y, "text": "Seed word", "size": 36}));
        made.unwrap()["id"].as_u64().unwrap()
    }

    fn type_object(&self, id: u64) -> &TextObject {
        match &self.app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => t,
            _ => panic!("not type"),
        }
    }

    fn text(&self, id: u64) -> String {
        self.type_object(id).plain_text()
    }

    /// A point of the window on the second letter of the type `id`.
    fn in_text(&self, id: u64) -> Pos2 {
        let t = self.type_object(id);
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let on_letter = layout.glyphs[1].origin + craft_geom::Vec2::new(4.0, -6.0);
        self.app.canvas_view().unwrap().to_screen(t.xf * on_letter)
    }

    /// Types F, V and T, each a tool or screen mode shortcut, and returns whether they went into the type `id`, after
    /// checking that they either all did or none did.
    fn types(&mut self, id: u64, after: &str) -> bool {
        let before = self.text(id);
        let (tool, mode) = (self.app.session.tool_id().to_owned(), self.app.ui.screen_mode);
        let was_editing = self.app.session.tool_wants_text();
        for (k, t) in [(Key::F, "f"), (Key::V, "v"), (Key::T, "t")] {
            self.frame(vec![key(k, true), Event::Text(t.into())]);
            self.frame(vec![key(k, false)]);
        }
        self.settle();
        let text = self.text(id);
        let typed = text.len() == before.len() + 3 && text.contains("fvt");
        assert!(typed || text == before, "after {after}: {before:?} became {text:?}");
        let shown = (self.app.session.tool_id(), self.app.ui.screen_mode, self.app.session.tool_wants_text());
        assert_eq!(shown, (tool.as_str(), mode, was_editing), "after {after}: a letter changed the tool, screen mode or edit state");
        typed
    }

    fn assert_types(&mut self, id: u64, after: &str) {
        assert!(self.types(id, after), "after {after}: the letters go into {:?}", self.text(id));
    }
}

/// Pasted type, rotated or set vertical, takes the letters typed after a click of the Type tool or a double-click of the
/// Selection tool in it (#12262).
#[test]
fn letters_go_into_pasted_rotated_and_vertical_type() {
    for (angle, vertical) in [(0.0, false), (45.0, false), (90.0, false), (180.0, false), (0.0, true)] {
        for tool in ["type", "selection"] {
            let case = format!("{tool} in pasted type at {angle} degrees, vertical {vertical}");
            let mut w = Win::new();
            let original = w.add_type(200.0);
            if vertical {
                w.app.session.execute("type.orientation.vertical", &json!({})).unwrap();
            }
            if angle != 0.0 {
                w.app.session.execute("object.rotate", &json!({"angle": angle})).unwrap();
            }
            w.app.session.execute("edit.copy", &json!({})).unwrap();
            w.app.session.execute("edit.paste", &json!({})).unwrap();
            let pasted = w.app.session.active().unwrap().selection.objects.to_vec();
            assert!(pasted.len() == 1 && pasted[0] != NodeId(original), "{case}: the copy is selected");
            let id = pasted[0].0;
            w.app.select_tool(tool);
            w.settle();
            let at = w.in_text(id);
            w.click(at);
            if tool == "selection" {
                w.click(at);
            }
            w.settle();
            assert!(w.app.session.tool_wants_text(), "{case}: the edit starts");
            w.assert_types(id, &case);
        }
    }
}

/// A press on a panel's button that takes no text leaves the edit its letters (#12262).
#[test]
fn letters_go_into_the_text_after_a_click_on_a_formatting_button() {
    let (mut w, id) = Win::editing();
    w.click_control(Role::Button, "Align center");
    w.assert_types(id, "a click on Align center");
}

/// A context menu, a list, a task bar menu, a panel's popup and a dialog closed with Escape give the letters back to the
/// edit they were opened in, and have the keys while they are open.
#[test]
fn letters_go_into_the_text_after_a_popup_closes() {
    let (mut w, id) = Win::editing();
    let at = w.in_text(id);
    w.frame(vec![Event::PointerMoved(at), button(at, PointerButton::Secondary, true)]);
    w.frame(vec![button(at, PointerButton::Secondary, false)]);
    w.settle();
    assert!(w.app.dialog_has_keys(), "the context menu is open");
    w.tap(Key::Escape);
    assert!(!w.app.dialog_has_keys(), "Escape closes the context menu");
    w.assert_types(id, "the context menu");

    // The task bar, which is over the canvas, and the Properties panel have controls of the same names.
    for (role, name, in_bar) in [(Role::ComboBox, "Style", true), (Role::ComboBox, "Style", false), (Role::Button, "More Options", true)] {
        let name_in = format!("{name} in the {}", if in_bar { "task bar" } else { "Properties panel" });
        let canvas = w.app.canvas_view().unwrap().rect;
        let mut found = w.centers(role, name);
        found.retain(|at| canvas.contains(*at) == in_bar);
        assert_eq!(found.len(), 1, "one control is {name_in}: {found:?}");
        w.click(found[0]);
        w.settle();
        assert!(w.app.dialog_has_keys(), "{name_in} is open");
        // Escape closes the popup, not the edit: the popup has the keys.
        w.tap(Key::Escape);
        assert!(!w.app.dialog_has_keys(), "Escape closes {name_in}");
        assert!(w.app.session.tool_wants_text(), "the edit goes on after {name_in}");
        w.assert_types(id, &name_in);
    }

    // The first Escape leaves the field the popup opened on, the second closes the popup.
    w.click_control(Role::Link, "Stroke");
    w.tap(Key::Escape);
    assert!(w.app.dialog_has_keys(), "the first Escape leaves the popup open");
    w.tap(Key::Escape);
    assert!(!w.app.dialog_has_keys(), "the second Escape closes it");
    assert!(w.app.session.tool_wants_text(), "the edit goes on after the Stroke popup");
    w.assert_types(id, "the Stroke popup");

    w.tap_with(Key::K, Modifiers::COMMAND);
    assert!(w.app.dialog_has_keys(), "the Preferences dialog is open");
    w.tap(Key::Escape);
    assert!(!w.app.dialog_has_keys(), "Escape closes the dialog");
    w.assert_types(id, "the Preferences dialog");
}

/// A panel opened from the icon column leaves the letters to the edit, as a docked panel does.
#[test]
fn letters_go_into_the_text_while_a_panel_shows_in_its_flyout() {
    let (mut w, id) = Win::editing();
    w.click_control(Role::Button, "Stroke");
    assert_eq!(w.app.ui.open_panel.as_deref(), Some("stroke"), "the panel is open");
    w.assert_types(id, "a click on the Stroke icon");
    assert_eq!(w.app.ui.open_panel.as_deref(), Some("stroke"), "typing leaves the panel open");
}

/// The Character panel starts with selects, which read typed letters. A click on its icon gives them no focus, so F goes
/// on through the screen modes and V picks its tool while the panel shows.
#[test]
fn letter_shortcuts_run_while_the_character_panel_shows_in_its_flyout() {
    let mut w = Win::new();
    w.app.select_tool("rectangle");
    w.click_control(Role::Button, "Character");
    assert_eq!(w.app.ui.open_panel.as_deref(), Some("character"), "the panel is open");
    let mut letter = |k: Key, t: &str| {
        w.frame(vec![key(k, true), Event::Text(t.into())]);
        w.frame(vec![key(k, false)]);
        w.settle();
        (w.app.ui.screen_mode, w.app.session.tool_id().to_owned())
    };
    assert_eq!(letter(Key::V, "v"), (0, "selection".to_owned()), "V picks the Selection tool");
    assert_eq!(letter(Key::F, "f").0, 1, "the first F shows full screen with the menu bar");
    assert_eq!(letter(Key::F, "f").0, 2, "the second F shows full screen");
}

/// A tool used by holding its key gives way to the one before it when the key is let go, also while a panel shows in its
/// icon column's flyout.
#[test]
fn a_held_tool_key_returns_while_a_panel_shows_in_its_flyout() {
    let mut w = Win::new();
    w.app.select_tool("rectangle");
    w.click_control(Role::Button, "Character");
    assert_eq!(w.app.ui.open_panel.as_deref(), Some("character"), "the panel is open");
    w.frame(vec![key(Key::V, true), Event::Text("v".into())]);
    for _ in 0..20 {
        w.frame(vec![]);
    }
    assert_eq!(w.app.session.tool_id(), "selection", "V is held for a second");
    w.frame(vec![key(Key::V, false)]);
    w.settle();
    assert_eq!(w.app.session.tool_id(), "rectangle", "V is up");
    assert_eq!(w.app.ui.open_panel.as_deref(), Some("character"), "the panel stays open");
}

/// With the Selection tool and selected art Enter opens the Move dialog, but not under a popup or a dialog in which
/// nothing has the focus.
#[test]
fn enter_opens_no_tool_dialog_under_a_popup_or_a_dialog() {
    for over in ["nothing", "a popup", "a dialog"] {
        let mut w = Win::new();
        w.app.session.execute("shape.rectangle", &json!({"x": 260, "y": 200, "width": 120, "height": 80})).unwrap();
        w.app.select_tool("selection");
        w.settle();
        match over {
            "a popup" => {
                w.click_control(Role::Link, "Stroke");
                // This Escape leaves the field that the popup opened on.
                w.tap(Key::Escape);
            }
            "a dialog" => {
                crate::dialogs::confirm::tell(&mut w.app, "Test", "");
                w.settle();
                w.ctx.memory_mut(|memory| {
                    if let Some(focused) = memory.focused() {
                        memory.surrender_focus(focused);
                    }
                });
            }
            _ => {}
        }
        assert_eq!(w.app.dialog_has_keys(), over != "nothing", "{over} is open");
        w.tap(Key::Enter);
        let opened = crate::tests::picks::open_dialogs(&w.app).iter().any(|dialog| dialog.key.as_deref() == Some("object.move"));
        assert_eq!(opened, over == "nothing", "Enter under {over}");
    }
}

/// A list opened in a panel's flyout and closed with Escape gives the letters back while the panel stays open.
#[test]
fn letters_go_into_the_text_after_a_list_in_a_flyout_closes() {
    let (mut w, id) = Win::editing();
    w.click_control(Role::Button, "Character");
    assert_eq!(w.app.ui.open_panel.as_deref(), Some("character"), "the panel is open");
    // The task bar and the Properties panel have a Style list too, on other layers than the flyout.
    let flyout = w.ctx.layer_id_at(w.center(Role::Tab, "Character"));
    let mut lists = w.centers(Role::ComboBox, "Style");
    lists.retain(|at| w.ctx.layer_id_at(*at) == flyout);
    assert_eq!(lists.len(), 1, "the flyout has one Style list: {lists:?}");
    w.click(lists[0]);
    w.settle();
    assert!(w.app.dialog_has_keys(), "the list is open");
    w.tap(Key::Escape);
    assert!(!w.app.dialog_has_keys(), "Escape closes the list");
    assert_eq!(w.app.ui.open_panel.as_deref(), Some("character"), "the panel stays open");
    w.assert_types(id, "the Style list in the flyout");
}

/// A letter typed while a press away from the text is held, before the release ends the edit, does not go into the text.
#[test]
fn a_letter_during_a_press_away_from_the_text_stays_out_of_it() {
    let (mut w, id) = Win::editing();
    let before = w.text(id);
    let away = w.app.canvas_view().unwrap().to_screen(craft_geom::Point::new(300.0, 400.0));
    w.frame(vec![Event::PointerMoved(away), press(away, true)]);
    w.frame(vec![]);
    assert!(w.app.session.tool_busy(), "the Type tool is handling the press");
    assert!(w.app.session.tool_wants_text(), "the edit is active while the press is held");
    w.frame(vec![key(Key::Q, true), Event::Text("q".into())]);
    w.frame(vec![key(Key::Q, false)]);
    assert_eq!(w.text(id), before);
    w.frame(vec![press(away, false)]);
    assert!(!w.app.session.tool_busy(), "the release finishes the press");
    assert!(!w.app.session.tool_wants_text(), "clicking away ends the edit");
}

/// A letter that arrives in the frame after a click whose press and release came in one frame goes into the text, and
/// so does one in the frame of the release.
#[test]
fn a_letter_right_after_a_click_in_the_text_goes_into_it() {
    let (mut w, id) = Win::editing();
    let at = w.in_text(id);
    let mode = w.app.ui.screen_mode;
    let letter = || [key(Key::F, true), Event::Text("f".into())];
    let before = w.text(id).len();

    w.frame(vec![Event::PointerMoved(at), press(at, true), press(at, false)]);
    w.frame(letter().into());
    w.frame(vec![key(Key::F, false)]);
    w.settle();
    assert_eq!((w.text(id).len(), w.app.ui.screen_mode), (before + 1, mode), "after a click in one frame");

    w.frame(vec![Event::PointerMoved(at), press(at, true)]);
    w.frame([press(at, false)].into_iter().chain(letter()).collect());
    w.frame(vec![key(Key::F, false)]);
    w.settle();
    assert_eq!((w.text(id).len(), w.app.ui.screen_mode), (before + 2, mode), "in the frame of the release");
}

/// A letter in the frame after a press in other type goes into that type, not into the one edited before.
#[test]
fn a_letter_right_after_a_press_in_other_type_goes_into_it() {
    let (mut w, first) = Win::editing();
    let second = w.add_type(320.0);
    w.settle();
    let at = w.in_text(second);
    let (before, mode) = ((w.text(first), w.text(second)), w.app.ui.screen_mode);
    w.frame(vec![Event::PointerMoved(at), press(at, true)]);
    w.frame(vec![key(Key::F, true), Event::Text("f".into())]);
    w.frame(vec![key(Key::F, false), press(at, false)]);
    w.settle();
    assert_eq!((w.text(first), w.app.ui.screen_mode), (before.0, mode));
    assert_eq!(w.text(second).len(), before.1.len() + 1, "{:?}", w.text(second));
}

/// A control that Shift+Tab reached in the frame of a click's release keeps the focus when the list it opens closes.
#[test]
fn a_control_reached_right_after_a_click_keeps_the_keys() {
    let (mut w, id) = Win::editing();
    let field = w.center(Role::SpinButton, "Font size");
    let tab = |pressed| Event::Key { key: Key::Tab, physical_key: None, pressed, repeat: false, modifiers: Modifiers::SHIFT };
    w.frame(vec![Event::PointerMoved(field), press(field, true)]);
    w.frame(vec![press(field, false), tab(true)]);
    w.frame(vec![tab(false)]);
    w.settle();
    assert_eq!(w.focused(), Some((Role::ComboBox, "Style")), "Shift+Tab reaches the list");
    w.tap(Key::Space);
    assert!(w.app.dialog_has_keys(), "Space opens the list");
    w.tap(Key::Escape);
    assert!(!w.app.dialog_has_keys(), "Escape closes the list");
    assert_eq!(w.focused(), Some((Role::ComboBox, "Style")), "the list keeps the focus");
    assert!(!w.types(id, "a list opened with the keyboard"), "the list has the keys");

    let style = w.type_object(id).first_style().font_style;
    w.tap(Key::Space);
    assert!(w.app.dialog_has_keys(), "Space reopens the list");
    w.click_control(Role::ListBoxOption, &style);
    assert!(!w.app.dialog_has_keys(), "clicking a style closes the list");
    assert_eq!(w.focused(), Some((Role::ComboBox, "Style")), "the combo box keeps focus after clicking a style");
    assert!(!w.types(id, "clicking a style"), "the combo box has the keys");
}

/// Clicking a formatting button outside a keyboard-opened list closes it and returns the keys to the edit.
#[test]
fn letters_go_into_the_text_after_a_click_outside_a_keyboard_opened_list() {
    let (mut w, id) = Win::editing();
    w.click_control(Role::SpinButton, "Font size");
    w.tap_with(Key::Tab, Modifiers::SHIFT);
    assert_eq!(w.focused(), Some((Role::ComboBox, "Style")), "Shift+Tab reaches the list");
    w.tap(Key::Space);
    assert!(w.app.dialog_has_keys(), "Space opens the list");
    w.click_control(Role::Button, "Align center");
    assert!(!w.app.dialog_has_keys(), "clicking Align center closes the list");
    w.assert_types(id, "clicking Align center outside the list");
}

/// The canvas keeps the focus that Tab moved to it, so its own keys (the Menu key) stay in reach.
#[test]
fn the_canvas_reached_by_keyboard_keeps_focus_during_an_edit() {
    let (mut w, _) = Win::editing();
    let canvas = crate::canvas::canvas_id(crate::doc_windows::current(&w.app).unwrap());
    w.click_control(Role::SpinButton, "Font size");
    let canvas_focused = |w: &Win| w.ctx.memory(|m| m.has_focus(canvas));
    for _ in 0..100 {
        if canvas_focused(&w) {
            break;
        }
        w.tap_with(Key::Tab, Modifiers::NONE);
    }
    assert!(canvas_focused(&w), "Tab reaches the canvas and leaves the focus on it");
    assert!(w.app.session.tool_wants_text(), "the edit is still active");
    w.tap_with(Key::F10, Modifiers::SHIFT);
    assert!(w.app.dialog_has_keys(), "Shift+F10 opens the context menu");
    w.tap(Key::Escape);
    assert!(!w.app.dialog_has_keys(), "Escape closes the context menu");
    assert!(canvas_focused(&w), "the canvas keeps focus after the context menu closes");
    assert!(w.app.session.tool_wants_text(), "the edit is still active after the context menu closes");
}

/// The edit takes no keys from a text field, from a control that the keyboard reached, or from such a control once the
/// list it opened closes.
#[test]
fn a_field_and_a_control_the_keyboard_reached_keep_the_keys() {
    let (mut w, id) = Win::editing();
    w.click_control(Role::SpinButton, "Font size");
    assert!(!w.types(id, "a click in the Font size field"), "the field has the keys");
    w.tap_with(Key::ArrowDown, Modifiers::ALT);
    assert!(w.app.dialog_has_keys(), "Alt+Down opens the field's sizes");
    w.tap(Key::Escape);
    assert!(!w.app.dialog_has_keys(), "Escape closes the sizes");
    assert!(!w.types(id, "the field's sizes"), "the field has the keys again");

    // Shift+Tab from the field goes back to the list before it.
    for _ in 0..4 {
        if w.focused() != Some((Role::ComboBox, "Style")) {
            w.tap_with(Key::Tab, Modifiers::SHIFT);
        }
    }
    assert_eq!(w.focused(), Some((Role::ComboBox, "Style")), "Shift+Tab reaches the list");
    w.tap(Key::Space);
    assert!(w.app.dialog_has_keys(), "Space opens the list");
    w.tap(Key::Escape);
    assert!(!w.app.dialog_has_keys(), "Escape closes the list");
    assert_eq!(w.focused(), Some((Role::ComboBox, "Style")), "the list keeps the focus");
    assert!(!w.types(id, "a list opened with the keyboard"), "the list has the keys");
}
