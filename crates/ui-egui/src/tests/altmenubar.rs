//! Preferences › General › Alt Key Selects the Menu Bar (`altSelectsMenuBar`, #11413): on Windows and Linux a lone Alt
//! and Alt with a menu's letter reach the in-window menu bar only while the preference is on; it is off until someone
//! turns it on. F10 reaches the bar either way, and a letter on the bar F10 focused opens its menu.

use egui::{Event, Key, Modifiers};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use craft::ui::menu::bar;

/// The window as on Windows, where the menus are in the window, with General › Alt Key Selects the Menu Bar set to
/// `alt_keys` (`None`: never set), and a 400 × 300 document when `document`.
struct Window {
    app: VectorcraftApp,
    ctx: egui::Context,
    time: f64,
}

impl Window {
    fn new(document: bool, alt_keys: Option<bool>) -> Self {
        let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
        if document {
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        }
        if let Some(alt_keys) = alt_keys {
            app.run("prefs.set", json!({"key": "altSelectsMenuBar", "value": alt_keys})).unwrap();
        }
        let ctx = crate::testing::ui_context();
        craft::ui::testing::windows::set_os(&ctx, craft::host::target::Os::Windows);
        let mut w = Self { app, ctx, time: 0.0 };
        w.frame(vec![]);
        w.frame(vec![]);
        w
    }

    /// One headless frame of the whole window, a tenth of a second after the last one, with `events`.
    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.1;
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let raw = egui::RawInput { screen_rect: Some(rect), time: Some(self.time), events, ..Default::default() };
        crate::testing::app_frame(&mut self.app, &self.ctx, raw);
    }

    /// Alt pressed and released with no other key, a frame each, and a frame after.
    fn alt_tap(&mut self) {
        self.frame(vec![Event::ModifiersChanged(Modifiers::ALT)]);
        self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        self.frame(vec![]);
    }

    /// A press and release of `key` with `modifiers` held, then a frame with the modifiers let go and one after.
    fn key(&mut self, key: Key, modifiers: Modifiers) {
        if modifiers != Modifiers::NONE {
            self.frame(vec![Event::ModifiersChanged(modifiers)]);
        }
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![event(true), event(false)]);
        self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        self.frame(vec![]);
    }

    /// Two Escapes: they close a menu and take the keyboard off the bar.
    fn leave_bar(&mut self) {
        self.key(Key::Escape, Modifiers::NONE);
        self.key(Key::Escape, Modifiers::NONE);
        assert!(!bar::is_focused(&self.ctx) && !bar::is_open(&self.ctx), "the Escapes leave the bar");
    }
}

/// With no document open, so that no canvas takes the Alt tap, a lone Alt gives the menu bar the keyboard only while
/// the preference is on, which it is not until it is set; F10 gives it the keyboard either way.
#[test]
fn a_lone_alt_selects_the_menu_bar_only_while_the_preference_is_on() {
    for (alt_keys, on) in [(None, false), (Some(true), true), (Some(false), false)] {
        let mut w = Window::new(false, alt_keys);
        assert!(!bar::is_focused(&w.ctx), "{alt_keys:?}: the bar starts without the keyboard");
        w.alt_tap();
        assert_eq!(bar::is_focused(&w.ctx), on, "{alt_keys:?}: a lone Alt selects the menu bar only while the preference is on");
        let mut w = Window::new(false, alt_keys);
        w.key(Key::F10, Modifiers::NONE);
        assert!(bar::is_focused(&w.ctx), "{alt_keys:?}: F10 selects the menu bar");
    }
}

/// With a document open, Alt+F opens the File menu only while the preference is on, which it is not until it is set.
/// F10 and then F open it either way.
#[test]
fn alt_with_a_letter_opens_a_menu_only_while_the_preference_is_on() {
    for (alt_keys, on) in [(None, false), (Some(true), true), (Some(false), false)] {
        let mut w = Window::new(true, alt_keys);
        w.key(Key::F, Modifiers::ALT);
        assert_eq!(bar::is_open(&w.ctx), on, "{alt_keys:?}: Alt+F opens File only while the preference is on");
        if on {
            w.leave_bar();
        }
        assert!(!bar::is_open(&w.ctx), "{alt_keys:?}: no menu is open");
        w.key(Key::F10, Modifiers::NONE);
        w.key(Key::F, Modifiers::NONE);
        assert!(bar::is_open(&w.ctx), "{alt_keys:?}: F10 and then F open File");
    }
}
