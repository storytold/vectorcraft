//! Object → Expand (M3.84): the Object, Fill and Stroke options, gradient fills into solid strips,
//! concentric ellipses or a gradient mesh inside a clip group, freeform gradients into a mesh,
//! pattern fills into their tiles inside a clip group, and Create Gradient Mesh taking a gradient
//! fill's colours.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::Node;

use crate::*;

include!("support/objexpand.rs");

/// A member's random Transform effect takes its seed from the member's id, and the canvas draws
/// every copy of the group with that id: Expand Appearance of a group with a stroke of its own, a
/// shadow and a copying Transform effect gives each copy's symbol instance, whose effect stays live for
/// its mask, the same random move, so the copies, 60 pt apart, still draw alike.
#[test]
fn each_copys_random_member_expands_as_the_canvas_draws_it() {
    let mut s = session();
    let mut ids = vec![];
    for x in [20, 50] {
        ids.push(run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 20, "height": 20}))["id"].as_u64().unwrap());
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
    }
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    ids[0] = run(&mut s, "symbol.new", json!({"name": "Box"}))["id"].as_u64().unwrap();
    crate::cmd::effectcmd::tests::mask_with_an_instance(&mut s, NodeId(ids[0]));
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 16, "moveV": 16, "random": true}}));
    run(&mut s, "select.set", json!({"ids": ids}));
    let g = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [g]}));
    run(&mut s, "appearance.addStroke", json!({}));
    assert!(node(&s, NodeId(g)).appearance.items.iter().any(|i| i.visible()), "the group has a stroke of its own");
    let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveV": 60, "copies": 2}}));
    // The pixels of each copy's 60 pt band that differ from the first copy's by more than 64.
    let unlike = |r: &vectorcraft_render::Rendered| {
        let px = |x: usize, y: usize| {
            let i = (y * r.width as usize + x) * 4;
            r.pixels.get(i..i + 4).map(<[u8]>::to_vec).unwrap_or_default()
        };
        let mut n = 0;
        for k in [60, 120] {
            for y in 0..60 {
                for x in 0..r.width as usize {
                    n += usize::from(px(x, y).iter().zip(px(x, y + k)).any(|(a, b)| a.abs_diff(b) > 64));
                }
            }
        }
        n
    };
    let before = render(&s);
    assert_eq!(unlike(&before), 0, "the canvas draws the copies alike");
    let art = vectorcraft_render::effects::evaluate_container(Some(&s.doc().unwrap().doc), &node(&s, NodeId(g))).unwrap();
    let mut live = 0;
    art.walk(&mut |n| live += n.appearance.effects.iter().filter(|e| e.id == "distort.transform").count());
    assert_eq!(live, 3, "each copy's instance keeps its random effect live");
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    assert_eq!(unlike(&after), 0, "the expanded copies draw alike");
    assert!(differing(&before, &after, 64) < 200, "the copies stay where they are drawn");
}

/// Native models and automatic-point generation are preserved in either document mode.
#[test]
fn freeform_sampling_keeps_native_models_and_handles_automatic_points() {
    use craft_geom::Point;
    use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint};
    for mode in [vectorcraft_doc::ColorMode::Rgb, vectorcraft_doc::ColorMode::Cmyk] {
        let d = vectorcraft_doc::Document::new_with_mode(20.0, 10.0, mode);
        let bounds = Rect::new(0.0, 0.0, 20.0, 10.0);
        for c in [Color::rgb(0.2, 0.6, 0.3), Color::lab(60.0, -30.0, 20.0), Color::gray(0.5), Color::cmyk(0.2, 0.4, 0.0, 0.1)] {
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![]));
            g.set_freeform(Freeform { points: vec![FreeformPoint::new(Point::ORIGIN, c)], ..Default::default() });
            let (got, opacity) = cmd::expand::gradient_sampler(&g, bounds, &d)(Point::new(10.0, 5.0));
            assert_eq!(got, c, "{mode:?}, {c:?}");
            assert_eq!(opacity, 1.0);
        }
        let mut unplaced = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![]));
        unplaced.set_freeform(Freeform::default());
        let (color, opacity) = cmd::expand::gradient_sampler(&unplaced, bounds, &d)(Point::ORIGIN);
        assert_eq!(color.model(), vectorcraft_color::cms::Model::Rgb, "automatic points keep their stops' model");
        let [r, g, b] = color.to_rgb();
        assert!(r.is_finite() && g.is_finite() && b.is_finite());
        assert_eq!(opacity, 1.0, "an unplaced gradient seeds automatic points");
    }
}

/// A Transform effect left out past the effect budget (its result over 8 million lines drawn)
/// leaves the art where it is, and Expand, Expand Appearance and Outline Stroke keep the drop
/// shadow before it with its own offset and blur, as the canvas draws it: the object's, the fill's
/// and the stroke's.
#[test]
fn a_shadow_before_a_skipped_transform_expands_with_its_own_offset() {
    use craft_geom::{Anchor, PathData, Point, SubPath};
    use vectorcraft_doc::{Appearance, Effect};
    let anchors = (0..=30_000)
        .map(|i| {
            let x = 2.0 * f64::from(i);
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
        })
        .collect();
    let path = PathData::single(SubPath::new(anchors, true));
    let bounds = path.bounds().unwrap();
    let effects = || {
        vec![
            Effect { id: "stylize.dropShadow".into(), params: json!({"x": 10, "y": 5, "blur": 4}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"scaleH": 100000, "scaleV": 100000}), visible: true },
        ]
    };
    let shadow = |effects: &[Effect]| match vectorcraft_render::effects::raster_effects(effects).first() {
        Some(vectorcraft_render::effects::RasterFx::DropShadow { dx, dy, blur, .. }) => (*dx, *dy, *blur),
        other => panic!("expected a drop shadow, got {other:?}"),
    };
    let mut d = vectorcraft_doc::Document::new(200.0, 200.0);
    let basic = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0);
    let mut object = Node::path(NodeId(1), path.clone(), basic.clone());
    object.appearance.effects = effects();
    let m = crate::cmd::expand::reshaped(&d, &object).unwrap();
    assert_eq!(m.geometric_bounds(), Some(bounds), "the art stays where it is");
    assert_eq!(shadow(&m.appearance.effects), (10.0, 5.0, 4.0), "the object's shadow");
    let mut fill = Node::path(NodeId(2), path.clone(), basic.clone());
    *fill.appearance.items[0].effects_mut() = effects();
    let (_, _, _, moved) = crate::cmd::expand::fill_shape(&d, &fill, &fill.appearance.items[0], &path, bounds).unwrap();
    assert_eq!(shadow(moved.effects()), (10.0, 5.0, 4.0), "the fill's shadow");
    let mut stroke = Node::path(NodeId(3), path.clone(), basic);
    *stroke.appearance.items[1].effects_mut() = effects();
    let outlined = crate::cmd::pathops::try_outline_strokes(&mut d, &[], &stroke).unwrap().unwrap();
    let mut drawn = vec![];
    outlined.walk(&mut |n| {
        for item in &n.appearance.items {
            if !vectorcraft_render::effects::raster_effects(item.effects()).is_empty() {
                drawn.push(shadow(item.effects()));
            }
        }
    });
    assert_eq!(drawn, [(10.0, 5.0, 4.0)], "the stroke's shadow");
}
