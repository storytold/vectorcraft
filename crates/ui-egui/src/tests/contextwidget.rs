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
