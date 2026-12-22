//! The status message after a Paintbrush stroke with a brush that varies with pressure when no pen
//! pressure arrived ([`vectorcraft_tools::draw2::NO_PEN_PRESSURE`]), and its absence when the
//! stroke could not be drawn.

use serde_json::json;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

use PointerKind::{Down, Drag, Up};

/// The view the gestures run in: page coordinates, with Smart Guides off so nothing snaps.
fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, ..ViewInfo::default() }
}

/// Draws a stroke along `y` at `pressure` with the Paintbrush and the Bristle brush, and gives the
/// tool requests.
fn stroke_requests(s: &mut Session, y: f64, pressure: f32) -> Vec<UiRequest> {
    s.execute("brush.setCurrent", &json!({"name": "Bristle Round"})).unwrap();
    s.select_tool("paintbrush", view()).unwrap();
    let mut ui = vec![];
    for (k, x) in [(Down, 50.0), (Drag, 100.0), (Drag, 150.0), (Up, 150.0)] {
        ui.extend(s.pointer(&PointerEvent { pressure, ..PointerEvent::new(k, x, y) }, view()).unwrap());
    }
    ui
}

fn pressure_requests(s: &mut Session, y: f64, pressure: f32) -> Vec<UiRequest> {
    let message = vectorcraft_tools::draw2::NO_PEN_PRESSURE;
    stroke_requests(s, y, pressure).into_iter().filter(|r| matches!(r, UiRequest::Status(m) | UiRequest::ClearStatus(m) if m == message)).collect()
}

fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers[0].children().map(|c| c.len()).unwrap_or_default()
}

/// A Paintbrush mouse stroke that draws says that no pen pressure arrived, and a pen stroke that
/// draws clears it. A stroke on a locked layer draws nothing, and its status message is neither
/// shown nor cleared.
#[test]
fn a_paintbrush_stroke_that_draws_nothing_does_not_blame_the_pen() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let mouse = pressure_requests(&mut s, 100.0, 1.0);
    assert!(matches!(mouse.as_slice(), [UiRequest::Status(_)]), "a drawn mouse stroke: {mouse:?}");
    let pen = pressure_requests(&mut s, 250.0, 0.4);
    assert!(matches!(pen.as_slice(), [UiRequest::ClearStatus(_)]), "a drawn pen stroke: {pen:?}");
    let drawn = objects(&s);
    assert_eq!(drawn, 2, "both strokes were drawn");

    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
    let mouse = pressure_requests(&mut s, 330.0, 1.0);
    assert!(mouse.is_empty(), "a mouse stroke on a locked layer: {mouse:?}");
    let pen = pressure_requests(&mut s, 370.0, 0.4);
    assert!(pen.is_empty(), "a pen stroke on a locked layer: {pen:?}");
    assert_eq!(objects(&s), drawn, "the locked layer took no stroke");
}

/// Report the same refusal whether a tool applies previews during the drag or on release.
#[test]
fn a_locked_layer_reports_why_the_paintbrush_stroke_was_refused() {
    for real_time_drawing in [true, false] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.prefs.real_time_drawing = real_time_drawing;
        let layer = s.doc().unwrap().doc.layers[0].id;
        s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();

        let requests = stroke_requests(&mut s, 100.0, 1.0);
        assert!(
            requests.iter().any(|request| matches!(request, UiRequest::Status(message) if message == "the target layer is locked or hidden")),
            "real-time drawing {real_time_drawing}: {requests:?}"
        );
        assert_eq!(objects(&s), 0);
        assert!(!s.in_interaction(), "the refused stroke ended");
    }
}
