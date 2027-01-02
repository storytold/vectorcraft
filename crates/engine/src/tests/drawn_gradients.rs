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
    let rows: [(&str, [Value; 3]); _] = [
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

/// Changing the source of a copy preview releases the cached gradients for its previous copies.
#[test]
fn copy_previews_keep_only_the_current_copies_in_the_gradient_cache() {
    let mut s = session();
    let first = s.doc().unwrap().selection.objects[0];
    let second = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let steps = [first.0, second].map(|id| json!({"ids": [id], "matrix": [1, 0, 0, 2, 0, 0], "copy": true}));
    let cached_objects = |s: &Session| s.doc().unwrap().interaction.as_ref().unwrap().drawn_gradients.cached_objects();

    s.begin_interaction("Drag").unwrap();
    for step in &steps {
        s.preview("object.transform", step).unwrap();
    }
    let after_two = cached_objects(&s);
    assert!(after_two > 0);
    for step in steps.iter().cycle().take(20) {
        s.preview("object.transform", step).unwrap();
        assert!(cached_objects(&s) <= after_two);
    }
}

/// The previews of a drag in perspective evaluate the object once, whether it is on a plane before the drag or the drag
/// attaches it to one.
#[test]
fn a_drag_in_perspective_evaluates_the_effects_of_an_object_once() {
    let on_plane = |attached: bool| {
        let mut s = Session::new();
        let gradient = json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}});
        for (cmd, params, runs) in [
            ("file.new", json!({"width": 800, "height": 600}), true),
            ("perspective.grid.preset", json!({"kind": 2}), true),
            ("perspective.grid.snap", json!({"on": false}), true),
            ("shape.rectangle", json!({"x": 450, "y": 380, "width": 60, "height": 60}), true),
            ("perspective.attach", json!({"plane": "right"}), attached),
            ("paint.setFill", gradient, true),
            ("effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 12}}), true),
        ] {
            if runs {
                s.execute(cmd, &params).unwrap_or_else(|e| panic!("{cmd}: {e}"));
            }
        }
        assert_eq!(places(&s), [None], "the gradient is fitted before the drag");
        s
    };
    let step = |by: f64| json!({"matrix": [1, 0, 0, 1, by, 0], "plane": "right"});
    for attached in [true, false] {
        let mut alone = on_plane(attached);
        alone.execute("perspective.transform", &step(9.0)).unwrap();

        let mut s = on_plane(attached);
        let before = drawn_gradients_evaluated();
        s.begin_interaction("Drag").unwrap();
        for by in [3.0, 6.0, 9.0] {
            s.preview("perspective.transform", &step(by)).unwrap();
        }
        s.commit_interaction().unwrap();
        assert_eq!(drawn_gradients_evaluated() - before, 1, "attached before the drag: {attached}");
        assert_ne!(places(&s), [None], "attached before the drag: {attached}");
        assert_eq!(places(&s), places(&alone), "attached before the drag: {attached}");
    }
}

/// Global Edit gives the gradient of the edited object to its turned copies with one evaluation for all of them.
#[test]
fn global_edit_evaluates_the_edited_object_once_for_all_copies() {
    let mut s = Session::new();
    let gradient = json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}});
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 180, "y": 190, "width": 40, "height": 20})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "path.offsetPath", "params": {"offset": 6}})).unwrap();
    for angle in [30, 60, 80] {
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("object.rotate", &json!({"angle": angle, "copy": true})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 4);

    let before = drawn_gradients_evaluated();
    s.execute("paint.setFill", &gradient).unwrap();
    assert_eq!(drawn_gradients_evaluated() - before, 1);
    let places = places(&s);
    assert_eq!((places.len(), places.iter().filter(|place| place.is_none()).count()), (4, 1), "only the edited object keeps a fitted gradient");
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
