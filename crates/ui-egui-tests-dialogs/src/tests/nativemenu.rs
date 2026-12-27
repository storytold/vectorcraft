//! The native menu bar's app side (`menus::native`), tested on every platform with a fake backend:
//! when the app reads the menus again, the Settings pages the Mac layout lists, and the key
//! equivalents the menus hand back.

use std::cell::RefCell;
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::menu::{Backend, Chord, Dispatch, Event as MenuEvent, Item, MenuBar, NativeMenu};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, vec2};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, menus};

include!("../../../ui-egui/src/tests/support/tests/nativemenu.rs");

impl Mac {
    /// AppKit chose an item by its key equivalent `sc`. A paste the menu asks the host for
    /// (`ViewportCommand::RequestPaste`) comes in the next frame, as egui-winit sends it for a
    /// clipboard that holds a picture and no text.
    fn key_equivalent(&mut self, sc: &str) -> egui::FullOutput {
        self.fake.report(MenuEvent::Key(Chord::parse(sc).unwrap()));
        let out = self.frame(vec![]);
        let asked = out.viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::RequestPaste));
        if !asked {
            return out;
        }
        let picture = std::sync::Arc::new(egui::ColorImage::filled([1, 1], egui::Color32::BLUE));
        self.frame(vec![Event::PasteImage(picture)])
    }

    /// Where the document's point (`x`, `y`) is on the screen.
    fn on_canvas(&self, x: f64, y: f64) -> Pos2 {
        self.app.canvas_view().expect("the canvas was shown").to_screen(craft_geom::Point::new(x, y))
    }

    /// The canvas's rectangle on the screen.
    fn canvas_rect(&self) -> Rect {
        self.app.canvas_view().expect("the canvas was shown").rect
    }

    /// Run `n` frames, each with the events that `step` returns (`step` may act on the app first),
    /// and return the number of frames in which the app read the menus.
    fn reads(&mut self, n: usize, mut step: impl FnMut(&mut Mac, usize) -> Vec<Event>) -> usize {
        let synced = self.fake.synced();
        for i in 0..n {
            let events = step(self, i);
            self.frame(events);
        }
        self.fake.synced() - synced
    }

    /// Press on the selected rectangle and move the pointer 8 points to the right: the Selection
    /// tool's move begins. Returns where the press was.
    fn start_move(&mut self) -> Pos2 {
        let start = self.on_canvas(38.5, 40.0);
        self.frame(vec![Event::PointerMoved(start), click(start, true)]);
        self.frame(vec![Event::PointerMoved(start + vec2(8.0, 0.0))]);
        assert!(self.app.session.in_interaction(), "the move began");
        start
    }

    /// Open the Rotate dialog with Preview on: the rotation previews on the canvas.
    fn rotate_preview(&mut self) {
        menus::invoke(&mut self.app, "object.rotate", json!({}));
        self.frame(vec![]);
        crate::tests_synthetic::control(&mut self.app, &self.ctx, "ui.dialog.set", json!({"field": "preview", "value": true}));
        self.frame(vec![]);
        assert!(self.app.session.in_interaction(), "the rotation previews");
    }

    /// Set `n` new angles in the open dialog through the control port, one a frame, and return the
    /// number of frames in which the app read the menus.
    fn angles(&mut self, n: usize) -> usize {
        self.reads(n, |m, i| {
            crate::tests_synthetic::control(&mut m.app, &m.ctx, "ui.dialog.set", json!({"field": "angle", "value": 10 * (i + 1)}));
            vec![]
        })
    }
}

fn click(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

/// Each step of a drag previews the move as a new revision: the menus aren't read again for it
/// while the button is held, and are read when the button is released, with Undo naming the move.
#[test]
fn a_drag_reads_the_menus_when_it_is_released() {
    let (m, (read, synced, ended, released)) = undisturbed(|m| {
        let start = m.start_move();
        let read = m.reads(6, |_, i| vec![Event::PointerMoved(start + vec2(8.0 * (i + 2) as f32, 0.0))]);
        let synced = m.fake.synced();
        m.frame(vec![click(start + vec2(56.0, 0.0), false)]);
        (read, synced, !m.app.session.in_interaction(), m.fake.synced())
    });
    assert_eq!(read, 0, "the menus weren't read at any step of the drag");
    assert!(ended);
    assert_eq!(released, synced + 1, "the menus were read on the release");
    assert_eq!(find(&m.fake.last(), "edit.undo").label, "Undo Move Rectangle");
}

/// Escape ends a Rectangle tool drag while its button is still held: the menus are read then, with
/// the preview's rectangle gone (nothing selected, so Cut is off), and not at the steps before.
#[test]
fn escape_during_a_drag_reads_the_menus() {
    let (m, read) = undisturbed(|m| {
        m.app.run("select.none", json!({})).unwrap();
        m.app.run("tool.select", json!({"tool": "rectangle"})).unwrap();
        let start = m.on_canvas(200.0, 150.0);
        m.frame(vec![Event::PointerMoved(start), click(start, true)]);
        m.frame(vec![Event::PointerMoved(start + vec2(10.0, 10.0))]);
        assert!(m.app.session.in_interaction(), "the rectangle is being drawn");
        let read = m.reads(6, |_, i| vec![Event::PointerMoved(start + vec2(10.0, 10.0) * (i + 2) as f32)]);
        let cut = find(&m.fake.last(), "edit.cut").enabled;
        let synced = m.fake.synced();
        m.frame(vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        (read, cut, synced, !m.app.session.in_interaction(), m.fake.synced())
    });
    let (read, cut, synced, dropped, escaped) = read;
    assert_eq!(read, 0, "the menus weren't read at any step of the drag");
    assert!(cut, "the preview's rectangle is selected");
    assert!(dropped, "Escape dropped the rectangle");
    assert_eq!(escaped, synced + 1, "the menus were read");
    assert!(!find(&m.fake.last(), "edit.cut").enabled, "nothing is selected");
}

/// A move dragged off the canvas onto a panel stops being a move with its button still held
/// (`canvas::drag_art_out`): the menus are read then, without a release or a key, and Undo still
/// names the step before the drag.
#[test]
fn a_move_dragged_onto_a_panel_reads_the_menus() {
    // The whole drag, the wait over the panel and the release run undisturbed: a generation bumped
    // by a test running alongside would read the menus once more.
    let (m, (undo, read, synced, waits, over, dropped, released)) = undisturbed(|m| {
        let undo = find(&m.fake.last(), "edit.undo").label.clone();
        let start = m.start_move();
        let read = m.reads(4, |_, i| vec![Event::PointerMoved(start + vec2(8.0 * (i + 2) as f32, 0.0))]);
        let synced = m.fake.synced();
        let panel = Pos2::new(m.canvas_rect().right() + 40.0, start.y);
        // Over a panel the move waits: the menus keep the interaction's state.
        m.frame(vec![Event::PointerMoved(panel)]);
        let (waits, over) = (m.app.session.in_interaction(), m.fake.synced());
        // Released over the panel, the move is dropped and the menus are read.
        m.frame(vec![click(panel, false)]);
        (undo, read, synced, waits, over, !m.app.session.in_interaction(), m.fake.synced())
    });
    assert_eq!(read, 0, "the menus weren't read at any step of the drag");
    assert!(waits, "the move waits over the panel");
    assert_eq!(over, synced, "the menus weren't read");
    assert!(dropped, "the move was dropped");
    assert_eq!(released, synced + 1, "the menus were read");
    assert_eq!(find(&m.fake.last(), "edit.undo").label, undo);
}

/// A dialog previews each angle that the control port sets, and the menus aren't read for the
/// angles: `ui.dialog.cancel` on the control port ends the preview, and the menus are read then,
/// without a release or a key.
#[test]
fn a_control_port_cancel_of_a_dialog_preview_reads_the_menus() {
    let (_m, (read, synced, closed, after)) = undisturbed(|m| {
        m.rotate_preview();
        let read = m.angles(4);
        let synced = m.fake.synced();
        crate::tests_synthetic::control(&mut m.app, &m.ctx, "ui.dialog.cancel", json!({}));
        m.frame(vec![]);
        (read, synced, !m.app.session.in_interaction() && !m.app.any_dialog_open(), m.fake.synced())
    });
    assert_eq!(read, 0, "the menus weren't read while the dialog previewed the angles");
    assert!(closed);
    assert_eq!(after, synced + 1, "the menus were read");
}

/// OK applies the rotation a dialog previews as one undo step: the menus are read then, with Undo
/// naming it, and not for the angles previewed before. Once the dialog's angle field no longer takes
/// the keys, the menus are sent once more without the text-editing gate.
#[test]
fn applying_a_dialog_preview_reads_the_menus() {
    let (m, (read, synced, applied, closed, after)) = undisturbed(|m| {
        m.rotate_preview();
        let read = m.angles(4);
        let synced = m.fake.synced();
        crate::tests_synthetic::control(&mut m.app, &m.ctx, "ui.dialog.confirm", json!({}));
        // The OK enters the next frame's pass and applies there; the dialog's layer and the preview's interaction are
        // gone two frames later.
        m.frame(vec![]);
        m.frame(vec![]);
        let applied = m.fake.synced();
        // The frame after the field gives up the keys sets the gate.
        for _ in 0..4 {
            if !m.ctx.egui_wants_keyboard_input() {
                break;
            }
            m.frame(vec![]);
        }
        m.frame(vec![]);
        (read, synced, applied, !m.app.session.in_interaction() && !m.app.any_dialog_open(), m.fake.synced())
    });
    assert_eq!(read, 0, "the menus weren't read while the dialog previewed the angles");
    assert!(closed);
    assert_eq!(applied, synced + 1, "the menus were read");
    assert_eq!(after, synced + 2, "and sent once more when the gate changed");
    assert_eq!(find(&m.fake.last(), "edit.undo").label, "Undo Rotate Rectangle");
}

/// Fonts that come in after the menus were read (the installed fonts' scan ending, #5483) make the
/// next frame read them again, with no click or key, so Type › Font lists them.
#[test]
fn fonts_that_load_read_the_menus_again() {
    use vectorcraft_text::test_fonts as t;
    let db = vectorcraft_text::FontDb::global();
    // A test font no other test loaded yet, so adding it changes the fonts.
    let fonts = [t::vertical_font(true), t::two_axis_font(), t::variable_font()];
    let mut m = Mac::new(true);
    let synced = m.fake.synced();
    assert!(fonts.into_iter().flatten().any(|data| db.add_font(data) > 0), "one of the test fonts is new to the font database");
    m.frame(vec![]);
    assert!(m.fake.synced() > synced, "the menus were read again");
}

/// #5159: ⌘V chosen by the menu bar's key equivalent pastes a picture another app copied (a
/// screenshot): AppKit gives the key-down to the menu, so the window never reports the key, and
/// the release the key equivalent makes is what tells the paste. Each press pastes once.
#[test]
fn a_key_equivalent_paste_pastes_a_picture_from_another_app() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_engine::cmd::clipboard::PNG;
    let (mut app, board) = super::sysclip::app();
    super::sysclip::copy_elsewhere(&board, vec![(PNG, super::sysclip::blue_png())]);
    let fake = Fake::default();
    app.services.native_menu = Some(NativeMenu::new(Box::new(fake.clone())));
    let mut m = Mac { app, fake, ctx: crate::testing::ui_context(), time: 0.0 };
    for _ in 0..3 {
        m.frame(vec![]);
    }
    let images = |m: &Mac| {
        let d = &m.app.session.active().unwrap().doc;
        d.layers[0].children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).count()
    };
    for n in 1..=2 {
        m.key_equivalent("Cmd+V");
        m.frame(vec![]);
        m.frame(vec![]);
        assert_eq!(images(&m), n, "press {n} pastes one picture");
    }
}

/// AppKit handles a menu shortcut's key-down before winit delivers the matching key-up.
/// The two must reach the same input batch, even if this frame can have only one pass.
#[test]
fn a_native_undo_and_redo_key_equivalent_each_change_the_canvas_once() {
    let mut m = Mac::new(true);
    m.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    let id = m.app.run("shape.rectangle", json!({"x": 200, "y": 150, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    m.frame(vec![]);
    for (chord, shift, present) in [("Cmd+Z", false, false), ("Cmd+Shift+Z", true, true)] {
        let modifiers = craft::keymap::Mods { shift, ..craft::keymap::Mods::CMD }.to_egui(craft::keymap::egui::platform(&m.ctx));
        m.fake.report(MenuEvent::Key(Chord::parse(chord).unwrap()));
        m.frame(vec![Event::Key { key: Key::Z, physical_key: Some(Key::Z), pressed: false, repeat: false, modifiers }]);
        assert_eq!(m.app.session.active().unwrap().doc.node(id).is_some(), present, "{chord} with the native key-up");
        m.frame(vec![]);
        assert_eq!(m.app.session.active().unwrap().doc.node(id).is_some(), present, "{chord} was applied once");
    }
}
