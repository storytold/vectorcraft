//! Fill/Stroke proxy commands: invert, complement, last colour/gradient, swap/default on type and
//! the Session's recent colours.

use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::NodeKind;

use crate::*;

include!("support/paintproxy.rs");

#[test]
fn new_art_inherits_stroke_paint_and_weight_from_the_same_text_run() {
    let mut s = session();
    s.execute("appearance.setNewArtBasic", &json!({"on": true})).unwrap();
    let t = white_and_purple_text(&mut s);
    s.select_tool("selection", Default::default()).unwrap();
    let blue = Paint::solid(Color::rgb8(0, 0, 255));
    for empty_width in [4.0, 2.0] {
        s.edit("Text fixture", |doc, _| {
            let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected text") };
            text.runs[0].text.clear();
            text.runs[0].style.stroke = Paint::None;
            text.runs[0].style.stroke_width = empty_width;
            text.runs[1].style.stroke = blue.clone();
            text.runs[1].style.stroke_width = 4.0;
            Ok(())
        })
        .unwrap();
        s.execute("select.none", &json!({})).unwrap();
        s.paint.stroke_width = 1.0;
        s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
        assert!(!s.doc().unwrap().proxy_weight_mixed(), "the empty run is excluded from the whole-text weight comparison");
        s.execute("select.none", &json!({})).unwrap();
        let id = rect(&mut s);
        let stroke = node(&s, id).appearance.stroke().unwrap().clone();
        assert_eq!(stroke.paint, blue);
        assert_eq!(stroke.width, 4.0, "the empty run has width {empty_width}");
    }
}

#[test]
fn whole_text_proxy_and_gradient_tool_use_the_same_run() {
    use craft_geom::Point;
    use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint};
    use vectorcraft_tools::Overlay;

    for kind in [GradientKind::Linear, GradientKind::Freeform] {
        let mut s = session();
        let t = white_and_purple_text(&mut s);
        s.select_tool("gradient", Default::default()).unwrap();
        s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
        let solid = Paint::solid(Color::WHITE);
        let mut gradient = GradientPaint::new(Gradient::new(kind, Gradient::default().stops));
        if kind == GradientKind::Freeform {
            // A single point can move without the tool interpreting the drag as deletion.
            gradient.set_freeform(Freeform { points: vec![FreeformPoint::new(Point::ORIGIN, Color::BLACK)], ..Default::default() });
        }
        let gradient = Paint::Gradient(Box::new(gradient));
        for (first, second, expected) in [("", "llo", &gradient), ("He", "llo", &solid), ("", "", &solid)] {
            s.edit("Text fixture", |doc, _| {
                let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected text") };
                text.runs[0].text = first.into();
                text.runs[0].style.fill = solid.clone();
                text.runs[0].style.stroke = solid.clone();
                text.runs[0].style.stroke_width = 1.0;
                text.runs[1].text = second.into();
                text.runs[1].style.fill = gradient.clone();
                text.runs[1].style.stroke = gradient.clone();
                text.runs[1].style.stroke_width = 2.0;
                Ok(())
            })
            .unwrap();
            assert_eq!(s.proxy_paints(), (expected.clone(), expected.clone()));
            let stroke = s.proxy_stroke().unwrap();
            assert_eq!(&stroke.paint, expected);
            assert_eq!(stroke.width, if expected == &gradient { 2.0 } else { 1.0 });
            for fill_active in [true, false] {
                s.fill_active = fill_active;
                let shows_gradient =
                    s.with_tool_cx(Default::default(), |tool, cx| tool.overlays(cx).iter().any(|overlay| matches!(overlay, Overlay::Swatch { .. })));
                assert_eq!(shows_gradient, expected == &gradient, "{kind:?}, fill active: {fill_active}, runs: {first:?}, {second:?}");
                if kind == GradientKind::Freeform && shows_gradient {
                    drag_freeform_proxy_point(&mut s, t, !fill_active, &solid);
                }
            }
        }
    }
}

fn drag_freeform_proxy_point(s: &mut Session, id: NodeId, stroke: bool, solid: &Paint) {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

    let v = ViewInfo::default();
    let at = s
        .with_tool_cx(v, |tool, cx| {
            tool.overlays(cx).into_iter().find_map(|overlay| match overlay {
                Overlay::Swatch { p, .. } => Some(p),
                _ => None,
            })
        })
        .unwrap();
    let to = at + craft_geom::Vec2::new(12.0, 8.0);
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, to.x, to.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, to.x, to.y), v).unwrap();
    let n = node(s, id);
    let (freeform, _) = n.proxy_freeform(stroke, None).unwrap();
    assert!(freeform.points[0].at.distance(to) < 1e-6, "drag should move the visible point for stroke={stroke}");
    let NodeKind::Text(text) = &n.kind else { panic!("expected text") };
    assert_eq!(&text.runs[0].style.fill, solid);
    assert_eq!(&text.runs[0].style.stroke, solid);
}
