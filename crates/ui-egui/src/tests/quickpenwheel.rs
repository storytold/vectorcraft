//! Ctrl+wheel over the canvas with the Quick Pen tool changes the arc size and leaves the view as it
//! is; the arc size commands step it as `[` and `]` do.

use craft::behavior::CanvasView;
use craft::ui::canvas::{ViewCommands, ViewRequest};
use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, Pos2, TouchPhase, vec2};
use serde_json::json;

use super::taskbar::{Rig, on_canvas};
use crate::VectorcraftApp;

include!("../tests/support/tests/quickpenwheel.rs");

/// A touchpad's motion of `dy` points.
fn pad(phase: TouchPhase, dy: f32, modifiers: Modifiers) -> Event {
    wheel(MouseWheelUnit::Point, dy, phase, modifiers, MouseWheelSource::Trackpad)
}

/// The points of a touchpad's motion that make one wheel line: on macOS a line of the canvas's
/// navigation; on Windows and Linux, where the framework reads a touchpad's Ctrl+scroll as a pinch,
/// egui's line scroll speed.
fn line(rig: &Rig) -> f32 {
    if crate::keymap::platform().is_mac() {
        crate::app::view::navigation(&rig.app().session.prefs).wheel_line
    } else {
        rig.fx.ctx().options(|o| o.input_options.line_scroll_speed)
    }
}

#[test]
fn a_queued_fit_survives_the_first_ctrl_wheel_frame() {
    let mut app = app();
    app.session.prefs.animated_zoom = false;
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        let fitted = view(rig);
        rig.app().run("view.zoomIn", json!({})).unwrap();
        rig.fx.settle();
        assert_ne!(view(rig).zoom, fitted.zoom);
        rig.fx.frame(vec![Event::PointerMoved(center(rig))]);
        rig.app().request_view(ViewRequest::Command(ViewCommands::FitArtboard), None);
        rig.fx.frame(vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 195.0);
        assert_eq!(view(rig), fitted, "the queued fit reaches the stored view in the same frame");
    });
}

/// A touchpad steps once per wheel line of motion: half a line makes no step, the second half of the
/// same gesture makes one, and momentum after it makes none (egui reports momentum on macOS). Half a
/// line in a later turn does not add to the half before it.
#[test]
fn a_touchpad_steps_once_per_wheel_line() {
    let mut app = app();
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        let line = line(rig);
        let still = view(rig);
        rig.fx.hold(ctrl());
        rig.fx.frame(vec![Event::PointerMoved(center(rig))]);
        rig.fx.frame(vec![pad(TouchPhase::Start, 0.0, ctrl())]);
        rig.fx.frame(vec![pad(TouchPhase::Move, line / 2.0, ctrl())]);
        assert_eq!(arc_size(rig), 180.0, "half a line");
        rig.fx.frame(vec![pad(TouchPhase::Move, line / 2.0, ctrl())]);
        assert_eq!(arc_size(rig), 195.0, "a whole line");
        rig.fx.frame(vec![pad(TouchPhase::End, 0.0, ctrl())]);
        if crate::keymap::platform().is_mac() {
            rig.fx.frame(vec![wheel(MouseWheelUnit::Point, 3.0 * line, TouchPhase::Move, ctrl(), MouseWheelSource::Momentum)]);
            assert_eq!(arc_size(rig), 195.0, "momentum makes no step");
        }
        assert_eq!(view(rig), still, "the view stays");

        rig.fx.advance(2.0);
        turn(rig, vec![pad(TouchPhase::Move, line / 2.0, ctrl())]);
        turn(rig, vec![pad(TouchPhase::Move, line / 2.0, ctrl())]);
        assert_eq!(arc_size(rig), 195.0, "two turns of half a line each");
        rig.fx.hold(Modifiers::NONE);
    });
}

/// Shift pressed and let go between two wheel events of a touchpad gesture held with Ctrl counts for
/// the rest of the gesture; Ctrl let go during the gesture still counts until it ends. egui reports a
/// touchpad gesture's phases on macOS; on Windows and Linux the framework reads a touchpad's
/// Ctrl+scroll as a pinch, which carries no phases.
// test-lint: allow never-run touchpad gesture phases reach the app only on macOS
#[cfg(target_os = "macos")]
#[test]
// test-lint: allow never-run egui reports touchpad gesture phases only on macOS
fn keys_held_during_a_touchpad_gesture_count_until_it_ends() {
    let mut app = app();
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        let line = line(rig);
        let both = Modifiers { shift: true, ..ctrl() };
        rig.fx.frame(vec![Event::PointerMoved(center(rig))]);
        rig.fx.frame(vec![pad(TouchPhase::Start, 0.0, ctrl())]);
        rig.fx.frame(vec![pad(TouchPhase::Move, line, ctrl())]);
        assert_eq!(arc_size(rig), 195.0, "a line up with Ctrl");
        rig.fx.frame(vec![pad(TouchPhase::Move, line, Modifiers::NONE)]);
        assert_eq!(arc_size(rig), 210.0, "Ctrl let go still counts");
        rig.fx.frame(vec![Event::ModifiersChanged(both), Event::ModifiersChanged(ctrl())]);
        rig.fx.frame(vec![pad(TouchPhase::Move, line, ctrl())]);
        assert_eq!(arc_size(rig), 210.0, "Shift tapped mid-gesture");
        rig.fx.frame(vec![pad(TouchPhase::End, 0.0, ctrl())]);
    });
}

/// Ctrl+wheel over the Quick Pen toolbar, under a modal window, and for the rest of a turn begun
/// under one, leaves the arc size.
#[test]
fn ctrl_wheel_over_the_toolbar_or_under_a_dialog_makes_no_step() {
    let mut app = app();
    on_canvas(&mut app, |rig| {
        let bar = rig.target("Quick Pen").expect("the toolbar shows").rect;
        turn_at(rig, bar.center(), vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 180.0, "over the toolbar");

        rig.app().run("edit.preferences", json!({})).unwrap();
        rig.fx.settle();
        let at = center(rig);
        rig.fx.frame(vec![Event::PointerMoved(at)]);
        rig.fx.frame(vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 180.0, "under the dialog");
        rig.app().prefs = None;
        rig.fx.frame(vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 180.0, "the rest of a turn begun under the dialog");
        rig.fx.advance(1.5);
        turn(rig, vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 195.0, "a new turn");
    });
}
