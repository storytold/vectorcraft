//! How often a drag evaluates the effects of an object to find where they draw its gradients.

use serde_json::{Value, json};
use vectorcraft_doc::color::{GradientGeom, Paint};

use crate::cmd::drawn_gradients_evaluated;
use crate::*;

/// A selected rectangle from (20, 30) to (60, 60) with a fitted gradient, which Offset Path grows by 12 points.
fn session() -> Session {
    let mut s = Session::new();
    for (cmd, params) in [
        ("file.new", json!({"width": 100, "height": 100})),
        ("shape.rectangle", json!({"x": 20, "y": 30, "width": 40, "height": 30})),
        ("paint.setStroke", json!({"none": true})),
        ("paint.setFill", json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}})),
        ("effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 12}})),
    ] {
        s.execute(cmd, &params).unwrap_or_else(|e| panic!("{cmd}: {e}"));
    }
    s
}

/// The place of each gradient in the document.
fn places(s: &Session) -> Vec<Option<GradientGeom>> {
    let mut out = vec![];
    s.doc().unwrap().doc.walk(|n| {
        for item in &n.appearance.items {
            if let Paint::Gradient(g) = item.paint() {
                out.push(g.geom);
            }
        }
    });
    out
}

/// The previews of one drag evaluate the object once, and the commit does not evaluate it again. The drag gives the same
/// gradient as its last step does alone.
#[test]
fn a_drag_evaluates_the_effects_of_an_object_once() {
    let rows: [(&str, [Value; 3]); 4] = [
        ("object.rotate", [json!({"angle": 10}), json!({"angle": 25}), json!({"angle": 40})]),
        ("object.scale", [json!({"sx": 90}), json!({"sx": 80, "sy": 110}), json!({"sx": 60, "sy": 130})]),
        ("object.transformEach", [json!({"rotate": 10}), json!({"rotate": 25}), json!({"rotate": 40})]),
        (
            "object.distort",
            [
                json!({"corners": [[20, 30], [60, 32], [60, 60], [20, 60]]}),
                json!({"corners": [[20, 30], [60, 34], [60, 60], [20, 60]]}),
                json!({"corners": [[22, 28], [62, 34], [58, 64], [18, 56]]}),
            ],
        ),
    ];
    for (cmd, steps) in rows {
        let mut alone = session();
        alone.execute(cmd, &steps[2]).unwrap();

        let mut s = session();
        let before = drawn_gradients_evaluated();
        s.begin_interaction("Drag").unwrap();
        for step in &steps {
            s.preview(cmd, step).unwrap();
        }
        s.commit_interaction().unwrap();
        assert_eq!(drawn_gradients_evaluated() - before, 1, "{cmd}");
        assert_ne!(places(&s), [None], "{cmd}");
        assert_eq!(places(&s), places(&alone), "{cmd}");
    }
}

/// A move and an even scale keep the fit of a gradient, so they evaluate nothing.
#[test]
fn a_drag_that_keeps_the_fit_evaluates_no_effects() {
    for (cmd, steps) in
        [("object.move", [json!({"dx": 4, "dy": 1}), json!({"dx": 9, "dy": 2})]), ("object.scale", [json!({"sx": 90}), json!({"sx": 50})])]
    {
        let mut s = session();
        let before = drawn_gradients_evaluated();
        s.begin_interaction("Drag").unwrap();
        for step in &steps {
            s.preview(cmd, step).unwrap();
        }
        s.commit_interaction().unwrap();
        assert_eq!(drawn_gradients_evaluated() - before, 0, "{cmd}");
        assert_eq!(places(&s), [None], "{cmd}");
    }
}
