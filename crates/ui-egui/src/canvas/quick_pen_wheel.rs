//! Ctrl+wheel over the canvas with the Quick Pen tool: the arc size, in place of the view.
//!
//! Public behavior: Ctrl + scroll on a trackpad makes the arc size larger or smaller, on Windows
//! and on macOS alike
//! ([Quick Pen tool keyboard shortcuts](https://helpx.adobe.com/illustrator/web/add-and-edit-artwork/draw-and-edit-paths/quick-pen-tool-keyboard-shortcuts.html)).
//! VectorCraft's own rules: a mouse wheel turned with Ctrl does the same; a mouse wheel makes one
//! step of 15°, as `[` and `]` do, for each notch (each whole wheel line, at least one for each share
//! of wheel motion the canvas reads), and a touchpad makes one step for each wheel line of its
//! gesture's motion; up makes the arc larger and down smaller, and sideways motion makes no step
//! (with Ctrl on Windows and Linux, where the wheel reaches the canvas as a zoom, sideways motion
//! counts as up and down); and momentum after the fingers lift makes no step.
//!
//! Everything here is read from the canvas's share of the framework's wheel (`space.wheel()`): its
//! modifiers, its device, its motion in lines (`lines`, or `zoom_lines` for a wheel that reaches the
//! canvas as a zoom), its gesture's motion so far (`gathered`, `zoom_gathered`), the keys held during
//! the gesture (`held`) and whether the gesture began under a modal window (`modal`).

use craft::behavior::{Wheel, WheelSource, WheelUnit};
use craft::keymap::{Mods, Platform};

use super::{VectorcraftApp, json};

/// Most steps one share of the wheel makes: from 1° to 359° is fewer than 24 steps of 15°.
const MOST_STEPS: f32 = 24.0;

/// How far a line's worth of motion may fall short of a whole line and still count as one.
const LINE_SLACK: f32 = 1e-3;

/// The Control key alone: Ctrl on Windows and Linux, which the keymap folds into `cmd`, and the
/// Control key on macOS, where `cmd` is ⌘.
fn ctrl_alone(m: Mods, os: Platform) -> bool {
    let control = if os.is_mac() { m.ctrl && !m.cmd } else { m.cmd && !m.ctrl };
    control && !(m.alt || m.shift)
}

/// The share's up and down motion in wheel lines, up positive. A wheel turned with egui's zoom
/// modifier (Ctrl on Windows and Linux) reaches the canvas as a zoom, and the framework counts its
/// lines in `zoom_lines`; sideways motion there adds to up and down, as egui's zoom factor does.
/// Points of a touchpad or a browser are lines of `line` points.
fn lines(wheel: &Wheel, line: f32) -> f32 {
    let d = if wheel.zoom_lines != egui::Vec2::ZERO {
        wheel.zoom_lines.x + wheel.zoom_lines.y
    } else if wheel.scroll.y != 0.0 {
        if wheel.unit == WheelUnit::Line { wheel.lines.y } else { wheel.scroll.y / line }
    } else {
        0.0
    };
    if d.is_finite() { d } else { 0.0 }
}

/// A wheel turn the Quick Pen tool reads, from the framework's gesture: whether a modal window was up
/// during it, whether the tool took it, and the touchpad motion it took, in wheel lines, not yet
/// turned into a step.
#[derive(Clone, Copy, Default, PartialEq)]
struct ArcTurn {
    muted: bool,
    taken: bool,
    rest: f32,
}

/// Whether `wheel`, of `lines` wheel lines, comes from a touchpad and not from a mouse wheel's
/// notches. egui names the source on macOS and reports it unknown elsewhere. There, point motion
/// (Wayland, a Windows precision touchpad) and line motion that is not whole lines (Windows and X11)
/// count as a touchpad. A browser reports a mouse wheel in points, so the web build counts only line
/// motion that is not whole lines.
fn fine(wheel: &Wheel, lines: f32) -> bool {
    match wheel.source {
        WheelSource::Trackpad | WheelSource::Momentum => true,
        WheelSource::Unknown if wheel.unit == WheelUnit::Point => !cfg!(target_arch = "wasm32"),
        WheelSource::Unknown => (lines - lines.round()).abs() >= LINE_SLACK,
        _ => false,
    }
}

/// Whole lines in `v`, toward zero, with [`LINE_SLACK`] for rounding.
fn whole(v: f32) -> f32 {
    (v + LINE_SLACK * v.signum()).trunc()
}

/// The steps `wheel` makes, up positive: a mouse wheel's whole lines, at least one; one for a share
/// of points or pages from a mouse; and for a touchpad the whole lines of the motion the tool took in
/// this turn, with the fraction kept in `rest`. Momentum after the fingers lift makes no step.
fn steps(wheel: &Wheel, line: f32, rest: &mut f32) -> f32 {
    if wheel.source == WheelSource::Momentum {
        return 0.0;
    }
    let d = lines(wheel, line);
    if d == 0.0 {
        return 0.0;
    }
    if fine(wheel, d) {
        *rest += d;
        let steps = whole(*rest);
        *rest -= steps;
        return steps.clamp(-MOST_STEPS, MOST_STEPS);
    }
    let notches = if wheel.unit == WheelUnit::Line { (d.abs() + LINE_SLACK).trunc() } else { 1.0 };
    d.signum() * notches.clamp(1.0, MOST_STEPS)
}

/// With the Quick Pen tool active, the wheel share the canvas read this pass (`wheel`), turned with
/// the Control key alone and not over the Quick Pen toolbar (`bar`), makes the arc size larger (up)
/// or smaller (down). A touchpad gesture counts the keys held at any point of it, keys tapped
/// between its events included. No step is made while a modal window is up, nor for the rest of a
/// turn begun under one. Returns true while the tool takes the turn, so the view does not zoom or
/// scroll for the rest of it. A turn is the framework's wheel gesture.
pub(super) fn arc_size(app: &mut VectorcraftApp, wheel: Option<Wheel>, bar: Option<egui::Rect>) -> bool {
    let Some(w) = wheel else { return false };
    let id = egui::Id::unique("quick-pen-arc-turn");
    // The framework's first share of a gesture gathers only itself.
    let first = w.gathered == w.scroll && w.zoom_gathered == w.zoom_lines;
    let before = if first { ArcTurn::default() } else { app.ui_ctx.as_ref().and_then(|ctx| ctx.data(|d| d.get_temp(id))).unwrap_or_default() };
    let mut turn = before;
    // The framework marks a turn a modal layer held (`modal`); a turn that reached the canvas while
    // one of the app's own modal windows was up stays muted until the framework starts a new one.
    turn.muted |= w.modal || crate::panel_docking::modal_window_up(app);
    let line = crate::app::view::navigation(&app.session.prefs).wheel_line.max(1.0);
    let mods = if fine(&w, lines(&w, line)) { w.held } else { w.mods };
    let over_bar = w.at.zip(bar).is_some_and(|(at, bar)| bar.contains(at));
    let quick_pen = app.session.tool_id() == vectorcraft_tools::quickpen::ID;
    let mut runs = 0.0;
    if quick_pen && !turn.muted && !over_bar && ctrl_alone(mods, crate::keymap::platform()) {
        turn.taken = true;
        runs = steps(&w, line, &mut turn.rest);
    }
    if (first || turn != before)
        && let Some(ctx) = &app.ui_ctx
    {
        ctx.data_mut(|d| d.insert_temp(id, turn));
    }
    let cmd = if runs > 0.0 { "tool.quickPen.arcLarger" } else { "tool.quickPen.arcSmaller" };
    for _ in 0..(runs.abs() as u32) {
        match app.run(cmd, json!({})) {
            Ok(serde_json::Value::Bool(true)) => {}
            Ok(_) => break,
            Err(e) => {
                app.ui.status = e;
                break;
            }
        }
    }
    quick_pen && turn.taken
}
