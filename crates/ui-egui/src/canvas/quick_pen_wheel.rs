//! Ctrl+wheel over the canvas with the Quick Pen tool: the arc size, in place of the view.
//!
//! Public behavior: Ctrl + scroll on a trackpad makes the arc size larger or smaller, on Windows
//! and on macOS alike
//! ([Quick Pen tool keyboard shortcuts](https://helpx.adobe.com/illustrator/web/add-and-edit-artwork/draw-and-edit-paths/quick-pen-tool-keyboard-shortcuts.html)).
//! VectorCraft's own rules: a mouse wheel turned with Ctrl does the same; a mouse wheel makes one
//! step of 15°, as `[` and `]` do, for each net whole wheel line (at least one for each nonzero share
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
use craft::ui::canvas::CanvasSpace;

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
    // Wheel exposes only the share's signed totals, without individual events or separate up/down
    // counts. Opposite notches in one pass cancel; their order and steps at the arc limits cannot
    // be recovered. Count the net lines the framework reports.
    let d = if wheel.zoom_lines != egui::Vec2::ZERO {
        wheel.zoom_lines.x + wheel.zoom_lines.y
    } else if wheel.scroll.y != 0.0 {
        if wheel.unit == WheelUnit::Line { wheel.lines.y } else { wheel.scroll.y / line }
    } else {
        0.0
    };
    if d.is_finite() { d } else { 0.0 }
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

pub(super) fn control_turn(app: &VectorcraftApp, wheel: &Wheel) -> bool {
    let line = crate::app::view::navigation(&app.session.prefs).wheel_line.max(1.0);
    let mods = if fine(wheel, lines(wheel, line)) { wheel.held } else { wheel.mods };
    let scrolling =
        (wheel.scroll.is_finite() && wheel.scroll != egui::Vec2::ZERO) || (wheel.zoom_lines.is_finite() && wheel.zoom_lines != egui::Vec2::ZERO);
    ctrl_alone(mods, crate::keymap::platform()) && (wheel.claimed || scrolling)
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
/// scroll for the rest of it. A turn is the framework's wheel gesture, and the tool keeps no state of
/// its own: it claims each share it reads (`CanvasSpace::claim_wheel`), recording as `spent.x` the
/// touchpad motion it kept, in wheel lines, so `claimed_spent.x` is the motion of the turn not yet
/// turned into a step.
pub(super) fn arc_size(app: &mut VectorcraftApp, ctx: &egui::Context, space: &CanvasSpace, bar: Option<egui::Rect>) -> bool {
    let Some(w) = space.wheel() else { return false };
    // The framework marks a turn a modal layer held (`modal`); a turn that reaches the canvas while one
    // of the app's own modal windows is up is marked too, and stays muted until the framework starts a
    // new one.
    let app_modal = crate::panel_docking::modal_window_up(app);
    if app_modal {
        space.mark_wheel_modal(ctx);
    }
    let muted = w.modal || app_modal;
    let line = crate::app::view::navigation(&app.session.prefs).wheel_line.max(1.0);
    let over_bar = w.at.zip(bar).is_some_and(|(at, bar)| bar.contains(at));
    let over_content = w.at.is_some_and(|at| space.view.rect.contains(at));
    let quick_pen = app.session.tool_id() == vectorcraft_tools::quickpen::ID;
    let mut taken = w.claimed;
    let mut runs = 0.0;
    if quick_pen && !muted && !over_bar && over_content && control_turn(app, &w) {
        let mut rest = w.claimed_spent.x;
        let made = steps(&w, line, &mut rest);
        // A share of a gesture another scroller owns cannot be claimed; the tool still takes it, as the
        // canvas's output keeps the view for this pass.
        space.claim_wheel(ctx, egui::vec2(rest - w.claimed_spent.x, 0.0));
        taken = true;
        runs = made;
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
    quick_pen && taken
}
