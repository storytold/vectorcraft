//! A shortcut recorded in the Keyboard Shortcuts dialog, pressed after the dialog closes.

use craft::keymap::Overrides;
use egui::accesskit::{Node, Role};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
use serde_json::json;

use crate::keymap::{command_of, stored_key};
use crate::{VectorcraftApp, shortcut_editor};

const SEARCH: &str = "help.commandPalette";

/// The app in a window large enough for the whole dialog.
struct Window {
    app: VectorcraftApp,
    ctx: egui::Context,
}

impl Window {
    fn new(app: VectorcraftApp) -> Self {
        let app = crate::testing::windowed(app);
        let ctx = app.ui_ctx.clone().unwrap();
        let mut window = Window { app, ctx };
        window.idle();
        window
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<Node> {
        let time = self.ctx.input(|i| i.time) + 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
            focused: true,
            time: Some(time),
            events,
            ..Default::default()
        };
        let out = crate::testing::app_frame(&mut self.app, &self.ctx, raw);
        out.platform_output.accesskit_update.map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default()
    }

    /// Three frames without input; the nodes of the last.
    fn idle(&mut self) -> Vec<Node> {
        self.frame(vec![]);
        self.frame(vec![]);
        self.frame(vec![])
    }

    /// Clicks the dialog's button whose name starts with `name`.
    fn click(&mut self, name: &str) {
        let nodes = self.idle();
        let dialog = nodes.iter().find(|n| n.role() == Role::Dialog).and_then(Node::bounds).expect("the dialog is open");
        let inside = |b: &egui::accesskit::Rect| b.x0 >= dialog.x0 && b.x1 <= dialog.x1 && b.y0 >= dialog.y0 && b.y1 <= dialog.y1;
        let named = nodes.iter().filter(|n| n.role() == Role::Button && n.label().is_some_and(|label| label.starts_with(name)));
        let b = named.filter_map(Node::bounds).find(inside).unwrap_or_else(|| panic!("the dialog has the button {name}"));
        let pos = Pos2::new(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for event in [Event::PointerMoved(pos), button(true), button(false)] {
            self.frame(vec![event]);
        }
    }

    /// Shift and the key at `physical`, which types a question mark on the layout.
    fn question_mark(&mut self, physical: Key) {
        let modifiers = Modifiers::SHIFT;
        let key = |pressed| Event::Key { key: Key::Questionmark, physical_key: Some(physical), pressed, repeat: false, modifiers };
        self.frame(vec![Event::ModifiersChanged(modifiers)]);
        self.frame(vec![key(true), Event::Text("?".into())]);
        self.frame(vec![key(false), Event::ModifiersChanged(Modifiers::NONE)]);
    }

    fn escape(&mut self) {
        let key = |pressed| Event::Key { key: Key::Escape, physical_key: Some(Key::Escape), pressed, repeat: false, modifiers: Modifiers::NONE };
        self.frame(vec![key(true)]);
        self.frame(vec![key(false)]);
    }

    /// Whether the key opens Search Commands, which is closed again.
    fn opens_search(&mut self, physical: Key) -> bool {
        self.idle();
        self.question_mark(physical);
        std::mem::take(&mut self.app.ui.palette_open)
    }

    /// The shortcuts set for Search Commands.
    fn set_shortcuts(&self) -> Option<Vec<String>> {
        self.app.shortcut_overrides.get(&stored_key(SEARCH)).map(<[String]>::to_vec)
    }
}

/// How the dialog closes.
#[derive(Clone, Copy, Debug)]
enum Close {
    Ok,
    Cancel,
    Escape,
    Button,
}

/// #16859: a second shortcut that the dialog records for Search Commands runs it as soon as OK has closed the dialog, on a
/// US and on a German keyboard. Closing without a Save takes the shortcut back. After every way to close, saved or not,
/// the window has the shortcuts that the app loads at the next start.
#[test]
fn a_shortcut_added_in_the_dialog_runs_once_the_dialog_closes() {
    let ways = [
        (false, Close::Ok),
        (false, Close::Cancel),
        (false, Close::Escape),
        (false, Close::Button),
        (true, Close::Cancel),
        (true, Close::Escape),
        (true, Close::Button),
    ];
    for (layout, physical) in [("US", Key::Slash), ("German", Key::Minus)] {
        for (saved, close) in ways {
            let case = format!("{layout}, saved {saved}, {close:?}");
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            // A set of the user's own, which Save writes to without asking for a name.
            let mut own = Overrides::new();
            assert!(own.insert(stored_key("view.grid"), vec!["F8".to_owned()]));
            app.ui.shortcut_sets.save_as("Mine", own, &shortcut_editor::BUILTINS).unwrap();
            shortcut_editor::use_active_set(&mut app);
            let mut w = Window::new(app);
            assert!(!w.opens_search(physical), "{case}: the key runs nothing before");
            let before = w.set_shortcuts();
            w.app.run("edit.keyboardShortcuts", json!({})).unwrap();
            w.idle();
            w.app.shortcuts_dialog.as_mut().unwrap().state.select(&command_of(SEARCH));
            w.click("New shortcut:");
            w.question_mark(physical);
            w.click("Assign");
            w.idle();
            assert_ne!(w.set_shortcuts(), before, "{case}: the shortcut is assigned");
            if saved {
                w.click("Save");
            }
            match close {
                Close::Ok => w.click("OK"),
                Close::Cancel => w.click("Cancel"),
                Close::Escape => w.escape(),
                Close::Button => w.click("Close"),
            }
            w.idle();
            assert!(w.app.shortcuts_dialog.is_none(), "{case}: the dialog closes");
            let runs = w.opens_search(physical);
            if !saved {
                assert_eq!(runs, matches!(close, Close::Ok), "{case}: whether the key runs Search Commands");
            }
            let mut again = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            again.ui = serde_json::from_value(serde_json::to_value(&w.app.ui).unwrap()).unwrap();
            shortcut_editor::use_active_set(&mut again);
            let mut again = Window::new(again);
            assert_eq!(w.set_shortcuts(), again.set_shortcuts(), "{case}: the shortcuts of the next start");
            assert_eq!(runs, again.opens_search(physical), "{case}: the key at the next start");
        }
    }
}
