//! Effects in the art of placed documents follow the placement ([`follow_effects`]).

use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Point, Rect, SubPath, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{Appearance, Effect, Node, NodeId};

use crate::distort::transform_affine;
use crate::placed::{Later, follow_effects, follow_placement};
use crate::{RasterFx, raster_effects_of};

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// The parameters of Transform effect `params` in art placed by `a`.
fn placed(params: Value, a: Affine) -> Value {
    let mut effects = [fx("distort.transform", params)];
    follow_effects(&mut effects, a, Later::NONE, 1);
    let [e] = effects;
    e.params
}

fn assert_same(got: Affine, want: Affine, what: &str) {
    let close = got.as_coeffs().iter().zip(want.as_coeffs()).all(|(g, w)| (g - w).abs() < 1e-6);
    assert!(close, "{what}: {got:?}, expected {want:?}");
}

#[test]
fn placed_live_paths_evaluate_unrepresentable_effects_in_the_files_frame() {
    use vectorcraft_doc::{Document, Scaling, pattern::place_art};

    let doc = Document::new(120.0, 100.0);
    let paths = |art: &Node| {
        let mut paths = Vec::new();
        art.walk(&mut |n| paths.extend(n.path_data().cloned()));
        paths
    };
    let cases = [
        ("distort.transform", json!({"rotate": 45}), Affine::scale_non_uniform(2.0, 1.0)),
        ("distort.transform", json!({"moveH": 50, "rotate": 30, "copies": 2}), Affine::scale_non_uniform(0.6, 1.8)),
        ("warp.flag", json!({"bend": 50}), Affine::scale_non_uniform(-1.0, 1.0)),
        ("distort.tweak", json!({"h": 27, "v": 14, "relative": true, "seed": 12}), Affine::scale_non_uniform(-1.0, 1.0)),
        ("distort.freeDistort", json!({"corners": [[0, 0], [1, -0.6], [1, 1], [0, 1]], "version": 1}), Affine::scale_non_uniform(-1.0, 1.0)),
    ];
    for (id, params, placement) in cases {
        let mut path = Node::path(NodeId(31), triangle(30.0), Appearance::default_art());
        path.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
        path.appearance.effects.push(fx(id, params));
        let mut expected = crate::reshape::own_effects_art(Some(&doc), &path).unwrap();
        let mut actual = crate::placed::materialize_path_effects(&path, &doc, placement).unwrap();
        let scaling = Scaling { strokes: true, ..Default::default() };
        place_art(&mut actual, placement, scaling);
        place_art(&mut expected, placement, scaling);
        follow_placement(&mut actual, placement, Later::NONE);
        let expected_paths = paths(&expected);
        assert!(!expected_paths.is_empty(), "{id}");
        assert_eq!(paths(&actual), expected_paths, "{id}");
        assert_eq!(actual.visual_bounds(), expected.visual_bounds(), "{id}");
        assert_eq!(actual.extras().shape_mode, vectorcraft_doc::ShapeMode::Subtract, "{id}");
    }

    let mut path = Node::path(NodeId(32), triangle(30.0), Appearance::default_art());
    path.appearance.effects.push(transform(json!({"rotate": 90})));
    assert!(crate::placed::materialize_path_effects(&path, &doc, Affine::scale_non_uniform(2.0, 1.0)).is_none());
}

/// Hidden effects stay on the objects that placed art becomes, also where the visible one becomes art, and
/// follow the stretch as visible ones do.
#[test]
fn placed_objects_keep_and_scale_their_hidden_effects() {
    use vectorcraft_doc::{Document, Scaling, pattern::place_art};

    let hidden = |id: &str, params| Effect { visible: false, ..fx(id, params) };
    let mut turned = Node::path(NodeId(31), triangle(30.0), Appearance::default_art());
    turned.appearance.effects.extend([transform(json!({"rotate": 45})), hidden("path.offsetPath", json!({"offset": 4}))]);
    let mut moved = Node::path(NodeId(32), triangle(30.0), Appearance::default_art());
    moved.appearance.effects.push(hidden("distort.transform", json!({"moveH": 10})));
    let mut art = Node::group(NodeId(30), vec![Arc::new(turned), Arc::new(moved)]);
    let xf = Affine::scale_non_uniform(4.0, 1.0);
    let evaluated = crate::place_as_objects(&mut art, &Document::new(120.0, 100.0), xf, None, |n, scale| {
        place_art(n, xf, Scaling { strokes: true, effects: Some(scale), ..Default::default() });
    });
    assert!(evaluated, "the turned triangle is the art of its effect");
    let effects = art.children().unwrap().iter().map(|c| c.appearance.effects.iter().map(|e| (e.id.as_str(), e.visible)).collect::<Vec<_>>());
    assert_eq!(effects.collect::<Vec<_>>(), [[("path.offsetPath", false)], [("distort.transform", false)]]);
    let param = |child: usize, key: &str| art.children().unwrap()[child].appearance.effects[0].params[key].as_f64().unwrap();
    assert!((param(0, "offset") - 8.0).abs() < 1e-6, "the mean of the two scales is 2");
    assert!((param(1, "moveH") - 40.0).abs() < 1e-6, "the move follows the horizontal scale");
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

fn transform(params: Value) -> Effect {
    fx("distort.transform", params)
}

/// A triangle: the center of its bounds moves in it when it turns.
fn triangle(at: f64) -> PathData {
    let mut path = BezPath::new();
    path.move_to((at, 20.0));
    path.line_to((at + 60.0, 30.0));
    path.line_to((at + 10.0, 70.0));
    path.close_path();
    PathData::from_bezpath(&path)
}

/// Placements that do not keep the corners of the art's bounds: turned by 45 degrees with a scale
/// and with a reflection, and with `skewed`, skewed and stretched at an angle too.
fn turned_placements(skewed: bool) -> Vec<Affine> {
    let turn = Affine::translate((30.0, -12.0)) * Affine::rotate(std::f64::consts::FRAC_PI_4);
    let mut all = vec![turn * Affine::scale(1.6), turn * Affine::scale_non_uniform(-1.0, 1.0)];
    if skewed {
        all.extend([Affine::new([1.0, 0.0, 0.7, 1.0, 5.0, 0.0]), turn * Affine::scale_non_uniform(3.0, 1.0)]);
    }
    all
}

/// Placements with the options of a Transform effect that follows each of them without a skew.
fn turned_transforms() -> Vec<(Affine, Value)> {
    let even = turned_placements(true).into_iter().map(|a| (a, json!({"scaleH": 150, "scaleV": 150, "moveV": 4})));
    let turning = json!({"rotate": 30, "scaleH": 120, "scaleV": 120, "reflectX": true, "moveH": 7});
    even.chain(turned_placements(false).into_iter().map(|a| (a, turning.clone()))).collect()
}

fn with_reference(params: &Value, reference: usize) -> Value {
    let mut params = params.clone();
    params["reference"] = json!(reference);
    params
}

fn follow(effects: &mut [Effect], a: Affine) {
    follow_effects(effects, a.with_translation(Vec2::ZERO), Later::NONE, 1);
}

fn assert_same_paths(got: &[PathData], want: &[PathData], what: &str) {
    // Each anchor's point and the ends of its handles.
    let points = |paths: &[PathData]| {
        paths.iter().flat_map(|p| &p.subpaths).flat_map(|s| &s.anchors).flat_map(|a| [a.p, a.h_in, a.h_out]).collect::<Vec<Point>>()
    };
    let (got, want) = (points(got), points(want));
    assert!(!want.is_empty(), "{what}: no art");
    let close = got.len() == want.len() && got.iter().zip(&want).all(|(g, w)| (*g - *w).hypot() < 1e-6);
    assert!(close, "{what}: {got:?}, expected {want:?}");
}

/// In art turned by any angle or skewed, a Transform effect that needs no skew draws what it draws
/// in the file, placed: about each of its nine reference points, with copies, and after another
/// Transform effect. Curves keep their handles.
#[test]
fn a_transform_effect_keeps_its_reference_point_in_turned_art() {
    let draw = |effects: &[Effect], path: &PathData| crate::apply_geometry(effects, path, path.bounds().unwrap());
    let files = [("triangle", triangle(10.0)), ("ellipse", shapes::ellipse(Rect::new(10.0, 20.0, 70.0, 50.0)))];
    for ((what, file), (a, params)) in files.iter().flat_map(|file| turned_transforms().into_iter().map(move |t| (file, t))) {
        for reference in 0..9 {
            let mut copies = with_reference(&params, reference);
            copies["copies"] = json!(2);
            for effects in [
                vec![transform(with_reference(&params, reference))],
                vec![transform(copies)],
                vec![transform(with_reference(&params, 0)), transform(with_reference(&params, reference))],
            ] {
                let want = draw(&effects, file).transformed(a);
                let mut placed = effects.clone();
                follow(&mut placed, a);
                let got = draw(&placed, &file.transformed(a));
                assert_same_paths(&[got], &[want], &format!("{what}, {a:?}, {effects:?}"));
            }
        }
    }
}

/// Art placed in a file that is itself placed keeps the point through both placements, and has a
/// plain reference point again where the two together turn it by 90 degrees.
#[test]
fn a_reference_point_follows_two_placements() {
    let file = triangle(10.0);
    let params = json!({"rotate": 30, "scaleH": 120, "scaleV": 120, "reference": 0});
    let draw = |params: &Value, path: &PathData| crate::apply_geometry(&[transform(params.clone())], path, path.bounds().unwrap());
    let eighth = Affine::rotate(std::f64::consts::FRAC_PI_4);
    for outer in [Affine::rotate(0.3) * Affine::scale(2.0), eighth] {
        let both = placed(placed(params.clone(), eighth), outer);
        let a = outer * eighth;
        assert_same_paths(&[draw(&both, &file.transformed(a))], &[draw(&params, &file).transformed(a)], &format!("{outer:?}"));
    }
    let quarter = placed(placed(params, eighth), eighth);
    assert_eq!((quarter["reference"].as_u64(), quarter.get("referenceMap")), (Some(2), None));
}

/// With Random on, an effect that turns its art by a part of 360 degrees turns it about the same
/// point in turned art.
#[test]
fn a_random_part_of_a_full_turn_keeps_its_reference_point() {
    let file = triangle(10.0);
    let effects = [transform(json!({"rotate": 360, "random": true, "reference": 0}))];
    let ctx = crate::GeomContext { seed: 1, ..Default::default() };
    let draw = |effects: &[Effect], path: &PathData| crate::apply_geometry_with(effects, path, path.bounds().unwrap(), &ctx);
    for a in turned_placements(false) {
        let mut placed = effects.clone();
        follow(&mut placed, a);
        assert_same_paths(&[draw(&placed, &file.transformed(a))], &[draw(&effects, &file).transformed(a)], &format!("{a:?}"));
    }
}

/// A Transform effect keeps its reference point in art that a placement turned after it stretched
/// one axis billions of times more than the other: the map has a small determinant and an inverse.
#[test]
fn a_reference_point_stays_in_art_turned_after_an_extreme_stretch() {
    let file = triangle(10.0);
    let draw = |effects: &[Effect], path: &PathData| crate::apply_geometry(effects, path, path.bounds().unwrap());
    for (x, y) in [(1e-10, 1.0), (1.0, 1e-10), (1e-14, -1.0)] {
        let a = Affine::rotate(std::f64::consts::FRAC_PI_4) * Affine::scale_non_uniform(x, y);
        for reference in 0..9 {
            let effects = [transform(json!({"rotate": 180, "reference": reference}))];
            let mut placed = effects.clone();
            follow(&mut placed, a);
            let want = draw(&effects, &file).transformed(a);
            assert_same_paths(&[draw(&placed, &file.transformed(a))], &[want], &format!("{x} by {y}, reference {reference}"));
        }
    }
}

/// An object that takes a look whose Transform effects are in another order keeps the map that its
/// placement gave each of them. An effect that also changed takes the map of the one it was, unless
/// it is about another point now.
#[test]
fn transform_effects_in_another_order_keep_their_maps() {
    let (turned, skewed) = (json!([0.8, 0.6, -0.6, 0.8]), json!([1.0, 0.0, 0.7, 1.0]));
    // Each effect is its angle, its reference point and its map.
    let look = |effects: &[(i32, usize, Option<&Value>)]| {
        let effect = |(rotate, reference, map): &(i32, usize, Option<&Value>)| {
            let mut params = json!({"rotate": rotate, "reference": reference});
            if let Some(map) = map {
                params["referenceMap"] = (*map).clone();
            }
            transform(params)
        };
        Appearance { effects: effects.iter().map(effect).collect(), ..Default::default() }
    };
    // Effects B and A are about one point, and only A has a map.
    let (a, b, c) = ((10, 0, Some(&turned)), (20, 0, None), (30, 8, Some(&skewed)));
    for (was, now, want) in [
        (vec![a, c], vec![(30, 8), (10, 0)], vec![Some(&skewed), Some(&turned)]),
        (vec![a, b, c], vec![(30, 8), (10, 0), (20, 0)], vec![Some(&skewed), Some(&turned), None]),
        (vec![a, b, c], vec![(20, 0), (10, 0), (30, 8)], vec![None, Some(&turned), Some(&skewed)]),
        // One of them turns by another angle too.
        (vec![a, b, c], vec![(30, 8), (15, 0), (20, 0)], vec![Some(&skewed), Some(&turned), None]),
        // Two effects are about other points now: one about the point that the other was about.
        (vec![a, c], vec![(10, 8), (30, 2)], vec![None, None]),
        (vec![a, c], vec![(10, 0), (30, 0)], vec![Some(&turned), None]),
        // One of them is gone.
        (vec![a, b, c], vec![(30, 8), (20, 0)], vec![Some(&skewed), None]),
    ] {
        let mut taken = look(&now.iter().map(|(rotate, at)| (*rotate, *at, None)).collect::<Vec<_>>());
        // The new look may write the same numbers as decimals, and defaults out.
        for (e, (rotate, _)) in taken.effects.iter_mut().zip(&now) {
            e.params["rotate"] = json!(f64::from(*rotate));
            e.params["copies"] = json!(0);
        }
        crate::keep_reference_maps(&look(&was), &mut taken);
        let got: Vec<_> = taken.effects.iter().map(|e| e.params.get("referenceMap")).collect();
        assert_eq!(got, want, "{was:?} to {now:?}");
    }
}

/// Of effects with the same params, the shown one and the hidden one each keep their own map when the
/// new look has them the other way round. An effect that is only shown or hidden keeps its map too.
#[test]
fn shown_and_hidden_transform_effects_keep_their_own_maps() {
    let (turned, skewed) = (json!([0.8, 0.6, -0.6, 0.8]), json!([1.0, 0.0, 0.7, 1.0]));
    // Each effect is its angle, whether it is shown, and its map.
    let effect = |rotate: i32, visible: bool, map: Option<&Value>| {
        let mut e = transform(json!({"rotate": rotate, "reference": 0}));
        if let Some(map) = map {
            e.params["referenceMap"] = map.clone();
        }
        Effect { visible, ..e }
    };
    for (was, now, want) in [
        ([(10, true), (10, false)], [(10, false), (10, true)], [&skewed, &turned]),
        ([(10, true), (10, false)], [(10, false), (10, false)], [&turned, &skewed]),
        ([(10, true), (20, true)], [(20, false), (10, false)], [&skewed, &turned]),
    ] {
        let maps = [&turned, &skewed];
        let look = |effects: Vec<Effect>| Appearance { effects, ..Default::default() };
        let old = look(was.iter().zip(maps).map(|((rotate, visible), map)| effect(*rotate, *visible, Some(map))).collect());
        let mut taken = look(now.iter().map(|(rotate, visible)| effect(*rotate, *visible, None)).collect());
        crate::keep_reference_maps(&old, &mut taken);
        let got: Vec<_> = taken.effects.iter().map(|e| e.params.get("referenceMap")).collect();
        assert_eq!(got, want.map(Some), "{was:?} to {now:?}");
    }
}

/// A map for the reference point that a file brings and that has no inverse is left out.
#[test]
fn a_reference_map_without_an_inverse_is_left_out() {
    let file = triangle(10.0);
    let draw = |params: Value| crate::apply_geometry(&[transform(params)], &file, file.bounds().unwrap());
    let want = draw(json!({"rotate": 30, "reference": 0}));
    // The products of [0.1, 0.2, 0.3, 0.6] differ by rounding only.
    for map in [json!([1, 1, 1, 1]), json!([0.1, 0.2, 0.3, 0.6]), json!([0, 0, 0, 0]), json!([1, 2]), json!("x")] {
        let got = draw(json!({"rotate": 30, "reference": 0, "referenceMap": map}));
        assert_same_paths(&[got], std::slice::from_ref(&want), &map.to_string());
    }
}

/// The art `n` draws, its geometry effects applied, as the paths in it.
fn drawn(n: &Node) -> Vec<PathData> {
    let mut art = Node::group(NodeId(0), vec![Arc::new(n.clone())]);
    crate::group::members_as_drawn(None, &mut art);
    let mut paths = vec![];
    art.walk(&mut |n| paths.extend(n.path_data().cloned()));
    paths
}

/// A Transform effect keeps its reference point in turned art wherever the effect is: on a group,
/// before a drop shadow that its copies carry, and on a fill, with Scale Strokes & Effects and a
/// second Transform effect after its copies. The room of a drop shadow listed before it, or stored
/// on it, turns with the art.
#[test]
fn a_transform_effect_keeps_its_reference_point_on_groups_and_fills() {
    let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let path = |id: u64, at: f64| Node::path(NodeId(id), triangle(at), look());
    let group = || Node::group(NodeId(9), vec![Arc::new(path(1, 10.0)), Arc::new(path(2, 90.0))]);
    let shadow = || fx("stylize.dropShadow", json!({"x": 5, "y": 3, "blur": 4}));
    for (a, params) in turned_transforms() {
        for reference in [0, 4, 5] {
            let params = with_reference(&params, reference);
            let mut copies = params.clone();
            copies["copies"] = json!(2);
            let mut scaling = copies.clone();
            scaling["strokes"] = json!(true);
            let on_object = |mut n: Node, effects: Vec<Effect>| {
                n.appearance.effects = effects;
                n
            };
            let mut filled = path(1, 10.0);
            *filled.appearance.items[0].effects_mut() = vec![transform(scaling.clone()), transform(params.clone()), transform(copies.clone())];
            let mut shaded = path(1, 10.0);
            *shaded.appearance.items[0].effects_mut() = vec![shadow(), transform(scaling), transform(params.clone())];
            // Export and Expand Appearance store the shadow on the Transform effect and take it out.
            let mut taken_out = vec![shadow(), transform(params.clone())];
            crate::raster::pin_list(&mut taken_out);
            taken_out.remove(0);
            for (what, n) in [
                ("a group", on_object(group(), vec![transform(params.clone())])),
                ("a group's copies", on_object(group(), vec![shadow(), transform(copies.clone())])),
                ("a path's copies", on_object(path(1, 10.0), vec![shadow(), transform(copies.clone())])),
                ("a fill", filled),
                ("a path after its shadow", on_object(path(1, 10.0), vec![shadow(), transform(params.clone())])),
                ("a path whose shadow was taken out", on_object(path(1, 10.0), taken_out)),
                ("a fill after its shadow", shaded),
            ] {
                let want: Vec<PathData> = drawn(&n).iter().map(|p| p.transformed(a)).collect();
                let mut placed = n;
                placed.transform(a, false);
                follow(&mut placed.appearance.effects, a);
                for item in &mut placed.appearance.items {
                    follow(item.effects_mut(), a);
                }
                assert_same_paths(&drawn(&placed), &want, &format!("{what}, {a:?}, reference {reference}"));
            }
        }
    }
}

/// A raster effect whose distance is at the end of its range, and so does not scale up, adds as much
/// to the box of a Transform effect after it in turned art as in the file, through a second placement
/// too.
#[test]
fn a_reference_point_after_a_distance_at_its_limit_keeps_the_box_of_the_file() {
    let file = triangle(10.0);
    let draw = |effects: &[Effect], path: &PathData| crate::apply_geometry(effects, path, path.bounds().unwrap());
    let outer = Affine::rotate(0.3) * Affine::scale(2.0);
    for a in turned_placements(false) {
        for reference in 0..9 {
            let turn = json!({"rotate": 30, "reference": reference});
            let effects = [fx("blur.gaussian", json!({"radius": crate::GAUSSIAN_BLUR_MAX_RADIUS})), transform(turn.clone())];
            // The effect adds room in the file.
            if reference == 0 {
                assert_ne!(draw(&effects, &file), draw(&[transform(turn)], &file));
            }
            let mut placed = effects.clone();
            for (step, whole) in [(a, a), (outer, outer * a)] {
                follow(&mut placed, step);
                let got = draw(&placed, &file.transformed(whole));
                assert_same_paths(&[got], &[draw(&effects, &file).transformed(whole)], &format!("{whole:?}, reference {reference}"));
            }
        }
    }
}

/// The members that a 3D effect builds from, and the image of a Rasterize effect, take a Transform
/// effect before or after it about the same point in turned art.
#[test]
fn a_reference_point_stays_for_solids_and_images() {
    let file = [shapes::rectangle(Rect::new(10.0, 20.0, 60.0, 40.0)), triangle(80.0)];
    for (a, params) in turned_transforms() {
        let effect = transform(with_reference(&params, 0));
        let mut followed = [effect.clone()];
        follow(&mut followed, a);

        let reshaped = |effects: &[Effect], a: Affine| {
            let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let member = |(i, p): (usize, &PathData)| Arc::new(Node::path(NodeId(i as u64 + 1), p.transformed(a), look()));
            let n = Node::group(NodeId(9), file.iter().enumerate().map(member).collect());
            let mut shapes = crate::solids::members(&n, "").unwrap();
            crate::solids::reshape_members(&n, effects, &mut shapes);
            shapes.into_iter().map(|s| s.path).collect::<Vec<_>>()
        };
        let want: Vec<PathData> = reshaped(std::slice::from_ref(&effect), Affine::IDENTITY).iter().map(|p| p.transformed(a)).collect();
        assert_same_paths(&reshaped(&followed, a), &want, &format!("members, {a:?}"));

        let maps = |e: &Effect, a: Affine| {
            let made = |_: &[Effect]| (file[1].transformed(a), crate::Carry::default());
            super::places_of(&[fx(crate::RASTERIZE, json!({})), e.clone()], &[1], &made, 1).unwrap()
        };
        assert_same(maps(&followed[0], a)[0], a * maps(&effect, Affine::IDENTITY)[0] * a.inverse(), &format!("image, {a:?}"));
    }
}

/// The places of an image of art with too many anchors to copy keep the reference point of the
/// Transform effect after them in turned art.
#[test]
fn a_reference_point_stays_for_the_places_of_an_image_of_many_anchors() {
    // A triangle with many anchors along one side.
    let side = (0..50_000).map(|i| Point::new(80.0 + 60.0 * f64::from(i) / 49_999.0, 20.0 + 10.0 * f64::from(i) / 49_999.0));
    let file = PathData::single(SubPath::polyline(&side.chain([Point::new(90.0, 70.0)]).collect::<Vec<_>>(), true));
    assert!(file.anchor_count() * 41 > crate::distort::MAX_COPY_ANCHORS);
    for (a, params) in turned_transforms() {
        let effects = [transform(json!({"moveH": 5, "copies": 40})), transform(with_reference(&params, 0))];
        let mut followed = effects.clone();
        follow(&mut followed, a);
        let maps = |[copies, last]: &[Effect; 2], a: Affine| {
            let art = file.transformed(a);
            let made = |_: &[Effect]| (art.clone(), crate::Carry::default());
            super::places_of(&[fx(crate::RASTERIZE, json!({})), copies.clone(), last.clone()], &[1, 2], &made, 1).unwrap()
        };
        let (got, want) = (maps(&followed, a), maps(&effects, Affine::IDENTITY));
        assert_eq!((got.len(), want.len()), (41, 41), "{a:?}");
        for (k, (got, want)) in got.iter().zip(&want).enumerate() {
            assert_same(*got, a * *want * a.inverse(), &format!("place {k}, {a:?}"));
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

/// `n`, an object of a placed file, with its random Transform effects settled. Blends stay blends.
fn settled(n: Node) -> Node {
    let mut art = [Arc::new(n)];
    vectorcraft_doc::random_transform::settle_before_new_ids(&mut art, &mut 0, &|_| false);
    let [n] = art;
    Arc::unwrap_or_clone(n)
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
    let b = Rect::new(0.0, 0.0, 10.0, 10.0);
    let n = Node::path(NodeId(502), craft_geom::shapes::rectangle(b), look);
    let from_file = transform_affine(b, &random, 502);
    assert_ne!(transform_affine(b, &random, 7), from_file);
    let key = Arc::new(n.clone());
    let n = settled(n);
    for e in [&n.appearance.effects[0], &n.appearance.items[0].effects()[0]] {
        assert_eq!(e.params["random"], json!(false));
        assert_same(transform_affine(b, &e.params, 7), from_file, "settled");
    }
    assert_eq!(n.appearance.effects[1].params, plain);

    // A turned placement takes it as it takes the random one, and the raster effects listed before
    // it follow it as they followed the random one. The limit of a move that the file's own map
    // makes too long applies once placed. A reflection turns with the art, which one with Random on
    // can't do.
    let turned = Affine::rotate(0.5);
    let long = json!({"moveH": 1.0e7, "moveMap": [1.0e6, 0, 0, 1], "random": true});
    for (params, turns) in [(&random, false), (&json!({"rotate": 40, "reflectX": true, "random": true}), true), (&long, false)] {
        let effect = fx("distort.transform", params.clone());
        let look = Appearance { effects: vec![effect.clone()], ..Default::default() };
        let from_file = settled(Node::path(NodeId(502), craft_geom::shapes::rectangle(b), look));
        let kept = &from_file.appearance.effects[0];
        let step = |e: &Effect, seed| crate::raster::transform_step(e, seed).expect("one step without copies");
        assert_same(step(kept, None), step(&effect, Some(502)), "raster effects");
        let at = turned.transform_rect_bbox(b);
        let want = if turns {
            turned * transform_affine(b, params, 502) * turned.inverse()
        } else {
            transform_affine(at, &placed(params.clone(), turned), 502)
        };
        assert_same(transform_affine(at, &placed(kept.params.clone(), turned), 7), want, "settled, then placed");
    }

    // A random effect that another Transform effect stores is settled with it, though that one is
    // not random itself.
    let mut look = Appearance::basic(Paint::None, Paint::None, 1.0);
    let stored = json!([{"id": "distort.transform", "params": {"moveH": 80, "random": true}, "visible": true}]);
    look.effects = vec![fx("distort.transform", json!({"rotate": 40, "_rasterEffects": stored}))];
    let storing = settled(Node::path(NodeId(502), craft_geom::shapes::rectangle(b), look));
    let params = &storing.appearance.effects[0].params;
    let inner = &params["_rasterEffects"][0]["params"];
    let want = transform_affine(b, &json!({"moveH": 80, "random": true}), 502);
    assert_same(transform_affine(b, inner, 7), want, "stored");
    assert_eq!((inner.get("randomSettled"), params.get("randomSettled")), (Some(&json!(true)), None));

    let mut look = Appearance::basic(Paint::None, Paint::None, 1.0);
    look.items[0].effects_mut().push(fx("distort.transform", random.clone()));
    let mut instance = Node::new(NodeId(502), NodeKind::SymbolInstance { symbol: "Bar".into(), xf: Affine::IDENTITY });
    instance.appearance = look.into();
    let blend = Node::new(NodeId(503), NodeKind::Blend { children: vec![key.clone(), key], spec: Default::default() });
    for left in [instance, blend] {
        assert_eq!(settled(left.clone()), left);
    }
}

/// A move that the file's own map takes past the largest reach is limited in the file, and the
/// placement scales and turns the limited move.
#[test]
fn a_move_limited_in_the_file_takes_the_placement() {
    let file = json!({"moveH": 1.0e7, "moveV": 400, "moveMap": [200, 0, 0, 1]});
    let moved = |p: &Value| transform_affine(Rect::ZERO, p, 0).translation();
    assert_eq!(moved(&file), craft_geom::Vec2::new(1.0e9, 400.0));
    let half = Affine::scale(0.5);
    let once = placed(file.clone(), half);
    assert_eq!(moved(&once), craft_geom::Vec2::new(5.0e8, 200.0));
    assert_eq!(moved(&placed(once, half)), craft_geom::Vec2::new(2.5e8, 100.0), "placed again");
    let quarter = Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
    assert_eq!(moved(&placed(file.clone(), quarter)), craft_geom::Vec2::new(-400.0, 1.0e9));
    // Small enough, the limited move becomes plain values.
    let small = placed(file, Affine::scale(1.0 / 1024.0));
    assert_eq!((small["moveH"].as_f64(), small["moveV"].as_f64(), small.get("moveMap")), (Some(976_562.5), Some(0.390625), None));
}

/// A map for the move that a file brings gives a finite move, or none when it is not a map.
#[test]
fn a_move_map_from_a_file_is_limited() {
    for (map, want) in [(json!([1.0e308, 0, -1.0e308, 0]), 0.0), (json!([1.0e308, 0, 0, 0]), 1.0e9), (json!([1, 2]), 1.0e7), (json!("x"), 1.0e7)] {
        let params = json!({"moveH": 1.0e300, "moveV": 1.0e300, "moveMap": map});
        assert_eq!(transform_affine(Rect::ZERO, &params, 0).translation().x, want, "{params}");
    }
}

/// Art that joins a document has the placed move of each Transform effect in its plain values, on
/// fills, type paths and in opacity masks too. The effect does the same, unless Random takes its
/// shares of the new values or the move is over the longest one. Other effects stay as they are.
#[test]
fn art_that_joins_a_document_has_plain_transform_effects() {
    use vectorcraft_doc::color::Paint;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind, OpacityMask};

    let quarter = Affine::new([0.0, 2.0, -2.0, 0.0, 0.0, 0.0]);
    let random = placed(json!({"moveH": 40, "moveV": 6, "scaleH": 150, "random": true}), quarter);
    assert!(random.get("moveMap").is_some() && random["scaleSharesSwapped"] == json!(true), "{random}");
    let limited = json!({"moveH": 3.0, "moveV": 4.0, "moveMap": [2.0, 0.0, 0.0, 1.0e8]});
    let other = json!({"x": 5, "moveMap": [1.0, 0.0, 0.0, 1.0]});
    let square = |id: u64, effect: Effect| {
        let mut look = Appearance::basic(Paint::None, Paint::None, 1.0);
        look.effects = vec![effect.clone()];
        look.items[0].effects_mut().push(effect);
        Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
    };
    let mut text = TextObject::point(Point::ZERO, "a", CharStyle::default());
    text.type_path_paint = Some(Box::new(Appearance::clone(&square(1, fx("distort.transform", random)).appearance)));
    let mut masked = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(square(3, fx("distort.transform", limited)), true)));
    let mut art = Node::group(NodeId(4), vec![masked.into(), square(5, fx("stylize.dropShadow", other.clone())).into()]);
    crate::plain_transforms(&mut art);

    let effects = |look: &Appearance| [&look.effects[0], &look.items[0].effects()[0]].map(|e| e.params.clone());
    let [masked, shadowed] = art.children().unwrap().as_slice() else { panic!("two members") };
    let NodeKind::Text(t) = &masked.kind else { panic!("type") };
    for e in effects(t.type_path_paint.as_deref().unwrap()) {
        assert_eq!((e["moveH"].as_f64(), e["moveV"].as_f64()), (Some(-12.0), Some(80.0)), "{e}");
        assert_eq!((e.get("moveMap"), e.get("scaleSharesSwapped"), &e["random"]), (None, None, &json!(true)), "{e}");
    }
    for e in effects(&masked.extras().mask.as_ref().unwrap().art.appearance) {
        assert!(e.get("moveMap").is_none(), "{e}");
        let (h, v) = (e["moveH"].as_f64().unwrap(), e["moveV"].as_f64().unwrap());
        assert!((h - 0.15).abs() < 1e-9 && (v - 1.0e7).abs() < 1e-3, "the longest move in the same direction: {e}");
    }
    assert_eq!(effects(&shadowed.appearance), [other.clone(), other]);
}

/// A drop shadow before Transform effects draws where the placement takes it, whether those
/// effects follow the placement exactly (a quarter turn) or need a skew they do not have (45°).
#[test]
fn a_shadow_before_transform_effects_follows_a_stretch() {
    let offset = |effects: &[Effect]| shadow_offset(effects, 1);
    let a = Affine::scale_non_uniform(4.0, 1.0);
    for rotate in [90, 45] {
        let mut effects = [
            fx("stylize.dropShadow", json!({"x": 5, "y": 3, "blur": 4})),
            fx("distort.transform", json!({"moveH": 5})),
            fx("distort.transform", json!({"rotate": rotate, "scaleH": 150})),
        ];
        let want = a * offset(&effects);
        follow_effects(&mut effects, a, Later::NONE, 1);
        let got = offset(&effects);
        assert!((got - want).hypot() < 1e-6, "{rotate}: {got:?}, expected {want:?}");
    }
}

/// A drop shadow before a Transform effect with Random on draws where the placement takes it, by the
/// shares its own object takes: in the object's effects, and on a fill under the object's Transform
/// effect.
#[test]
fn a_shadow_before_a_random_transform_effect_follows_the_placement() {
    let shadow = || fx("stylize.dropShadow", json!({"x": 5, "y": 3, "blur": 4}));
    let random = || transform(json!({"rotate": 120, "scaleH": 300, "scaleV": 150, "moveH": 40, "random": true}));
    let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
    for a in [Affine::scale_non_uniform(4.0, 1.0), Affine::new([0.0, 1.6, -1.6, 0.0, 0.0, 0.0]), turn * Affine::scale(1.6)] {
        for id in [3, 4] {
            let mut own = Node::path(NodeId(id), triangle(10.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let mut filled = own.clone();
            own.appearance.effects = vec![shadow(), random()];
            filled.appearance.effects = vec![random()];
            *filled.appearance.items[0].effects_mut() = vec![shadow()];
            let on_object = |n: &Node| shadow_offset(&n.appearance.effects, id);
            let on_fill = |n: &Node| shadow_offset(&crate::item_effects_in(&n.appearance.effects, n.appearance.items[0].effects(), id), id);

            let want = [a * on_object(&own), a * on_fill(&filled)];
            follow_placement(&mut own, a, Later::NONE);
            follow_placement(&mut filled, a, Later::NONE);
            for (what, got, want) in [("object", on_object(&own), want[0]), ("fill", on_fill(&filled), want[1])] {
                assert!((got - want).hypot() < 1e-6, "{what} {id}, {a:?}: {got:?}, expected {want:?}");
            }
        }
    }
}

/// A placed document in a group with a Transform effect.
fn placed_in_a_turned_group() -> Node {
    let placed = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/badge.vectorcraft"),
        key: "badge".into(),
        bounding: false,
        page_box: Default::default(),
        width: 10.0,
        height: 10.0,
        xf: Affine::rotate(0.4),
        placement: Default::default(),
    };
    let badge = Node::new(NodeId(2), vectorcraft_doc::NodeKind::PlacedDocument(Box::new(placed)));
    let mut group = Node::group(NodeId(1), vec![Arc::new(badge)]);
    group.appearance.effects.push(transform(json!({"rotate": 45})));
    group
}

/// The only placed document in `group` ([`placed_in_a_turned_group`]).
fn badge(group: &Node) -> &Node {
    let [badge] = group.children().unwrap().as_slice() else { panic!("one member") };
    badge
}

/// The art in `group` placed by `a`.
fn placed_group(group: &Node, a: Affine) -> Node {
    let mut group = group.clone();
    vectorcraft_doc::pattern::place_art(&mut group, a, vectorcraft_doc::Scaling::default());
    follow_placement(&mut group, a, Later::NONE);
    group
}

/// Art that is made editable and then placed again: what the Transform effects do to a placed document
/// in it is the same as when the art is placed once by both placements.
#[test]
fn a_placed_document_keeps_what_the_effects_around_it_do_when_it_is_placed_again() {
    let group = placed_in_a_turned_group();
    let (first, second) = (Affine::scale_non_uniform(4.0, 1.0), Affine::scale_non_uniform(1.0, 3.0));
    let once = placed_group(&group, second * first);
    let made = placed_group(&group, first);
    let twice = placed_group(&made, second);
    let around = |group: &Node| **badge(group).extras().placed_around.as_ref().unwrap();
    assert!(around(&made)[0] != around(&made)[1], "the turn can't follow the stretch");
    for (got, want) in around(&twice).into_iter().zip(around(&once)) {
        assert_same(got, want, "placed twice");
    }
}

/// A placed document forgets what the Transform effects around it did to its art once they are gone or
/// changed. It keeps that when it is turned itself, or when another group with such an effect holds the rest.
#[test]
fn a_placed_document_forgets_the_effects_that_are_gone_from_around_it() {
    use vectorcraft_doc::Document;

    let with = |root: Node| {
        let mut d = Document::new(120.0, 100.0);
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(root));
        d
    };
    let made = placed_group(&placed_in_a_turned_group(), Affine::scale_non_uniform(4.0, 1.0));
    let before = with(made.clone());
    let edited = |edit: &dyn Fn(&mut Node)| {
        let mut n = made.clone();
        edit(&mut n);
        n
    };
    let turn_badge = |n: &mut Node| {
        let badge = Arc::make_mut(&mut n.children_mut().unwrap()[0]);
        let vectorcraft_doc::NodeKind::PlacedDocument(p) = &mut badge.kind else { panic!("a placed document") };
        p.xf = Affine::rotate(0.3) * p.xf;
    };
    let mut wrapped = Node::group(NodeId(5), vec![Arc::new(made.clone())]);
    wrapped.appearance.effects.push(transform(json!({"rotate": 20})));
    let cases = [
        ("turned", edited(&turn_badge), true),
        ("in another turned group", wrapped, true),
        ("effect removed", edited(&|n| n.appearance.effects.clear()), false),
        ("effect hidden", edited(&|n| n.appearance.effects[0].visible = false), false),
        ("effect changed", edited(&|n| n.appearance.effects[0].params = json!({"rotate": 30})), false),
        ("moved out", badge(&made).clone(), false),
    ];
    for (case, root, want) in cases {
        let mut d = with(root);
        crate::drop_stale_around(&before, &mut d);
        let mut kept = vec![];
        d.walk(|n| kept.extend(matches!(n.kind, vectorcraft_doc::NodeKind::PlacedDocument(_)).then(|| n.extras().placed_around.is_some())));
        assert_eq!(kept, [want], "{case}");
    }
}

/// Placed documents in opacity masks and in the art of symbols, graph designs and patterns forget the
/// effects that are gone from around them too.
#[test]
fn placed_documents_in_masks_and_definitions_forget_the_effects_that_are_gone() {
    use vectorcraft_doc::{Document, GraphDesign, NodeKind, OpacityMask, PatternDef, Symbol};

    let made = placed_group(&placed_in_a_turned_group(), Affine::scale_non_uniform(4.0, 1.0));
    let mut cleared = made.clone();
    cleared.appearance.effects.clear();
    for place in ["mask", "symbol", "graph design", "pattern"] {
        let with = |root: &Node| {
            let mut d = Document::new(120.0, 100.0);
            let art = Arc::new(root.clone());
            match place {
                "mask" => {
                    let mut masked = Node::path(NodeId(30), triangle(10.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
                    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(root.clone(), true)));
                    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(masked));
                }
                "symbol" => d.symbols.push(Symbol { name: "Badge".into(), art, dynamic: false }),
                "graph design" => d.graph_designs.push(GraphDesign { name: "Badge".into(), art }),
                _ => d.patterns.push(PatternDef::new("Badge", vec![art])),
            }
            d
        };
        for (root, want) in [(&made, true), (&cleared, false)] {
            let mut d = with(root);
            crate::drop_stale_around(&with(&made), &mut d);
            let mut kept = vec![];
            d.visit_stored(|n, _| {
                if matches!(n.kind, NodeKind::PlacedDocument(_)) {
                    kept.push(n.extras().placed_around.is_some());
                }
            });
            assert_eq!(kept, [want], "{place}");
        }
    }
}

/// A placed document that was scaled on its own becomes objects. The placed document in its art keeps what
/// the effects around both do to it, also those that were added to the outer one later, until one of them
/// is gone.
#[test]
fn a_placed_document_in_a_scaled_one_that_becomes_objects_keeps_the_effects_around_it() {
    use vectorcraft_doc::{Document, NodeKind, Scaling, pattern::place_art};

    let with = |root: Node| {
        let mut d = Document::new(120.0, 100.0);
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(root));
        d
    };
    let kept = |d: &Document| {
        let mut kept = vec![];
        d.walk(|n| kept.extend(matches!(n.kind, NodeKind::PlacedDocument(_)).then(|| n.extras().placed_around.is_some())));
        kept
    };
    let mut made = placed_group(&placed_in_a_turned_group(), Affine::scale_non_uniform(4.0, 1.0));
    made.id = NodeId(21);
    for added in [false, true] {
        let mut group = made.clone();
        let outer = Arc::make_mut(&mut group.children_mut().unwrap()[0]);
        outer.id = NodeId(22);
        let NodeKind::PlacedDocument(p) = &mut outer.kind else { panic!("a placed document") };
        p.xf = Affine::scale_non_uniform(1.0, 3.0) * p.xf;
        let xf = p.xf;
        if added {
            outer.appearance.effects.push(transform(json!({"rotate": 20})));
        }
        let outer = outer.clone();
        let before = with(group.clone());

        // The art of the outer document: another one in a turned group.
        let mut art = placed_in_a_turned_group();
        art.id = NodeId(31);
        Arc::make_mut(&mut art.children_mut().unwrap()[0]).id = NodeId(32);
        crate::place_as_objects(&mut art, &before, xf, Some(&outer), |n, scale| {
            place_art(n, xf, Scaling { strokes: true, effects: Some(scale), ..Default::default() });
        });
        let mut objects = Node::group(outer.id, vec![Arc::new(art)]);
        objects.appearance = outer.appearance.clone();
        group.children_mut().unwrap()[0] = Arc::new(objects);

        let mut d = with(group.clone());
        crate::drop_stale_around(&before, &mut d);
        assert_eq!(kept(&d), [true], "effect added: {added}");

        let objects = d.clone();
        group.appearance.effects.clear();
        d = with(group);
        crate::drop_stale_around(&objects, &mut d);
        assert_eq!(kept(&d), [false], "turn removed, effect added: {added}");
    }
}

/// The art of a placed document that becomes objects follows the effects around the document, when it is
/// told which document shows it.
#[test]
fn objects_of_a_placed_document_follow_the_effects_around_it() {
    use vectorcraft_doc::{Document, Scaling, pattern::place_art};

    let made = placed_group(&placed_in_a_turned_group(), Affine::scale_non_uniform(4.0, 1.0));
    let vectorcraft_doc::NodeKind::PlacedDocument(p) = &badge(&made).kind else { panic!("a placed document") };
    let mut shadowed = Node::path(NodeId(3), triangle(10.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    shadowed.appearance.effects.push(fx("stylize.dropShadow", json!({"x": 5, "y": 3, "blur": 4})));
    let in_file = shadow_offset(&shadowed.appearance.effects, 3);
    let turn = |group: &Node| crate::raster::transform_step(&group.appearance.effects[0], None).unwrap();
    // The group turns the art of the file, and the placement then stretches it.
    let want = Affine::scale_non_uniform(4.0, 1.0) * turn(&placed_in_a_turned_group()) * Affine::rotate(0.4) * in_file;
    let drawn = |within: Option<&Node>| {
        let mut n = shadowed.clone();
        crate::place_as_objects(&mut n, &Document::new(120.0, 100.0), p.xf, within, |n, scale| {
            place_art(n, p.xf, Scaling { strokes: true, effects: Some(scale), ..Default::default() });
        });
        turn(&made) * shadow_offset(&n.appearance.effects, 3)
    };
    assert!((drawn(Some(badge(&made))) - want).hypot() < 1e-6, "{:?}, expected {want:?}", drawn(Some(badge(&made))));
    assert!((drawn(None) - want).hypot() > 0.1, "the effects around the document change the shadow");
}

/// The offset of the first drop shadow that `effects`, those of object `seed`, draw.
fn shadow_offset(effects: &[Effect], seed: u64) -> Point {
    match raster_effects_of(effects, seed).first() {
        Some(RasterFx::DropShadow { dx, dy, .. }) => Point::new(*dx, *dy),
        other => panic!("expected a drop shadow, got {other:?}"),
    }
}

/// A Twist effect turns the other way in reflected art.
#[test]
fn a_twist_follows_a_reflection() {
    for (a, angle) in [(Affine::scale_non_uniform(-1.0, 1.0), -40.0), (Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]), 40.0)] {
        let mut effects = [fx("distort.twist", json!({"angle": 40}))];
        follow_effects(&mut effects, a, Later::NONE, 1);
        assert_eq!(effects[0].params["angle"].as_f64(), Some(angle), "{a:?}");
    }
}

/// The paths of a file that are evaluated before they are placed share one limit on what they hold. A
/// path past it keeps its effects.
#[test]
fn paths_evaluated_before_placement_share_a_limit() {
    use std::cell::Cell;

    use crate::placed::materialize_within;
    use vectorcraft_doc::Document;

    let doc = Document::new(120.0, 100.0);
    let stretch = Affine::scale_non_uniform(2.0, 1.0);
    let turned = |id| {
        let mut path = Node::path(NodeId(id), triangle(30.0), Appearance::default_art());
        path.appearance.effects.push(transform(json!({"rotate": 45})));
        path
    };
    let (first, second) = (turned(41), turned(42));
    let left = Cell::new(u64::MAX);
    let evaluated = materialize_within(&first, &doc, stretch, &left).unwrap();
    let one = u64::MAX - left.get();
    assert!(one > 3, "at least a triangle and its anchors: {one}");
    let art = Node::group(NodeId(40), vec![Arc::new(first.clone()), Arc::new(second.clone())]);
    let within = |limit: u64| {
        let left = Cell::new(limit);
        let made = materialize_within(&art, &doc, stretch, &left);
        (made.map(|made| made.children().unwrap().clone()), left.get())
    };

    let before = crate::art_left_out();
    let (both, rest) = within(2 * one);
    let both = both.unwrap();
    assert_eq!((&*both[0], rest), (&evaluated, 0));
    assert_ne!(*both[1], second);
    assert_eq!(crate::art_left_out(), before);
    let (some, rest) = within(2 * one - 1);
    let some = some.unwrap();
    assert_eq!((&*some[0], &*some[1], rest), (&evaluated, &second, 0));
    assert_eq!(crate::art_left_out(), before + 1, "an export warns of the path past the limit");
    assert_eq!(within(one - 1), (None, 0));
    assert_eq!(crate::art_left_out(), before + 3, "of both");

    // A path that keeps its effects does not draw as in the file, so an edit that needs whole effects fails.
    for (limit, whole) in [(2 * one, true), (2 * one - 1, false), (one - 1, false), (0, false)] {
        assert_eq!(crate::try_whole_effects(|| within(limit)).is_ok(), whole, "room for {limit} of {}", 2 * one);
    }
}

/// A path whose effect can't be applied in full before it is placed keeps the effect, and an evaluation
/// that requires whole effects fails.
#[test]
fn an_effect_incomplete_before_placement_fails_an_evaluation_of_whole_effects() {
    let doc = vectorcraft_doc::Document::new(120.0, 100.0);
    // Each copy is twice as large as the one before it, and those too far away are left out.
    for (copies, whole) in [(2, true), (100, false)] {
        let mut path = Node::path(NodeId(31), triangle(30.0), Appearance::default_art());
        path.appearance.effects.push(transform(json!({"rotate": 45, "scaleH": 200, "scaleV": 200, "copies": copies})));
        let evaluate = || crate::placed::materialize_path_effects(&path, &doc, Affine::scale_non_uniform(2.0, 1.0));
        assert_eq!(evaluate().is_some(), whole, "{copies} copies");
        let drawn = crate::try_whole_effects(|| evaluate().is_some());
        assert_eq!(drawn, if whole { Ok(true) } else { Err(crate::IncompleteEffect) }, "{copies} copies");
    }
}

/// The hidden effects of a path keep their order when its visible effect becomes art.
#[test]
fn hidden_effects_keep_their_order_when_the_visible_one_becomes_art() {
    let hidden = |id: &str| Effect { visible: false, ..fx(id, json!({})) };
    let (turn, offset, shadow) = ("distort.transform", "path.offsetPath", "stylize.dropShadow");
    let doc = vectorcraft_doc::Document::new(120.0, 100.0);
    let cases: [&[&str]; 4] = [&[turn, offset, shadow], &[turn, shadow, offset], &[shadow, turn, offset, shadow], &[offset, shadow, offset, turn]];
    for list in cases {
        let mut path = Node::path(NodeId(31), triangle(30.0), Appearance::default_art());
        path.appearance.effects = list.iter().map(|id| if *id == turn { transform(json!({"rotate": 45})) } else { hidden(id) }).collect();
        let art = crate::placed::materialize_path_effects(&path, &doc, Affine::scale_non_uniform(2.0, 1.0)).unwrap();
        let kept: Vec<_> = art.appearance.effects.iter().map(|e| (e.id.as_str(), e.visible)).collect();
        let want: Vec<_> = list.iter().filter(|id| **id != turn).map(|id| (*id, false)).collect();
        assert_eq!(kept, want, "the effects {list:?}");
    }
}
