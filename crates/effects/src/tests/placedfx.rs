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

/// The reference point keeps its place in the art, or turns and flips with it, when the placement
/// stretches one axis far more than the other.
#[test]
fn a_reference_point_follows_an_extreme_stretch() {
    let far = 1e10;
    let quarter = Affine::rotate(std::f64::consts::FRAC_PI_2);
    let cases = [
        (Affine::scale_non_uniform(1.0, far), [0, 1, 2, 3, 4, 5, 6, 7, 8]),
        (Affine::scale_non_uniform(far, 1.0), [0, 1, 2, 3, 4, 5, 6, 7, 8]),
        (Affine::scale_non_uniform(-1.0, far), [2, 1, 0, 5, 4, 3, 8, 7, 6]),
        (Affine::new([0.0, far, -1.0, 0.0, 0.0, 0.0]), [2, 5, 8, 1, 4, 7, 0, 3, 6]),
        // The cosine of a right angle is not exactly 0.
        (quarter * Affine::scale_non_uniform(far, 1.0), [2, 5, 8, 1, 4, 7, 0, 3, 6]),
        (quarter * Affine::scale_non_uniform(1.0, far), [2, 5, 8, 1, 4, 7, 0, 3, 6]),
        // A slight skew moves no point to another one.
        (Affine::new([1.0, 0.0, 1e-7, 1000.0, 0.0, 0.0]), [0, 1, 2, 3, 4, 5, 6, 7, 8]),
    ];
    for (a, want) in cases {
        let got: [Option<f64>; 9] = std::array::from_fn(|at| placed(json!({"reference": at}), a)["reference"].as_f64());
        assert_eq!(got, want.map(|at| Some(f64::from(at))), "{a:?}");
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
