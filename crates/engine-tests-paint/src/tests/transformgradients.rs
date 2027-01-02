//! Transforms of art whose effects fit its gradients to other shapes than its own: the gradients stay where they show.

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::Node;

use super::clip::{id_of, render, select, session};
use super::symbolgradients::{assert_alike, run};
use crate::*;

/// The x and y of the start and the end of a gradient, and its aspect ratio.
type Vector = [f64; 5];

/// A gradient from red to blue.
fn gradient(kind: &str) -> Value {
    json!({"kind": kind, "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]})
}

/// A selected rectangle without a stroke, whose fill is a fitted gradient.
fn rectangle(s: &mut Session, [x, y, width, height]: [f64; 4], kind: &str) -> NodeId {
    let id = id_of(&run(s, "shape.rectangle", json!({"x": x, "y": y, "width": width, "height": height})));
    run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
    run(s, "paint.setFill", json!({"ids": [id.0], "gradient": gradient(kind)}));
    id
}

fn apply(s: &mut Session, effect: &str, params: Value) {
    run(s, "effect.apply", json!({"effect": effect, "params": params}));
}

/// A selected rectangle from (20, 30) to (60, 60), which Offset Path grows by 12 points on each side.
fn grown(s: &mut Session, kind: &str) -> NodeId {
    let id = rectangle(s, [20.0, 30.0, 40.0, 30.0], kind);
    apply(s, "path.offsetPath", json!({"offset": 12}));
    id
}

/// An object whose gradient gets a place, with the start and the end of that place.
type Placed = (NodeId, [f64; 2], [f64; 2]);

/// [`grown`] with a linear gradient.
fn grown_linear(s: &mut Session) -> Vec<Placed> {
    vec![(grown(s, "linear"), [8.0, 45.0], [72.0, 45.0])]
}

/// Two documents with the art of `make`. The first has fitted gradients. In the second, they have the places that `make`
/// names, which are those where they show.
fn twins(make: fn(&mut Session) -> Vec<Placed>) -> [Session; 2] {
    let [mut fitted, mut placed] = [session(), session()];
    make(&mut fitted);
    for (id, start, end) in make(&mut placed) {
        run(&mut placed, "paint.setGradientGeom", json!({"ids": [id.0], "stroke": false, "start": start, "end": end}));
    }
    assert_alike(&render(&fitted), &render(&placed), "before the command");
    [fitted, placed]
}

/// The places of all gradients in the document. `None` stands for one that is fitted.
fn vectors(s: &Session) -> Vec<Option<Vector>> {
    let mut out = vec![];
    s.doc().unwrap().doc.walk(|n| {
        for item in &n.appearance.items {
            if let Paint::Gradient(g) = item.paint() {
                out.push(g.geom.map(|v| [v.start.x, v.start.y, v.end.x, v.end.y, v.aspect]));
            }
        }
    });
    out
}

/// The gradients of `s` have the places `want`, to a hundredth of a point.
fn assert_vectors(s: &Session, want: &[Option<Vector>], name: &str) {
    let got = vectors(s);
    assert_eq!(got.len(), want.len(), "{name}");
    for (got, want) in got.iter().zip(want) {
        match (got, want) {
            (Some(g), Some(w)) => assert!(g.iter().zip(w).all(|(a, b)| (a - b).abs() < 0.01), "{name}: {got:?}, not {want:?}"),
            _ => assert_eq!(got, want, "{name}"),
        }
    }
}

/// A turn, a slant, a reflection and an uneven scale draw the art like art whose gradients were placed by hand where they
/// showed before. One undo brings the fitted gradients back.
#[test]
fn a_transform_keeps_gradients_where_the_effects_draw_them() {
    type Make = fn(&mut Session) -> Vec<Placed>;
    let art: [(&str, Make); _] = [
        ("a linear gradient", grown_linear),
        ("a radial gradient", |s| vec![(grown(s, "radial"), [40.0, 45.0], [72.0, 45.0])]),
        ("a group with Add", |s| {
            let [below, above] = [[20.0, 30.0, 40.0, 30.0], [50.0, 30.0, 30.0, 30.0]].map(|r| rectangle(s, r, "linear"));
            run(s, "object.group", json!({"ids": [below.0, above.0]}));
            apply(s, "pathfinder.add", json!({}));
            vec![(above, [20.0, 45.0], [80.0, 45.0])]
        }),
        ("no effect", |s| vec![(rectangle(s, [20.0, 30.0, 40.0, 30.0], "linear"), [20.0, 45.0], [60.0, 45.0])]),
    ];
    for (name, make) in art {
        for (cmd, params) in [
            ("object.scale", json!({"sx": 60, "sy": 130})),
            ("object.rotate", json!({"angle": 30})),
            ("object.shear", json!({"angle": 20})),
            ("object.reflect", json!({"axis": "vertical"})),
            ("object.reflect", json!({"axis": 30})),
            ("object.setBounds", json!({"width": 30, "height": 40})),
            ("object.transformEach", json!({"rotate": 30})),
            ("object.distort", json!({"corners": [[22, 28], [62, 34], [58, 64], [18, 56]]})),
        ] {
            let name = format!("{name}, {cmd} {params}");
            let [mut fitted, mut placed] = twins(make);
            let before = vectors(&fitted);
            run(&mut fitted, cmd, params.clone());
            run(&mut placed, cmd, params);
            assert_alike(&render(&fitted), &render(&placed), &name);
            run(&mut fitted, "edit.undo", json!({}));
            assert_vectors(&fitted, &before, &name);
        }
    }
}

/// The other commands that turn or stretch whole objects, or copies of them, keep the gradients too.
#[test]
fn commands_that_reshape_or_copy_objects_keep_gradients_where_the_effects_draw_them() {
    for (cmd, params) in [
        ("object.scale", json!({"sx": 50, "sy": 120, "copy": true})),
        ("object.setLiveShape", json!({"rectangleAngle": 30})),
        ("object.stepAndRepeat", json!({"columns": 2, "gap": 2, "rotate": "columns"})),
        ("art.replace", json!({"rotateDeg": 25})),
        ("artboard.setProps", json!({"index": 0, "width": 100, "height": 60, "scaleArt": true})),
    ] {
        let [mut fitted, mut placed] = twins(grown_linear);
        let before = render(&fitted);
        for s in [&mut fitted, &mut placed] {
            run(s, cmd, params.clone());
        }
        assert_ne!(render(&fitted).pixels, before.pixels, "{cmd} changes the art");
        assert_alike(&render(&fitted), &render(&placed), cmd);
    }

    let [mut fitted, mut placed] = twins(|s| {
        let id = rectangle(s, [20.3, 30.2, 39.6, 30.2], "linear");
        apply(s, "path.offsetPath", json!({"offset": 12}));
        vec![(id, [8.3, 45.3], [71.9, 45.3])]
    });
    for s in [&mut fitted, &mut placed] {
        run(s, "object.makePixelPerfect", json!({}));
    }
    assert_vectors(&fitted, &vectors(&placed), "Make Pixel Perfect");
}

/// Replace with Top Object stretches its copy to the size of the object below.
#[test]
fn replace_with_top_object_keeps_the_gradient_where_the_effects_draw_it() {
    let [mut fitted, mut placed] = twins(|s| {
        let below = rectangle(s, [20.0, 72.0, 60.0, 12.0], "linear");
        run(s, "paint.setFill", json!({"ids": [below.0], "color": "#000000"}));
        let art = grown_linear(s);
        select(s, &[below, art[0].0]);
        art
    });
    for s in [&mut fitted, &mut placed] {
        run(s, "addon.arrange.replace", json!({"fit": "bounds"}));
    }
    assert_eq!(vectors(&fitted).len(), 2, "the top object and its copy");
    assert_alike(&render(&fitted), &render(&placed), "the copy");
}

/// A selected black rectangle without a stroke, 60 points wide and 12 points high.
fn bar(s: &mut Session) -> NodeId {
    let id = rectangle(s, [20.0, 80.0, 60.0, 12.0], "linear");
    run(s, "paint.setFill", json!({"ids": [id.0], "color": "#000000"}));
    id
}

/// The object at the bottom of the first layer.
fn bottom(s: &Session) -> NodeId {
    s.doc().unwrap().doc.layers[0].children().unwrap()[0].id
}

/// Swap Objects and Match stretch an object to the size of another one, and Nest turns an object that only fits so.
#[test]
fn arranging_objects_keeps_gradients_where_the_effects_draw_them() {
    for (cmd, params) in [
        ("addon.arrange.swap", json!({"size": true})),
        ("addon.arrange.match", json!({"size": "both"})),
        ("addon.cutting.nest", json!({"width": 35, "height": 90, "margin": 0, "spacing": 0, "rotate": true, "usePreviewBounds": false})),
    ] {
        let [mut fitted, mut placed] = twins(|s| {
            let art = grown_linear(s);
            let above = bar(s);
            select(s, &[art[0].0, above]);
            art
        });
        let before = render(&fitted);
        for s in [&mut fitted, &mut placed] {
            if cmd == "addon.cutting.nest" {
                let art = bottom(s);
                select(s, &[art]);
                assert_eq!(run(s, cmd, params.clone())["rotated"], json!([art.0]), "the art is turned");
            } else {
                run(s, cmd, params.clone());
            }
        }
        assert_ne!(render(&fitted).pixels, before.pixels, "{cmd} changes the art");
        assert_alike(&render(&fitted), &render(&placed), cmd);
    }
}

/// A new rotation of a parametric shape turns its gradient from the place where it shows.
#[test]
fn turning_a_parametric_shape_keeps_the_gradient_where_the_effects_draw_it() {
    let [mut fitted, mut placed] = twins(|s| {
        let shape = json!({"kind": "rectangle", "center": [40, 45], "width": 40, "height": 30});
        let id = id_of(&run(s, "addon.pathtools.shape.create", shape));
        run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
        run(s, "paint.setFill", json!({"ids": [id.0], "gradient": gradient("linear")}));
        select(s, &[id]);
        apply(s, "path.offsetPath", json!({"offset": 12}));
        vec![(id, [8.0, 45.0], [72.0, 45.0])]
    });
    let before = render(&fitted);
    for s in [&mut fitted, &mut placed] {
        let id = bottom(s);
        run(s, "addon.pathtools.shape.set", json!({"id": id.0, "rotation": 30}));
    }
    assert_ne!(render(&fitted).pixels, before.pixels, "the shape turns");
    assert_alike(&render(&fitted), &render(&placed), "the turned shape");
}

/// Edit > Search stretches the copies of the replacement object to the size of the objects it finds.
#[test]
fn replacing_found_objects_keeps_the_gradient_where_the_effects_draw_it() {
    let [mut fitted, mut placed] = twins(|s| {
        let art = grown_linear(s);
        bar(s);
        art
    });
    for s in [&mut fitted, &mut placed] {
        let paths = json!({"field": "type", "op": "is", "value": {"kind": "objectType", "value": "path"}});
        let replace = json!({"kind": "shape", "value": bottom(s).0});
        run(s, "edit.findReplace", json!({"query": {"conditions": [paths]}, "replace": replace}));
    }
    assert_eq!(vectors(&fitted).len(), 2, "the replacement object and its copy");
    assert_alike(&render(&fitted), &render(&placed), "the copy");
}

/// Global Edit turns the objects like the edited one as the command turns that one.
#[test]
fn global_edit_keeps_the_gradients_of_the_objects_that_follow() {
    let [mut fitted, mut placed] = twins(|s| {
        let ids = [15.0, 65.0].map(|y| rectangle(s, [25.0, y, 40.0, 20.0], "linear"));
        for id in ids {
            select(s, &[id]);
            apply(s, "path.offsetPath", json!({"offset": 6}));
        }
        vec![(ids[0], [19.0, 25.0], [71.0, 25.0]), (ids[1], [19.0, 75.0], [71.0, 75.0])]
    });
    let first = fitted.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    for s in [&mut fitted, &mut placed] {
        select(s, &[first]);
        assert_eq!(run(s, "select.globalEdit", json!({}))["count"], 2);
        run(s, "object.rotate", json!({"angle": 30}));
    }
    assert_alike(&render(&fitted), &render(&placed), "both objects");
    assert_vectors(&fitted, &vectors(&placed), "both objects");
}

/// The place of the only gradient in the opacity mask of `id`.
fn mask_vector(s: &Session, id: NodeId) -> Vector {
    let art = s.doc().unwrap().doc.node(id).unwrap().extras().mask.as_ref().expect("an opacity mask").art.clone();
    let mut places = vec![];
    art.walk(&mut |n| places.extend(n.appearance.drawing_gradients().map(|g| g.geom)));
    let [Some(place)] = places[..] else { panic!("the mask has no single placed gradient: {places:?}") };
    [place.start.x, place.start.y, place.end.x, place.end.y, place.aspect]
}

/// Global Edit turns and distorts the linked opacity mask of a gradient mesh that follows the edited one. The gradient in
/// the mask goes with it from the place where the effects draw it.
#[test]
fn global_edit_keeps_the_gradient_in_the_mask_of_a_mesh_that_follows() {
    for (cmd, params) in [("object.rotate", json!({"angle": 30})), ("object.distort", json!({"corners": [[10, 10], [40, 16], [40, 46], [10, 40]]}))] {
        let [fitted, placed] = [false, true].map(|placed| {
            let mut s = session();
            let [model, peer] = [10.0, 55.0].map(|x| rectangle(&mut s, [x, 10.0, 30.0, 30.0], "linear"));
            run(&mut s, "paint.setFill", json!({"ids": [model.0, peer.0], "color": "#000000"}));
            select(&mut s, &[model]);
            assert_eq!(run(&mut s, "select.globalEdit", json!({}))["count"], 2);
            run(&mut s, "object.mesh.create", json!({"rows": 1, "cols": 1}));
            let mask = rectangle(&mut s, [62.0, 17.0, 16.0, 16.0], "linear");
            apply(&mut s, "path.offsetPath", json!({"offset": 3}));
            if placed {
                run(&mut s, "paint.setGradientGeom", json!({"ids": [mask.0], "stroke": false, "start": [59, 25], "end": [81, 25]}));
            }
            run(&mut s, "transparency.makeOpacityMask", json!({"ids": [peer.0, mask.0]}));
            select(&mut s, &[model]);
            run(&mut s, cmd, params.clone());
            mask_vector(&s, peer)
        });
        for (fit, place) in fitted.into_iter().zip(placed) {
            assert!((fit - place).abs() < 0.01, "{cmd}: {fitted:?}, not {placed:?}");
        }
        assert_ne!(fitted, [59.0, 25.0, 81.0, 25.0, 1.0], "{cmd} moves the gradient in the mask");
    }
}

/// Attaching art to a plane of the perspective grid bends a fitted gradient from the place where it shows.
#[test]
fn a_perspective_plane_gets_the_gradient_from_where_the_effects_draw_it() {
    let [mut fitted, mut placed] = twins(|s| {
        run(s, "file.new", json!({"width": 800, "height": 600}));
        run(s, "perspective.grid.preset", json!({"kind": 2}));
        run(s, "perspective.grid.snap", json!({"on": false}));
        let id = rectangle(s, [450.0, 380.0, 60.0, 60.0], "linear");
        apply(s, "path.offsetPath", json!({"offset": 12}));
        vec![(id, [438.0, 410.0], [522.0, 410.0])]
    });
    for s in [&mut fitted, &mut placed] {
        run(s, "perspective.attach", json!({"plane": "right"}));
    }
    assert_vectors(&fitted, &vectors(&placed), "on the plane");
}

/// A gradient with a place of its own turns with the object, whether or not an effect changes the shape.
#[test]
fn a_placed_gradient_turns_from_its_own_place() {
    let plain: fn(&mut Session) -> NodeId = |s| rectangle(s, [20.0, 30.0, 40.0, 30.0], "linear");
    let offset: fn(&mut Session) -> NodeId = |s| grown(s, "linear");
    for (name, make) in [("no effect", plain), ("Offset Path", offset)] {
        let mut s = session();
        let id = make(&mut s);
        run(&mut s, "paint.setGradientGeom", json!({"ids": [id.0], "stroke": false, "start": [30, 45], "end": [40, 45]}));
        run(&mut s, "object.rotate", json!({"angle": 90}));
        assert_vectors(&s, &[Some([40.0, 55.0, 40.0, 45.0, 1.0])], name);
    }
}

/// A move and an even scale leave a fitted gradient fitted, and a turn by 0 degrees changes nothing.
#[test]
fn a_gradient_stays_fitted_when_the_transform_keeps_the_fit() {
    for (cmd, params) in [("object.move", json!({"dx": 5, "dy": 3})), ("object.scale", json!({"sx": 50})), ("object.rotate", json!({"angle": 0}))] {
        let mut s = session();
        grown(&mut s, "linear");
        run(&mut s, cmd, params);
        assert_eq!(vectors(&s), [None], "{cmd}");
    }
}

/// The left, top, right and bottom edge of `n`, to a millionth of a point.
fn edges(n: &Node) -> [f64; 4] {
    let b = n.geometric_bounds().unwrap();
    [b.x0, b.y0, b.x1, b.y1].map(|v| (v * 1e6).round() / 1e6)
}

/// The snap of a pixel-aligned live shape stretches it unevenly and leaves its gradient fitted, when the property is
/// turned on and after an even scale.
#[test]
fn a_snap_to_the_pixel_grid_keeps_the_gradient_fit() {
    let aligned = |s: &mut Session, rect: [f64; 4]| {
        let id = rectangle(s, rect, "linear");
        apply(s, "path.offsetPath", json!({"offset": 12}));
        run(s, "object.setPixelAligned", json!({}));
        id
    };
    let snapped = |s: &Session, id: NodeId| edges(s.doc().unwrap().doc.node(id).unwrap());

    let mut s = session();
    let id = aligned(&mut s, [10.3, 20.6, 40.4, 9.7]);
    assert_eq!(snapped(&s, id), [10.0, 21.0, 51.0, 30.0]);
    assert_eq!(vectors(&s), [None], "the property is turned on");

    let mut s = session();
    let id = aligned(&mut s, [10.0, 10.0, 41.0, 30.0]);
    run(&mut s, "object.scale", json!({"sx": 50}));
    let [left, _, right, _] = snapped(&s, id);
    assert_eq!([left, right], [20.0, 41.0], "from 20.25 and 40.75");
    assert_eq!(vectors(&s), [None], "an even scale");
}

/// The art of a linked opacity mask is stretched with a pixel-aligned object that snaps, and its gradient stays fitted.
#[test]
fn a_snap_to_the_pixel_grid_keeps_the_gradient_fit_in_the_mask() {
    let live: fn(&mut Session) -> NodeId = |s| rectangle(s, [10.3, 20.6, 30.4, 9.7], "linear");
    let plain: fn(&mut Session) -> NodeId = |s| id_of(&run(s, "path.create", json!({"d": "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z"})));
    for (name, make) in [("a live rectangle", live), ("a path", plain)] {
        let mut s = session();
        let object = make(&mut s);
        let mask = rectangle(&mut s, [12.0, 23.0, 27.0, 5.0], "linear");
        apply(&mut s, "path.offsetPath", json!({"offset": 2}));
        run(&mut s, "transparency.makeOpacityMask", json!({"ids": [object.0, mask.0]}));
        let art = |s: &Session| {
            let art = s.doc().unwrap().doc.node(object).unwrap().extras().mask.as_ref().expect("an opacity mask").art.clone();
            let (mut boxes, mut places) = (vec![], vec![]);
            art.walk(&mut |n| {
                for g in n.appearance.drawing_gradients() {
                    boxes.push(edges(n));
                    places.push(g.geom);
                }
            });
            (boxes, places)
        };
        let (before, _) = art(&s);
        run(&mut s, "object.setPixelAligned", json!({"ids": [object.0]}));
        let (after, places) = art(&s);
        assert_ne!(after, before, "{name}: the mask follows the snap");
        assert_eq!(places, [None], "{name}");
    }
}
