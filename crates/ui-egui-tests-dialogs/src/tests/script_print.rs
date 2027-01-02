//! A script's jobs for a printer (`Document.print` without a file): the run lists the print
//! service's printers, and its jobs are sent after it ends, only when the person at the keyboard
//! approves them with a click on Print.

use std::cell::RefCell;
use std::rc::Rc;

use egui::{Pos2, Rect, vec2};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::print::{PrintJob, PrintService, Printer};
use crate::{Services, VectorcraftApp, menus};

include!("../../../ui-egui/src/tests/support/tests/script_print.rs");

/// In the frame that types the first text in the type a run left in edit, a Cmd+Alt chord (Ctrl+Alt off macOS) runs its
/// command, whether it comes before or after the text, and so does a shortcut with Alt alone. A character typed with
/// AltGr goes to the type and runs nothing.
#[test]
fn a_command_chord_with_alt_runs_in_the_frame_of_the_first_typed_text() {
    use egui::{Key, Modifiers};
    let none = Modifiers::NONE;
    let cmd_alt = cmd_alt();
    // Cmd+Alt+Y is Pixel Preview, and nothing is bound to Cmd+Alt+U.
    let mut cases = vec![
        ([tap(Key::A, none, Some("a")), tap(Key::Y, cmd_alt, None)].concat(), "a two", true),
        ([tap(Key::Y, cmd_alt, None), tap(Key::A, none, Some("a"))].concat(), "a two", true),
        // A desktop window reports AltGr as no modifier.
        (tap(Key::E, none, Some("\u{20ac}")), "\u{20ac} two", false),
        (tap(Key::U, cmd_alt, Some("\u{fc}")), "\u{fc} two", false),
        // On the desktop, a command chord can use the right Alt key.
        ([tap(Key::A, none, Some("a")), vec![right_alt(true)], tap(Key::Y, cmd_alt, None)].concat(), "a two", true),
        ([tap(Key::A, none, Some("a")), vec![right_alt(true), right_alt(false)], tap(Key::Y, cmd_alt, None)].concat(), "a two", true),
        ([tap(Key::A, none, Some("a")), tap(Key::Y, cmd_alt, None), vec![right_alt(true), right_alt(false)]].concat(), "a two", true),
    ];
    if !crate::keymap::platform().is_mac() {
        // The text that comes with a chord that runs is the chord's, as in every other frame.
        cases.push(([tap(Key::Y, cmd_alt, Some("\u{fd}")), tap(Key::A, none, Some("a"))].concat(), "a two", true));
    }
    let mut cases: Vec<_> = cases.into_iter().map(|(events, text, runs)| (events, text, runs, "type")).collect();
    // Alt+P chooses the Quick Pen tool, which ends the edit and keeps its text.
    cases.push(([tap(Key::A, none, Some("a")), tap(Key::P, Modifiers::ALT, None)].concat(), "a two", false, "quickPen"));
    for (events, text, runs, tool) in cases {
        let (mut app, id) = frame_of_first_text(|_| {}, events.clone(), |_, _| {});
        assert_eq!(app.ui.view.pixel_preview, runs, "{events:?}");
        assert_eq!(app.session.tool_id(), tool, "{events:?}");
        app.session.keep_typing().unwrap();
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.story_text(vectorcraft_doc::NodeId(id)), text, "{events:?}");
    }
}
