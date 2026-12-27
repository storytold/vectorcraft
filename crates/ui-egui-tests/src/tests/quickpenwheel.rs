//! Ctrl+wheel over the canvas with the Quick Pen tool changes the arc size and leaves the view as it
//! is; the arc size commands step it as `[` and `]` do.

use craft::behavior::CanvasView;
use craft_geom::SubPath;
use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, Pos2, TouchPhase, vec2};
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::taskbar::{Rig, on_canvas};
use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/quickpenwheel.rs");

fn click_doc(rig: &Rig, x: f64, y: f64) {
    let mut app = rig.app();
    let v = app.view_info();
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
    }
}

fn paths(app: &VectorcraftApp) -> Vec<SubPath> {
    let mut v = vec![];
    app.session.active().unwrap().doc.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            v.extend(path.subpaths.iter().cloned());
        }
    });
    v
}

fn undo_len(rig: &Rig) -> usize {
    rig.app().session.active().unwrap().history.undo.len()
}

/// Ctrl+wheel with the Quick Pen tool: a notch up makes the last sharp-corner arc 15° larger and
/// notches down make it 15° smaller per notch, each as one undo step; the view neither zooms nor
/// scrolls. With Shift or Alt added the wheel leaves the arc size; without Ctrl it scrolls the view.
#[test]
fn ctrl_wheel_changes_the_arc_size_and_not_the_view() {
    let mut app = app();
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        click_doc(rig, 100.0, 150.0);
        click_doc(rig, 200.0, 150.0);
        let drawn = paths(&rig.app())[0].clone();
        let undo = undo_len(rig);
        let still = view(rig);

        turn(rig, vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 195.0);
        assert_ne!(paths(&rig.app())[0], drawn, "the last arc changed");
        assert_eq!(paths(&rig.app()).len(), 1);
        assert_eq!(undo_len(rig), undo + 1);
        assert_eq!(view(rig), still, "Ctrl+wheel did not zoom or scroll");

        turn(rig, vec![notch(-1.0, ctrl()), notch(-1.0, ctrl())]);
        assert_eq!(arc_size(rig), 165.0, "two notches down");
        assert_eq!(undo_len(rig), undo + 3);
        assert_eq!(view(rig), still);

        for modifiers in [Modifiers { shift: true, ..ctrl() }, Modifiers { alt: true, ..ctrl() }] {
            turn(rig, vec![notch(1.0, modifiers)]);
            assert_eq!(arc_size(rig), 165.0, "{modifiers:?}");
        }

        let still = view(rig);
        turn(rig, vec![notch(1.0, Modifiers::NONE)]);
        assert_eq!(arc_size(rig), 165.0, "a plain wheel");
        assert_ne!(view(rig), still, "a plain wheel scrolls the view");
    });
}

/// The first claimed share keeps both the stored view and the tool host's document point.
#[test]
fn the_first_ctrl_wheel_frame_keeps_the_view_and_pointer() {
    let mut app = app();
    app.ui.view.rulers = true;
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        let at = center(rig) + vec2(80.0, 40.0);
        rig.fx.frame(vec![Event::PointerMoved(at)]);
        let still = view(rig);
        let point = rig.app().hover_doc.expect("the pointer is over the canvas");
        let win = crate::doc_windows::current(&rig.app()).unwrap();
        let id = crate::canvas::canvas_id(win);
        let shown = craft::ui::canvas::ToolHost::shown_space(rig.fx.ctx(), id).unwrap().view;
        rig.fx.frame(vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 195.0);
        assert_eq!(view(rig).zoom, still.zoom, "the first share keeps the zoom");
        assert_eq!(view(rig).center, still.center, "the first share keeps the pan");
        assert_eq!(view(rig).rect, still.rect, "the content stays inside the rulers");
        assert_eq!(craft::ui::canvas::ToolHost::shown_space(rig.fx.ctx(), id).unwrap().view, shown, "the tool host sees the saved view");
        assert_eq!(rig.app().hover_doc, Some(point), "the tool host uses the saved view in the same frame");
    });
}

#[test]
fn the_toolbar_keeps_its_anchor_on_the_first_ctrl_wheel_frame() {
    let mut app = app();
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        click_doc(rig, 100.0, 150.0);
        rig.fx.settle();
        let bar = rig.target("Quick Pen").unwrap().rect;
        rig.fx.frame(vec![Event::PointerMoved(center(rig) + vec2(-120.0, -80.0))]);
        rig.fx.frame(vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 195.0);
        assert_eq!(rig.target("Quick Pen").unwrap().rect, bar, "the toolbar maps its anchor through the saved space");
    });
}

#[test]
fn a_claimed_wheel_makes_no_step_outside_the_content() {
    let mut app = app();
    app.ui.view.rulers = true;
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        rig.fx.frame(vec![Event::PointerMoved(center(rig))]);
        let still = view(rig);
        rig.fx.frame(vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 195.0);
        let outside = egui::pos2(still.rect.left() - 1.0, still.rect.center().y);
        rig.fx.frame(vec![Event::PointerMoved(outside)]);
        rig.fx.frame(vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 195.0, "a share over a ruler makes no step");
        assert_eq!(view(rig), still, "the claimed gesture still keeps the view");
        rig.fx.frame(vec![Event::PointerMoved(center(rig))]);
        rig.fx.frame(vec![notch(1.0, ctrl())]);
        assert_eq!(arc_size(rig), 210.0, "the gesture resumes inside the content");
    });
}

#[test]
fn a_native_pinch_with_control_zooms_the_view() {
    let mut app = app();
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        rig.fx.hold(ctrl());
        rig.fx.frame(vec![Event::PointerMoved(center(rig))]);
        let still = view(rig);
        rig.fx.frame(vec![Event::Zoom(1.25)]);
        assert!(view(rig).zoom > still.zoom, "a native pinch keeps its zoom");
        assert_eq!(arc_size(rig), 180.0);
        let zoomed = view(rig);
        rig.fx.frame(vec![Event::Zoom(1.25)]);
        assert!(view(rig).zoom > zoomed.zoom, "the pinch was not claimed as an arc gesture");
        rig.fx.hold(Modifiers::NONE);
    });
}

/// Opposite notches in one frame use the framework's net lines and keep the tool host's view.
#[test]
fn opposite_notches_use_the_frameworks_reported_net_motion() {
    let mut app = app();
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        rig.fx.frame(vec![Event::PointerMoved(center(rig) + vec2(80.0, 40.0))]);
        let win = crate::doc_windows::current(&rig.app()).unwrap();
        let id = crate::canvas::canvas_id(win);
        let shown = craft::ui::canvas::ToolHost::shown_space(rig.fx.ctx(), id).unwrap().view;
        for (start, notches, expected) in
            [(345, vec![1.0, -1.0], 345.0), (345, vec![1.0, 1.0, -1.0], 345.0), (180, vec![1.0, -1.0], 180.0), (180, vec![1.0, 1.0, -1.0], 195.0)]
        {
            rig.app().run("tool.setOption", json!({"key": "turn", "value": start})).unwrap();
            rig.fx.frame(notches.into_iter().map(|dy| notch(dy, ctrl())).collect());
            assert_eq!(arc_size(rig), expected, "the framework reports net lines, including at the arc limit");
            assert_eq!(craft::ui::canvas::ToolHost::shown_space(rig.fx.ctx(), id).unwrap().view, shown, "mixed notches keep the tool host's view");
            rig.fx.advance(1.5);
            rig.fx.frame(vec![]);
        }
    });
}

/// With another tool, Ctrl+wheel leaves the Quick Pen's arc size and moves the view as before.
#[test]
fn ctrl_wheel_with_another_tool_moves_the_view() {
    let mut app = app();
    app.select_tool("pen");
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        let still = view(rig);
        turn(rig, vec![notch(1.0, ctrl())]);
        assert_eq!(rig.app().session.tool_options_of("quickPen")["turn"], json!(180.0));
        assert_ne!(view(rig), still);
    });
}

/// The arc size commands step the size by 15° within 1° to 359°, return false at the ends and with
/// another tool, and change the last sharp-corner arc of the path being drawn, also while a press
/// drags it.
#[test]
fn the_arc_size_commands_step_within_the_range() {
    let mut app = app();
    let arc = |app: &VectorcraftApp| app.session.tool_options()["turn"].as_f64().unwrap();
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    assert_eq!(arc(&app), 195.0);
    assert_eq!(app.run("tool.quickPen.arcSmaller", json!({})).unwrap(), json!(true));
    for _ in 0..10 {
        assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    }
    assert_eq!(arc(&app), 330.0);
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(false), "360° is past 359°");
    assert_eq!(arc(&app), 345.0);

    let v = vectorcraft_engine::ViewInfo { smart_guides: false, ..Default::default() };
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 100.0, 150.0), v).unwrap();
    }
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 200.0, 150.0), v).unwrap();
    }
    let drawn = paths(&app)[0].clone();
    let undo = app.session.active().unwrap().history.undo.len();
    assert_eq!(app.run("tool.quickPen.arcSmaller", json!({})).unwrap(), json!(true));
    assert_ne!(paths(&app)[0], drawn);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);

    // During a drag the arc being dragged takes the new size and the drag goes on; the piece and its
    // size change are one undo step.
    app.run("tool.setOption", json!({"key": "turn", "value": 180})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 260.0, 150.0), v).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 150.0), v).unwrap();
    assert!(app.session.tool_busy(), "the press drags");
    let dragged = paths(&app)[0].clone();
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    assert_eq!(arc(&app), 195.0);
    assert!(app.session.tool_busy(), "the drag goes on");
    assert_ne!(paths(&app)[0], dragged, "the arc being dragged is drawn again with the new size");
    // The tool's size set ahead of the dragged arc's: a step that brings the arc to it still reports
    // the change.
    app.run("tool.setOption", json!({"key": "turn", "value": 210})).unwrap();
    let sized = paths(&app)[0].clone();
    assert_eq!(app.run("tool.quickPen.arcLarger", json!({})).unwrap(), json!(true));
    assert_eq!(arc(&app), 210.0);
    assert_ne!(paths(&app)[0], sized);
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 150.0), v).unwrap();
    assert!(!app.session.tool_busy());
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "the piece and its size changes are one undo step");

    app.select_tool("pen");
    assert_eq!(app.run("tool.quickPen.arcSmaller", json!({})).unwrap(), json!(false));
    assert_eq!(app.session.tool_options_of("quickPen")["turn"], json!(210.0));
}
