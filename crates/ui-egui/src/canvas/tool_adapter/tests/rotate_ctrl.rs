//! Rotate's Ctrl axis lock in the canvas adapter: the physical Control key comes from the modifiers the canvas
//! already passes in, not from the keyboard read after the button came up.

use craft::keymap::Mods;
use craft::ui::canvas::ToolPointer;
use vectorcraft_tools::PointerKind;

use super::{context, view};
use crate::canvas::tool_adapter::{pointer_event, uses_physical_ctrl};

/// The physical Control key is kept in `ctrl` even where the normalised modifiers report it as Cmd.
#[test]
fn a_pointer_event_keeps_the_physical_control_key() {
    let view = view();
    let cx = context(view);
    let ctx = crate::testing::ui_context();
    craft::ui::testing::windows::set_os(&ctx, craft::keymap::Platform::Windows);
    let at = egui::pos2(250.0, 175.0);
    // Off macOS egui reports Ctrl as Cmd: the normalised modifiers have `ctrl` false.
    let cmd = Mods { cmd: true, ..Mods::NONE };
    let pointer = ToolPointer::new(at, craft::behavior::PointerButton::Primary, 0.0).mods(cmd);
    let ev = pointer_event(&ctx, PointerKind::Drag, &pointer, &cx, true);
    // Off macOS the folded Cmd is cleared so a Ctrl-held Rotate press is not lent to Selection.
    assert!(ev.mods.ctrl && !ev.mods.cmd, "{:?}", ev.mods);
    let ev = pointer_event(&ctx, PointerKind::Drag, &pointer, &cx, false);
    assert!(ev.mods.cmd && !ev.mods.ctrl, "{:?}", ev.mods);
}

/// The physical Control key is only propagated for Rotate's axis lock, and only when the preference and Smart
/// Guides are on; otherwise every tool keeps the normalised modifier contract, so Selection's Ctrl+Shift pattern
/// transform stays governed by its own preference and a Ctrl-held Rotate press still borrows a selection tool.
#[test]
fn physical_control_is_scoped_to_rotate() {
    use vectorcraft_engine::{Prefs, ViewInfo};
    let on = Prefs { rotation_ctrl_axis_lock: true, ..Prefs::default() };
    let off = Prefs::default();
    let no_snapping = Prefs { allow_snapping: false, ..on.clone() };
    let view = ViewInfo { smart_guides: true, ..ViewInfo::default() };
    let no_guides = ViewInfo { smart_guides: false, ..view };
    let pixel = ViewInfo { pixel_preview: true, ..view };
    assert!(uses_physical_ctrl("rotate", &on, &view), "Rotate's axis lock needs the preference and Smart Guides");
    assert!(!uses_physical_ctrl("rotate", &off, &view), "without the preference Ctrl lends a selection tool");
    assert!(!uses_physical_ctrl("rotate", &on, &no_guides), "without Smart Guides Ctrl lends a selection tool");
    assert!(!uses_physical_ctrl("rotate", &on, &pixel), "with Pixel Preview Ctrl lends a selection tool");
    assert!(!uses_physical_ctrl("rotate", &no_snapping, &view), "with Allow Snapping off Ctrl lends a selection tool");
    for tool in ["selection", "directSelection", "groupSelection", "rectangle", "scale"] {
        assert!(!uses_physical_ctrl(tool, &on, &view), "{tool} keeps the normalised modifiers");
    }
}
