//! The Eyedropper's press on the canvas, let go in the window and outside it.

use egui::{Key, Modifiers, Pos2, pos2, vec2};
use vectorcraft_tools::distort::perspective::widget::WidgetPlace;
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};

use super::{app, finish, paints, srgba, undo_len};
use crate::tests::panel_harness::Panel;

use super::super::*;

const DESKTOP: Pos2 = pos2(-20.0, -20.0);

/// A canvas with the Eyedropper active and a blue rectangle selected, and where a red one shows on the screen.
fn canvas() -> (Panel, Pos2) {
    let (mut app, _) = app();
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    for (at, color) in [(10, "#ff0000"), (100, "#0000ff")] {
        app.run("shape.rectangle", json!({"x": at, "y": at, "width": 20, "height": 20})).unwrap();
        app.run("paint.setFill", json!({"color": color})).unwrap();
    }
    app.select_tool("eyedropper");
    let panel = Panel::new(app, crate::canvas::show);
    let red = panel.app().canvas_view().unwrap().to_screen(craft_geom::Point::new(20.0, 20.0));
    (panel, red)
}

/// The fill, the stroke and the number of undo steps.
fn state(panel: &Panel) -> ((String, String), usize) {
    let app = panel.app();
    (paints(&app), undo_len(&app))
}

/// The running capture ends in `color`.
fn answer(panel: &Panel, color: &str) {
    let ctx = panel.ctx().clone();
    finish(&mut panel.app(), &ctx, Ok(srgba(color)));
}

/// Nothing is captured before the release. The color becomes the active fill or stroke as one undo step, and nothing
/// of the object under the press is copied.
#[test]
fn a_press_let_go_outside_the_window_samples_the_screen() {
    for stroke in [false, true] {
        let (mut panel, red) = canvas();
        if stroke {
            panel.app().run("paint.toggleActive", json!({"fill": false})).unwrap();
        }
        let before = state(&panel);
        panel.drag_hold_between(red, DESKTOP);
        assert!(!panel.app().screen_pick.busy(), "no capture while the button is down");
        assert_eq!(state(&panel), before);
        panel.release();
        assert!(panel.app().screen_pick.busy());
        assert_eq!(state(&panel), before, "nothing changes until the color arrives");

        answer(&panel, "#123456");
        let mut expected = before.clone();
        *(if stroke { &mut expected.0.1 } else { &mut expected.0.0 }) = "#123456".into();
        expected.1 += 1;
        assert_eq!(state(&panel), expected);
        assert!(!panel.app().screen_pick.busy(), "nothing is captured afterward");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(state(&panel), before);
    }
}

/// Automation cannot read the screen by letting a press go outside the window.
#[test]
fn a_release_that_automation_sent_captures_nothing() {
    let (panel, _) = canvas();
    let ctx = panel.ctx().clone();
    let before = state(&panel);
    let mut app = panel.app();
    app.ui.answering_control = true;
    released_outside(&mut app, &ctx, DESKTOP, true);
    app.ui.answering_control = false;
    assert!(!app.screen_pick.busy());
    assert!(app.ui.status.contains("only the person"), "{}", app.ui.status);
    drop(app);
    assert_eq!(state(&panel), before);
}

/// The color goes to the paint that was active at the release, whatever tool and paint are active when it arrives, and
/// is a step of its own during another tool's drag.
#[test]
fn the_color_goes_where_the_release_put_it() {
    let (mut panel, red) = canvas();
    let before = state(&panel);
    panel.drag_hold_between(red, DESKTOP);
    panel.release();
    panel.app().run("paint.toggleActive", json!({"fill": false})).unwrap();
    panel.app().select_tool("selection");
    let blue = panel.app().canvas_view().unwrap().to_screen(craft_geom::Point::new(110.0, 110.0));
    panel.drag_hold_between(blue, blue + vec2(30.0, 30.0));
    assert!(panel.app().session.in_interaction(), "the blue rectangle moves");
    answer(&panel, "#123456");
    panel.release();
    assert_eq!(state(&panel), (("#123456".to_owned(), before.0.1), before.1 + 2), "the color and the move");
}

/// Background work that is done while the button is down does not change the document or activate another until the
/// Eyedropper has the click, and a press that lost its document holds back nothing.
#[test]
fn background_work_waits_for_a_waiting_press() {
    let (mut panel, red) = canvas();
    assert!(crate::opening::may_switch(&mut panel.app()));
    panel.press_at_next_frame(red);
    assert!(!crate::opening::may_switch(&mut panel.app()));
    panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    {
        let mut app = panel.app();
        assert!(app.canvas.screen_press.is_some(), "the canvas has not run since");
        assert!(!crate::canvas::busy_tool(&app));
        assert!(crate::opening::may_switch(&mut app));
    }
    panel.release();
    assert!(crate::opening::may_switch(&mut panel.app()));
}

/// Revert keeps the document's uid and replaces its content, so a press made before it holds back nothing and does
/// nothing when it is let go, in the window or outside it.
#[test]
fn a_press_made_before_a_revert_does_nothing() {
    for outside in [false, true] {
        let (mut panel, red) = canvas();
        let before = state(&panel);
        if outside {
            panel.drag_hold_between(red, DESKTOP);
        } else {
            panel.press_at_next_frame(red);
        }
        assert!(crate::canvas::press_held(&panel.app()), "outside {outside}: the press waits");
        panel.app().session.active_mut().unwrap().reverts += 1;
        assert!(crate::opening::may_switch(&mut panel.app()), "outside {outside}: the press holds back nothing");
        panel.release();
        assert!(!panel.app().screen_pick.busy(), "outside {outside}: no pick starts");
        assert_eq!(state(&panel), before, "outside {outside}: nothing is copied");
    }
}

/// Until the button is let go the Eyedropper counts as busy, so no key but the zoom keys runs a command and the click
/// still reaches the tool.
#[test]
fn a_waiting_press_keeps_the_keys() {
    let (mut panel, red) = canvas();
    panel.press_at_next_frame(red);
    assert!(crate::canvas::busy_tool(&panel.app()));
    assert!(crate::canvas::press_held(&panel.app()), "the Eyedropper's own key does not choose it again");
    panel.release();
    assert!(!crate::canvas::busy_tool(&panel.app()));
}

/// A click, and a drag that ends in the window, copy the attributes of the object under the press.
#[test]
fn a_press_let_go_in_the_window_copies_the_object_under_it() {
    for dragged in [false, true] {
        let (mut panel, red) = canvas();
        let steps = state(&panel).1;
        if dragged {
            panel.drag_hold_between(red, red + vec2(40.0, 60.0));
        } else {
            panel.press_at_next_frame(red);
        }
        panel.release();
        assert_eq!((state(&panel).0.0, state(&panel).1), ("#ff0000".to_owned(), steps + 1), "dragged {dragged}");
        assert!(!panel.app().screen_pick.busy());
    }
}

/// A view that moves while the button is down, and brings the Plane Switching Widget over the point of the press, does
/// not turn the click into one on the widget.
#[test]
fn a_waiting_press_keeps_the_view_it_was_made_in() {
    let (mut panel, red) = canvas();
    panel.app().run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    panel.app().select_tool("eyedropper");
    let (grid, before) = (current_grid(&panel), state(&panel));
    panel.press_at_next_frame(red);
    assert!(panel.app().canvas.screen_press.is_some());
    {
        let mut app = panel.app();
        let pressed = app.canvas_view().unwrap().to_doc(red);
        let face = right_face(&app);
        app.view_mut().unwrap().center += pressed - face;
        let moved = right_face(&app);
        assert!(moved.distance(pressed) < 0.1, "the widget came over the press: {moved:?}, {pressed:?}");
    }
    panel.release();
    assert_eq!(current_grid(&panel).plane, grid.plane);
    assert_eq!((state(&panel).0.0, state(&panel).1), ("#ff0000".to_owned(), before.1 + 1));
}

fn current_grid(panel: &Panel) -> PerspectiveGrid {
    PerspectiveGrid::current(&panel.app().session.doc().unwrap().doc)
}

/// The center of the Plane Switching Widget's right face in the document.
fn right_face(app: &VectorcraftApp) -> craft_geom::Point {
    let (doc, view) = (&app.session.doc().unwrap().doc, app.view_info());
    let place = WidgetPlace { screen: view.screen.as_ref(), corner: app.session.prefs.perspective_widget.position };
    let (faces, _) = PerspectiveGrid::current(doc).widget_at(doc, 1.0 / view.zoom, place);
    let (_, [a, _, c, _]) = faces.into_iter().find(|(plane, _)| *plane == Plane::Right).unwrap();
    a.midpoint(c)
}

/// Escape ends the press: letting go outside the window afterward does nothing.
#[test]
fn escape_cancels_the_press() {
    let (mut panel, red) = canvas();
    let before = state(&panel);
    panel.drag_hold_between(red, DESKTOP);
    assert!(panel.app().canvas.screen_press.is_some());
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(panel.app().canvas.screen_press.is_none());
    panel.release();
    assert!(!panel.app().screen_pick.busy());
    assert_eq!(state(&panel), before);
}

/// Where the screen cannot be captured, the press acts at once and a release outside the window says so.
#[test]
fn without_a_capture_the_press_acts_at_once_and_the_release_says_so() {
    let (mut panel, red) = canvas();
    let ctx = panel.ctx().clone();
    {
        let mut app = panel.app();
        app.run("ui.sampleScreenColor", json!({})).unwrap();
        finish(&mut app, &ctx, Err(craft::platform::screen::ScreenError::Unsupported));
        assert!(!available(&app));
        app.status("");
    }
    let steps = state(&panel).1;
    panel.drag_hold_between(red, DESKTOP);
    let copied = state(&panel);
    assert_eq!((copied.0.0.as_str(), copied.1), ("#ff0000", steps + 1));
    assert_ne!(panel.app().ui.status, NO_SAMPLER, "only the release says so");
    panel.release();
    assert_eq!(panel.app().ui.status, NO_SAMPLER);
    assert!(!panel.app().screen_pick.busy());
    assert_eq!(state(&panel), copied);
}
