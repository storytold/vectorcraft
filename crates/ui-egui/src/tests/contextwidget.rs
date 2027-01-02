//! Tap and hold on the canvas: on an object in the Touch workspace it opens the Context widget, anywhere else the
//! canvas context menu, and the tool draws and moves nothing.

use craft_geom::Point;
use egui::{Event, Modifiers, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::taskbar::{Rig, on_canvas};
use crate::VectorcraftApp;
use crate::workspaces::{self, TOUCH};

include!("../tests/support/tests/contextwidget.rs");

/// The Touch workspace shows its Align panel beside the column of icons. A finger held on an object while that panel is
/// open opens the Context widget, whose Cut works, and the panel stays open.
#[test]
fn a_hold_beside_the_touch_workspaces_open_panel_opens_the_context_widget() {
    let (app, id) = app(TOUCH);
    let mut app = crate::testing::windowed(app);
    app.select_tool("selection");
    let ctx = app.ui_ctx().clone().expect("a window");
    let mut time = 0.0;
    let mut frame = |app: &mut VectorcraftApp, seconds: f64, events: Vec<Event>| {
        time += seconds;
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), screen_rect, events, ..Default::default() })
    };
    for _ in 0..4 {
        frame(&mut app, 0.05, vec![]);
    }
    assert_eq!(app.ui.open_panel.as_deref(), Some("align"), "the workspace shows its panel");
    crate::opening::tests::assert_only_the_flyout(&app);
    let at = app.canvas_view().unwrap().to_screen(ON);
    frame(&mut app, 0.05, vec![touch(0, TouchPhase::Start, at), Event::PointerMoved(at), button(at, true)]);
    frame(&mut app, LONG, vec![]);
    for _ in 0..4 {
        frame(&mut app, 0.05, vec![]);
    }
    assert_eq!(app.session.active().unwrap().selection.objects, [id], "the hold selects the object");
    frame(&mut app, 0.05, vec![touch(0, TouchPhase::End, at), button(at, false), Event::PointerGone]);
    let shown = frame(&mut app, 0.05, vec![]).platform_output.accesskit_update.expect("the window has an access tree");
    let named = |name: &str| shown.nodes.iter().filter(|(_, node)| node.label() == Some(name)).filter_map(|(_, node)| node.bounds()).next();
    assert!(named(WIDGET).is_some(), "the hold opens the widget");
    let cut = named("Cut").expect("the widget has Cut");
    let cut = egui::pos2(((cut.x0 + cut.x1) * 0.5) as f32, ((cut.y0 + cut.y1) * 0.5) as f32);
    frame(&mut app, 0.05, vec![touch(0, TouchPhase::Start, cut), Event::PointerMoved(cut), button(cut, true)]);
    frame(&mut app, 0.05, vec![touch(0, TouchPhase::End, cut), button(cut, false), Event::PointerGone]);
    for _ in 0..2 {
        frame(&mut app, 0.05, vec![]);
    }
    assert!(app.session.active().unwrap().doc.node(id).is_none(), "Cut takes the object out");
    assert_eq!(app.ui.open_panel.as_deref(), Some("align"), "the panel stays open");
}

/// Presentation Mode that begins between the pass that drops a held press and the one that reports its end drops the
/// hold: nothing opens and nothing is selected after the mode ends. The Rectangle tool has the press: unlike the
/// Selection tool, it selects no object as the finger lands.
#[test]
fn a_hold_interrupted_by_presentation_mode_opens_nothing_after_it() {
    let (mut app, _) = app(TOUCH);
    app.select_tool("rectangle");
    on_canvas(&mut app, |rig| {
        let at = screen(rig, ON);
        land(rig, at);
        assert_eq!(selected(rig), [], "the press alone selects nothing");
        rig.fx.advance(LONG);
        for _ in 0..4 {
            if !rig.app().canvas.touch_hold.waits() {
                rig.fx.idle(1);
            }
        }
        assert!(rig.app().canvas.touch_hold.waits(), "the hold has dropped the press");
        rig.app().ui.screen_mode = 3;
        rig.fx.idle(4);
        lift(rig, at);
        rig.app().ui.screen_mode = 0;
        assert_eq!(opened(rig), (false, false));
        assert_eq!(selected(rig), []);
    });
}
