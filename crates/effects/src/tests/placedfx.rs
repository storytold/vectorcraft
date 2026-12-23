//! Effects in the art of placed documents follow the placement ([`follow_effects`]).

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::Effect;

use crate::distort::transform_affine;
use crate::placed::{Later, follow_effects};
use crate::{RasterFx, raster_effects};

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// The parameters of Transform effect `params` in art placed by `a`.
fn placed(params: Value, a: Affine) -> Value {
    let mut effects = [fx("distort.transform", params)];
    follow_effects(&mut effects, a, Later::NONE);
    let [e] = effects;
    e.params
}

fn assert_same(got: Affine, want: Affine, what: &str) {
    let close = got.as_coeffs().iter().zip(want.as_coeffs()).all(|(g, w)| (g - w).abs() < 1e-6);
    assert!(close, "{what}: {got:?}, expected {want:?}");
}

/// Under reflections and quarter turns a Transform effect does to the placed art what it does to
/// the art of the file, about each reference point.
#[test]
fn a_transform_effect_follows_reflections_and_quarter_turns_of_its_art() {
    let file = Rect::new(10.0, 20.0, 90.0, 60.0);
    let even = [
        Affine::scale(1.6),
        Affine::scale_non_uniform(-1.6, 1.6),
        Affine::scale_non_uniform(1.0, -1.0),
        Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]),
        Affine::new([0.0, -2.0, 2.0, 0.0, 0.0, 0.0]),
        Affine::new([0.0, 1.0, 1.0, 0.0, 0.0, 0.0]),
    ];
    let uneven = [Affine::scale_non_uniform(-4.0, 1.0), Affine::new([0.0, 1.0, -4.0, 0.0, 0.0, 0.0])];
    // An uneven stretch keeps the axes of the art square under quarter turns only.
    let turns = even.map(|a| (a, 30)).into_iter().chain([0, 90, 180].into_iter().flat_map(|r| uneven.map(|a| (a, r))));
    for (a, rotate) in turns {
        for reference in 0..9 {
            let params = json!({"rotate": rotate, "scaleH": 150, "scaleV": 80, "reflectX": true, "moveH": 5, "moveV": 3, "reference": reference});
            let want = a * transform_affine(file, &params, 0) * a.inverse();
            let got = transform_affine(a.transform_rect_bbox(file), &placed(params, a), 0);
            assert_same(got, want, &format!("{a:?}, rotate {rotate}, reference {reference}"));
        }
    }
}

/// Art turned by any angle keeps the turn and reflection of a Transform effect that scales evenly.
/// Where a stretch would need a skew, the effect keeps its angle and scales, turned the other way
/// in reflected art.
#[test]
fn a_transform_effect_keeps_values_that_would_need_a_skew() {
    let linear = |p: &Value| transform_affine(Rect::ZERO, p, 0).with_translation(craft_geom::Vec2::ZERO);
    let params = json!({"rotate": 20, "scaleH": 120, "scaleV": 120, "reflectX": true});
    let a = Affine::rotate(0.5) * Affine::scale(1.6);
    assert_same(linear(&placed(params.clone(), a)), a * linear(&params) * a.inverse(), "turned");

    for (stretch, rotate) in [(4.0, 30.0), (-4.0, -30.0)] {
        let p = placed(json!({"rotate": 30, "scaleH": 150, "scaleV": 80}), Affine::scale_non_uniform(stretch, 1.0));
        assert_eq!(["rotate", "scaleH", "scaleV"].map(|k| p[k].as_f64()), [Some(rotate), Some(150.0), Some(80.0)], "{stretch}");
    }
}

/// With Random on, reflected art turns the other way and quarter-turned art swaps its scales, with
/// the values' ranges kept.
#[test]
fn a_random_transform_effect_keeps_its_ranges() {
    let params = json!({"rotate": 270, "scaleH": 150, "scaleV": 80, "random": true});
    let read = |a| ["rotate", "scaleH", "scaleV"].map(|k| placed(params.clone(), a)[k].as_f64().unwrap());
    assert_eq!(read(Affine::scale_non_uniform(-1.0, 1.0)), [-270.0, 150.0, 80.0]);
    assert_eq!(read(Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0])), [270.0, 80.0, 150.0]);
}

/// With Random on, placed art takes the shares that the art of the file takes: a quarter turn does
/// not give the horizontal move and scale the shares of the vertical ones, also when the file is in
/// another placed file, and a move turned by any angle keeps its direction in the art.
#[test]
fn a_random_transform_effect_keeps_its_shares() {
    let file = Rect::new(10.0, 20.0, 90.0, 60.0);
    let quarter = Affine::new([0.0, 1.6, -1.6, 0.0, 0.0, 0.0]);
    let params = json!({"rotate": 30, "scaleH": 150, "scaleV": 60, "reflectX": true, "moveH": 50, "moveV": 9, "reference": 2, "random": true});
    for a in [quarter, Affine::scale_non_uniform(-1.6, 1.6), Affine::new([0.0, 1.0, 1.0, 0.0, 0.0, 0.0])] {
        let once = placed(params.clone(), a);
        for seed in 1..4 {
            let map = transform_affine(file, &params, seed);
            let got = transform_affine(a.transform_rect_bbox(file), &once, seed);
            assert_same(got, a * map * a.inverse(), &format!("{a:?}, seed {seed}"));

            let both = quarter * a;
            let got = transform_affine(both.transform_rect_bbox(file), &placed(once.clone(), quarter), seed);
            assert_same(got, both * map * both.inverse(), &format!("{a:?} placed again, seed {seed}"));
        }
    }

    let move_only = json!({"moveH": 50, "moveV": 9, "random": true});
    let a = Affine::rotate(0.5) * Affine::scale_non_uniform(3.0, 1.0);
    let want = a * transform_affine(file, &move_only, 1) * a.inverse();
    assert_same(transform_affine(a.transform_rect_bbox(file), &placed(move_only, a), 1), want, "turned");
}

/// The longest move a Transform effect takes limits the move in the file, not the placed one.
#[test]
fn a_long_move_takes_the_scale_of_the_placement() {
    let moved = |p: &Value| transform_affine(Rect::ZERO, p, 0).translation();
    let half = Affine::scale(0.5);
    let huge = Affine::scale(2.0e9);
    for (a, move_h, want) in [(Affine::scale(2.0), 6.0e6, 1.2e7), (half, 3.0e7, 5.0e6), (huge, 0.125, 2.5e8), (huge, 1.0e7, 1.0e9)] {
        assert_eq!(moved(&placed(json!({"moveH": move_h}), a)), craft_geom::Vec2::new(want, 0.0), "{move_h}");
    }
    // Back at a size where the move fits, the effect has plain values again.
    let back = placed(placed(json!({"moveH": 6.0e6}), Affine::scale(2.0)), half);
    assert_eq!((back["moveH"].as_f64(), back.get("moveMap")), (Some(6.0e6), None));
}

/// A settled random Transform effect does what the id of its object made it do, whatever id the
/// object has then. One on a fill of a symbol instance takes the ids of the instance's art, and the
/// steps of a blend take the effects of its keys without an id, so those are left alone.
#[test]
fn settled_random_effects_do_not_follow_a_new_id() {
    use std::sync::Arc;
    use vectorcraft_doc::color::Paint;
    use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};

    let random = json!({
        "scaleH": 40, "scaleV": 300, "moveH": 80, "moveV": -30, "rotate": 70, "reflectX": true,
        "moveMap": [0.0, 2.0, 1.0, 0.0], "scaleSharesSwapped": true, "random": true
    });
    let plain = json!({"moveH": 80});
    let mut look = Appearance::basic(Paint::None, Paint::None, 1.0);
    look.effects = vec![fx("distort.transform", random.clone()), fx("distort.transform", plain.clone())];
    look.items[0].effects_mut().push(Effect { visible: false, ..fx("distort.transform", random.clone()) });
    let mut n = Node::path(NodeId(502), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
    let b = Rect::new(0.0, 0.0, 10.0, 10.0);
    let from_file = transform_affine(b, &random, 502);
    assert_ne!(transform_affine(b, &random, 7), from_file);
    let key = Arc::new(n.clone());
    crate::settle_random(&mut n);
    assert!(!crate::has_random(&n));
    for e in [&n.appearance.effects[0], &n.appearance.items[0].effects()[0]] {
        assert_same(transform_affine(b, &e.params, 7), from_file, "settled");
    }
    assert_eq!(n.appearance.effects[1].params, plain);

    // A turned placement takes it as it takes the random one, and it still holds the raster effects
    // listed before it back.
    let turned = Affine::rotate(0.5);
    for params in [&random, &json!({"rotate": 40, "reflectX": true, "random": true})] {
        let mut settled = fx("distort.transform", params.clone());
        crate::distort::settle_random(&mut settled.params, 502);
        assert!(crate::raster::holds_back(&settled));
        let want = transform_affine(b, &placed(params.clone(), turned), 502);
        assert_same(transform_affine(b, &placed(settled.params, turned), 7), want, "settled, then placed");
    }

    let mut look = Appearance::basic(Paint::None, Paint::None, 1.0);
    look.items[0].effects_mut().push(fx("distort.transform", random.clone()));
    let mut instance = Node::new(NodeId(502), NodeKind::SymbolInstance { symbol: "Bar".into(), xf: Affine::IDENTITY });
    instance.appearance = look.into();
    let blend = Node::new(NodeId(503), NodeKind::Blend { children: vec![key.clone(), key], spec: Default::default() });
    for mut left in [instance, blend] {
        let before = left.clone();
        crate::settle_random(&mut left);
        assert_eq!(left, before);
    }
}

/// A map for the move that a file brings gives a finite move, or none when it is not a map.
#[test]
fn a_move_map_from_a_file_is_limited() {
    for (map, want) in [(json!([1.0e308, 0, -1.0e308, 0]), 0.0), (json!([1.0e308, 0, 0, 0]), 1.0e9), (json!([1, 2]), 1.0e7), (json!("x"), 1.0e7)] {
        let params = json!({"moveH": 1.0e300, "moveV": 1.0e300, "moveMap": map});
        assert_eq!(transform_affine(Rect::ZERO, &params, 0).translation().x, want, "{params}");
    }
}

/// A drop shadow before Transform effects draws where the placement takes it, whether those
/// effects follow the placement exactly (a quarter turn) or need a skew they do not have (45°).
#[test]
fn a_shadow_before_transform_effects_follows_a_stretch() {
    let offset = |effects: &[Effect]| match raster_effects(effects).first() {
        Some(RasterFx::DropShadow { dx, dy, .. }) => Point::new(*dx, *dy),
        other => panic!("expected a drop shadow, got {other:?}"),
    };
    let a = Affine::scale_non_uniform(4.0, 1.0);
    for rotate in [90, 45] {
        let mut effects = [
            fx("stylize.dropShadow", json!({"x": 5, "y": 3, "blur": 4})),
            fx("distort.transform", json!({"moveH": 5})),
            fx("distort.transform", json!({"rotate": rotate, "scaleH": 150})),
        ];
        let want = a * offset(&effects);
        follow_effects(&mut effects, a, Later::NONE);
        let got = offset(&effects);
        assert!((got - want).hypot() < 1e-6, "{rotate}: {got:?}, expected {want:?}");
    }
}

/// A Twist effect turns the other way in reflected art.
#[test]
fn a_twist_follows_a_reflection() {
    for (a, angle) in [(Affine::scale_non_uniform(-1.0, 1.0), -40.0), (Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]), 40.0)] {
        let mut effects = [fx("distort.twist", json!({"angle": 40}))];
        follow_effects(&mut effects, a, Later::NONE);
        assert_eq!(effects[0].params["angle"].as_f64(), Some(angle), "{a:?}");
    }
}
