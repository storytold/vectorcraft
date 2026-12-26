//! Gradients through commands: lossless, validated params (M3.14), transforms (M3.15), the active
//! proxy and type (M3.16) and the interactive annotator (M3.17).

use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

include!("support/gradient.rs");

#[test]
fn a_previewed_stop_gives_way_to_a_selection_outside_a_tool_interaction() {
    let mut s = previewing_a_moved_stop();
    s.active_mut().unwrap().interaction.as_mut().unwrap().tool = true;
    assert!(s.preview_stop(Some(1)));
    s.execute("gradient.selectStop", &json!({"index": 2})).unwrap();
    assert!(s.in_interaction(), "the tool interaction stays open");
    assert!(s.active().unwrap().interaction.as_ref().unwrap().by_tool());
    assert_eq!(s.shown_stop(), Some(2), "the selected stop is shown after the tool interaction is put back");
    assert_eq!(s.selected_stop(), Some(2));
    assert!(!s.previews_stop(), "the explicit selection clears the preview's stop choice");
}

/// An Eyedropper pick armed for a stop of the gradient the Shape Builder paints with samples into the stop a preview
/// shows as selected, and while a preview shows no stop the pick has no stop to sample into.
#[test]
fn an_armed_stop_pick_samples_into_the_stop_a_preview_shows() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let source = s.paint.fill.clone();
    rect(&mut s, 150.0, 10.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let v = crate::ViewInfo::default();
    s.select_tool("shapeBuilder", v).unwrap();
    s.execute("paint.editGradient", &json!({"stroke": false, "kind": "linear"})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#808080"}, {"offset": 1, "color": "#000000"}]);
    s.execute("paint.editGradient", &json!({"stroke": false, "stops": stops})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("stop", &json!("shapeBuilder"));
    assert!(s.stop_pick.is_some(), "the pick is armed for the tool's stop");
    let pick = |s: &mut Session| s.with_tool_cx(v, |_, cx| (cx.gradient_stop, cx.tool_paints));
    s.begin_interaction("Gradient").unwrap();
    assert!(s.preview_stop(Some(2)));
    assert_eq!(pick(&mut s), (Some(2), true), "the stop the preview shows");
    let Paint::Gradient(g) = &s.paint.fill else { panic!("the tool's fill is not a gradient") };
    let before = g.gradient.stops.clone();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 50.0, 50.0), v).unwrap();
        assert!(s.in_interaction(), "the click keeps the panel interaction open");
    }
    let Paint::Gradient(g) = &s.paint.fill else { panic!("the tool's fill is not a gradient") };
    assert_eq!(Paint::solid(g.gradient.stops[2].color), source, "the previewed stop takes the source color");
    assert_eq!(g.gradient.stops[0], before[0], "the selected stop keeps its color");
    let sampled = g.gradient.stops.clone();
    assert_eq!(s.tool_id(), "eyedropper", "the pick is still the Eyedropper's");
    s.set_tool_option("stop", &json!("shapeBuilder"));
    assert!(s.stop_pick.is_some(), "the pick is armed again for the tool's stop");
    assert!(s.preview_stop(None));
    assert_eq!(pick(&mut s), (None, true), "no stop while the preview shows none");
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 175.0, 50.0), v).unwrap();
        assert!(s.in_interaction(), "the click keeps the panel interaction open");
    }
    let Paint::Gradient(g) = &s.paint.fill else { panic!("the tool's fill is not a gradient") };
    assert_eq!(g.gradient.stops, sampled, "a click with no previewed stop keeps every stop");
    s.set_tool_option("stop", &json!("shapeBuilder"));
    s.cancel_interaction().unwrap();
    assert_eq!(pick(&mut s), (Some(0), true), "the selected stop after the cancel");
}

/// An Eyedropper pick armed for a stop of the Shape Builder's fill gradient has no stop to sample into once the
/// active proxy shows the stroke's gradient, even while a preview shows a stop of that stroke gradient.
#[test]
fn an_armed_stop_pick_ignores_a_previewed_stop_of_another_gradient() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let v = crate::ViewInfo::default();
    s.select_tool("shapeBuilder", v).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#808080"}, {"offset": 1, "color": "#000000"}]);
    s.execute("paint.editGradient", &json!({"stroke": false, "kind": "linear"})).unwrap();
    s.execute("paint.editGradient", &json!({"stroke": false, "stops": stops})).unwrap();
    s.execute("paint.editGradient", &json!({"stroke": true, "kind": "linear"})).unwrap();
    s.execute("paint.editGradient", &json!({"stroke": true, "stops": stops})).unwrap();
    s.fill_active = true;
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("stop", &json!("shapeBuilder"));
    assert!(s.stop_pick.is_some(), "the pick is armed for the fill gradient's stop");
    let armed = s.gradient_owner();
    s.fill_active = false;
    assert_ne!(s.gradient_owner(), armed, "the active proxy shows the stroke's gradient");
    let pick = |s: &mut Session| s.with_tool_cx(v, |_, cx| (cx.gradient_stop, cx.tool_paints));
    s.begin_interaction("Gradient").unwrap();
    assert!(s.preview_stop(Some(1)));
    assert_eq!(s.shown_stop(), Some(1), "the preview shows a stroke stop");
    assert_eq!(pick(&mut s), (None, true), "the pick armed for the fill gradient has no stroke stop to sample into");
}
