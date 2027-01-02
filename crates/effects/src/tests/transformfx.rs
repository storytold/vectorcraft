//! The Transform effect's Transform Objects, Transform Patterns and Scale Strokes & Effects
//! options (#885).

use craft_geom::{Affine, PathData, Point, Rect, SubPath, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::arrow::stroke_pieces;
use vectorcraft_doc::{Appearance, AppearanceItem, Arrowhead, Dash, Document, Effect, LineJoin, Node, NodeId, NodeKind, StrokeLayer};

use crate::distort::{TransformOptions, transform_map, transform_move};
use crate::{bake_document, expand_outlined, has_transform_art, has_transform_options, reshape, transform_from_result, transform_places};

fn transform(params: Value) -> Effect {
    Effect { id: "distort.transform".into(), params, visible: true }
}

/// A 100 pt square at the origin with a 2 pt black stroke (dashed 4/2) and the Transform effect
/// `params`.
fn stroked(params: Value) -> Node {
    let mut n =
        Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
    if let Some(s) = n.appearance.stroke_mut() {
        s.dash = Some(Dash { pattern: vec![4.0, 2.0], offset: 0.0, align_corners: false });
    }
    n.appearance.effects.push(transform(params));
    n
}

/// A 100 pt square at the origin filled with pattern "p" placed at the identity, with the
/// Transform effect `params`.
fn patterned(params: Value) -> Node {
    let paint = Paint::Pattern { pattern: "p".into(), xf: Affine::IDENTITY };
    let mut n = Node::path(NodeId(8), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(paint, Paint::None, 0.0));
    n.appearance.effects.push(transform(params));
    n
}

/// The paths under `n`, in document order.
fn leaves(n: &Node) -> Vec<&Node> {
    let mut out = vec![];
    fn walk<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
        match n.children() {
            Some(ch) if !matches!(n.kind, NodeKind::Compound { .. }) => ch.iter().for_each(|c| walk(c, out)),
            _ => out.push(n),
        }
    }
    walk(n, &mut out);
    out
}

fn stroke_of(n: &Node) -> (f64, Vec<f64>) {
    let s = n.appearance.stroke().unwrap();
    (s.width, s.dash.as_ref().map(|d| d.pattern.clone()).unwrap_or_default())
}

fn pattern_xf(n: &Node) -> Affine {
    match n.appearance.fill_paint() {
        Paint::Pattern { xf, .. } => xf,
        p => panic!("not a pattern: {p:?}"),
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn the_options_default_to_what_the_effect_did_before() {
    let o = TransformOptions::of(&crate::merged_params("distort.transform", &json!({})));
    assert_eq!(o, TransformOptions { objects: true, patterns: false, strokes: false, copies_above: false });
    assert!(!o.reach_appearance());
    // An old effect, with no options stored, still draws as geometry alone.
    let n = stroked(json!({"scaleH": 50, "scaleV": 50, "copies": 2}));
    assert!(!has_transform_options(&n));
    assert!(!has_transform_art(&n));
}

#[test]
fn transform_objects_off_maps_nothing_and_makes_no_copies() {
    let b = Rect::new(0.0, 0.0, 100.0, 100.0);
    let (m, copies) = transform_map(b, &json!({"scaleH": 50, "moveH": 30, "copies": 3, "objects": false}), 0);
    assert_eq!((m, copies), (Affine::IDENTITY, 0));
    // A plain move with Transform Patterns on isn't a plain move any more: the pattern moves too.
    assert!(transform_move(&json!({"moveH": 30})).is_some());
    assert!(transform_move(&json!({"moveH": 30, "patterns": true})).is_none());
    assert!(transform_move(&json!({"moveH": 30, "strokes": true})).is_some(), "a move scales nothing");
    assert!(transform_move(&json!({"scaleH": 50, "objects": false, "strokes": true})).is_none());
}

#[test]
fn scale_strokes_and_effects_scales_the_stroke_and_dash_with_the_object() {
    let n = stroked(json!({"scaleH": 50, "scaleV": 50, "strokes": true}));
    assert!(has_transform_art(&n));
    let art = reshape(None, &n, None).unwrap();
    let paths = leaves(&art);
    assert_eq!(paths.len(), 1);
    let (w, dash) = stroke_of(paths[0]);
    assert!(close(w, 1.0), "{w}");
    assert_eq!(dash, vec![2.0, 1.0]);
    let b = paths[0].geometric_bounds().unwrap();
    assert!(close(b.width(), 50.0), "{b:?}");
}

#[test]
fn each_copy_scales_its_stroke_once_more() {
    let n = stroked(json!({"scaleH": 200, "scaleV": 200, "copies": 2, "strokes": true}));
    let art = reshape(None, &n, None).unwrap();
    let widths: Vec<f64> = leaves(&art).iter().map(|p| stroke_of(p).0).collect();
    assert_eq!(widths, vec![8.0, 4.0, 2.0], "the original on top");
    // Without the option the copies keep the original's weight.
    let plain = stroked(json!({"scaleH": 200, "scaleV": 200, "copies": 2}));
    assert!(!has_transform_art(&plain));
}

/// The map of a Transform effect is found again from the art it drew: about the center, about a
/// corner of the bounds before it, about bounds with the room of a shadow before it, and mirrored. One
/// that moves at random or flattens the art has none.
#[test]
fn a_transform_is_found_again_from_what_it_drew() {
    let path = PathData::new(vec![SubPath::polyline(&[Point::new(10.0, 20.0), Point::new(70.0, 30.0), Point::new(25.0, 90.0)], true)]);
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 30.0, "y": 0.0, "blur": 5.0, "opacity": 100.0}), visible: true };
    let cases = [
        vec![transform(json!({"moveH": 5.0, "moveV": -3.0}))],
        vec![transform(json!({"rotate": 30.0, "scaleH": 150.0, "scaleV": 60.0, "moveH": 7.0}))],
        vec![transform(json!({"rotate": 30.0, "scaleH": 150.0, "scaleV": 60.0, "moveH": 7.0, "reference": 0}))],
        vec![transform(json!({"reflectX": true, "scaleV": 200.0, "reference": 2}))],
        vec![shadow, transform(json!({"rotate": 45.0, "scaleH": 50.0}))],
    ];
    for effects in cases {
        let at = effects.len() - 1;
        let params = crate::raster::geometry_params(&effects, &effects[at], None, 0);
        let (map, _) = transform_map(path.bounds().unwrap(), &params, 0);
        let drawn = path.transformed(map);
        let found = transform_from_result(&effects, at, |back| drawn.transformed(back).bounds()).unwrap();
        let apart = found.as_coeffs().iter().zip(map.as_coeffs()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        assert!(apart < 1e-9, "{effects:?}: {found:?} for {map:?}");
    }
    for params in [json!({"moveH": 5.0, "random": true}), json!({"scaleH": 0.0})] {
        assert_eq!(transform_from_result(&[transform(params.clone())], 0, |_| path.bounds()), None, "{params}");
    }
}

/// The places of an object are where its art draws it, the original first and each copy with its
/// stroke's weight: about the reference point, and for a second Transform about all that the first draws.
#[test]
fn transform_places_are_where_the_art_draws_each_copy() {
    let first = json!({"scaleH": 50, "rotate": 90, "moveH": 30, "reference": 0, "copies": 2, "strokes": true});
    let second = json!({"scaleH": 150, "scaleV": 120, "reflectX": true, "copies": 1, "strokes": true});
    let once = json!({"scaleH": 50, "scaleV": 50, "moveV": 30, "strokes": true});
    let kept = json!({"scaleH": 50, "scaleV": 50, "moveH": 40, "copies": 3, "objects": false, "strokes": true});
    // About a corner of the box of art that a placement turned.
    let (sin, cos) = 30f64.to_radians().sin_cos();
    let turned = json!({"rotate": 45, "scaleH": 50, "reference": 0, "copies": 2, "strokes": true, "referenceMap": [cos, sin, -sin, cos]});
    for (list, count) in [(vec![first.clone()], 3), (vec![first, second], 6), (vec![once], 1), (vec![kept], 1), (vec![turned], 3)] {
        let mut n = stroked(json!({}));
        n.appearance.effects = list.iter().cloned().map(transform).collect();
        let art = reshape(None, &n, None).unwrap();
        let in_order = |mut rows: Vec<[f64; 5]>| {
            rows.sort_by(|a, b| a.iter().zip(b).map(|(a, b)| a.total_cmp(b)).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal));
            rows
        };
        // Adding zero makes a negative zero sort as zero.
        let row = |b: Rect, width: f64| [b.x0, b.y0, b.x1, b.y1, width].map(|v| (v * 1e6).round() / 1e6 + 0.0);
        let drawn = in_order(leaves(&art).iter().map(|p| row(p.geometric_bounds().unwrap(), stroke_of(p).0)).collect());
        assert!(transform_places(&n, count - 1).is_none(), "more than are asked for: {list:?}");
        let places = transform_places(&n, count).unwrap();
        assert_eq!(places.len(), count, "{list:?}");
        let placed = in_order(places.iter().map(|(map, by)| row(n.path_data().unwrap().transformed(*map).bounds().unwrap(), 2.0 * by)).collect());
        assert_eq!(placed, drawn, "{list:?}");
    }
}

/// The copies of a group are placed where its Transform only moves them, whether patterns and strokes
/// go along or not, and nothing is placed where another effect reshapes it.
#[test]
fn transform_places_of_a_group_are_known_for_moves() {
    let places = |effects: Vec<Effect>| {
        let mut g = Node::group(NodeId(9), vec![std::sync::Arc::new(stroked(json!({})))]);
        g.appearance.effects = effects;
        transform_places(&g, 3).map(|p| p.iter().map(|(map, by)| (map.translation().x, map.translation().y, *by)).collect::<Vec<_>>())
    };
    for on in [false, true] {
        let params = json!({"moveH": 3, "moveV": 4, "copies": 2, "patterns": on, "strokes": on});
        assert_eq!(places(vec![transform(params)]), Some(vec![(0.0, 0.0, 1.0), (3.0, 4.0, 1.0), (6.0, 8.0, 1.0)]), "{on}");
    }
    assert_eq!(places(vec![transform(json!({"moveH": 3, "rotate": 10, "copies": 2}))]), None);
    let twist = Effect { id: "distort.twist".into(), params: json!({"angle": 30}), visible: true };
    assert_eq!(places(vec![transform(json!({"moveH": 3})), twist]), None);
}

#[test]
fn transform_objects_off_keeps_the_geometry_and_scales_the_stroke_once() {
    let n = stroked(json!({"scaleH": 50, "scaleV": 50, "moveH": 40, "copies": 3, "objects": false, "strokes": true}));
    let art = reshape(None, &n, None).unwrap();
    let paths = leaves(&art);
    assert_eq!(paths.len(), 1, "no copies");
    assert_eq!(paths[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(close(stroke_of(paths[0]).0, 1.0));
}

#[test]
fn transform_patterns_moves_each_copys_pattern() {
    let n = patterned(json!({"moveH": 30, "copies": 2, "patterns": true}));
    assert!(has_transform_options(&n));
    let art = reshape(None, &n, None).unwrap();
    let xs: Vec<f64> = leaves(&art).iter().map(|p| pattern_xf(p).as_coeffs()[4]).collect();
    assert_eq!(xs, vec![60.0, 30.0, 0.0], "the original on top");
    // Without it, every copy's pattern stays put (the tiles don't follow the copies).
    let n = patterned(json!({"moveH": 30, "patterns": false, "strokes": false, "objects": true}));
    assert!(!has_transform_art(&n));
}

#[test]
fn transform_patterns_with_objects_off_moves_only_the_pattern() {
    let n = patterned(json!({"rotate": 45, "objects": false, "patterns": true}));
    let art = reshape(None, &n, None).unwrap();
    let paths = leaves(&art);
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0));
    assert_ne!(pattern_xf(paths[0]), Affine::IDENTITY);
}

#[test]
fn stroke_scaling_across_copies_stays_finite() {
    // A horizontal line stretched vertically barely grows, but its stroke would: the copies stop
    // before a stroke weight runs away.
    let mut n =
        Node::path(NodeId(9), shapes::line((0.0, 0.0).into(), (100.0, 0.0).into()), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    n.appearance.effects.push(transform(json!({"scaleH": 4000, "scaleV": 4000, "copies": 1000, "strokes": true})));
    if let Some(art) = reshape(None, &n, None) {
        for p in leaves(&art) {
            let w = stroke_of(p).0;
            assert!(w.is_finite() && w <= 1.0e6, "{w}");
        }
    }
}

/// `transform_growth` gives the widest stroke that a list of Transform effects draws: a scale that
/// flattens leaves the strokes with Transform Objects off, and a later effect shrinks all that those
/// before it grew.
#[test]
fn transform_growth_follows_the_strokes_through_stacked_effects() {
    let scale = |percent: f64, objects: bool| json!({"scaleH": percent, "scaleV": percent, "objects": objects, "strokes": true});
    let flat = json!({"scaleH": 0, "objects": false, "strokes": true});
    let copied = json!({"scaleH": 200, "scaleV": 200, "copies": 2, "strokes": true});
    let huge = || scale(100_000.0, false);
    for (what, list, times) in [
        ("a scale of 0 with Transform Objects off", vec![scale(300.0, true), flat], 3.0),
        ("a shrink after three large scales", vec![huge(), huge(), huge(), scale(0.0001, false)], 1000.0),
        ("a shrink after copies", vec![copied, scale(50.0, true)], 2.0),
    ] {
        let mut n = stroked(json!({}));
        n.appearance.effects = list.into_iter().map(transform).collect();
        let art = reshape(None, &n, None).unwrap();
        let widest = leaves(&art).iter().map(|p| stroke_of(p).0).fold(0.0, f64::max) / 2.0;
        let growth = crate::transform_growth(&n.appearance.effects, Some(n.id.0)).strokes;
        for (from, got) in [("drawn", widest), ("estimated", growth)] {
            assert!((got / times - 1.0).abs() < 1e-6, "{what}, {from}: {got} times, not {times}");
        }
    }
}

/// A 100 pt square at the origin with a solid gray fill and a 2 pt black stroke (dashed 4/2) that
/// carries the Transform effect `params` itself.
fn stroke_with_effect(params: Value) -> Node {
    let gray = Paint::solid(Color::rgb(0.5, 0.5, 0.5));
    let mut n =
        Node::path(NodeId(10), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(gray, Paint::solid(Color::BLACK), 2.0));
    if let Some(s) = n.appearance.stroke_mut() {
        s.dash = Some(Dash { pattern: vec![4.0, 2.0], offset: 0.0, align_corners: false });
        s.effects.push(transform(params));
    }
    n
}

/// A 100 pt square at the origin filled with pattern "p" placed at the identity, the fill carrying
/// the Transform effect `params` itself.
fn fill_with_effect(params: Value) -> Node {
    let mut n = patterned(json!({}));
    n.appearance.effects.clear();
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.effects.push(transform(params));
    }
    n
}

/// The paths under `n` that a stroke paints.
fn stroked_leaves(n: &Node) -> Vec<&Node> {
    leaves(n).into_iter().filter(|p| p.appearance.stroke().is_some()).collect()
}

/// The paths under `n` that a pattern fills.
fn pattern_leaves(n: &Node) -> Vec<&Node> {
    leaves(n).into_iter().filter(|p| matches!(p.appearance.fill_paint(), Paint::Pattern { .. })).collect()
}

#[test]
fn a_strokes_own_transform_scales_its_weight_and_dashes_with_scale_strokes_and_effects() {
    let n = stroke_with_effect(json!({"scaleH": 200, "scaleV": 200, "strokes": true}));
    assert!(has_transform_options(&n));
    let art = reshape(None, &n, None).unwrap();
    let paths = stroked_leaves(&art);
    assert_eq!(paths.len(), 1);
    let (w, dash) = stroke_of(paths[0]);
    assert!(close(w, 4.0), "{w}");
    assert_eq!(dash, vec![8.0, 4.0]);
    assert!(close(paths[0].geometric_bounds().unwrap().width(), 200.0));
    // The fill stays on the path as it was, below the stroke.
    let all = leaves(&art);
    assert_eq!(all.len(), 2);
    assert!(all[0].appearance.stroke().is_none());
    assert_eq!(all[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0));
    // Off, the stroke keeps its weight and dashes: the effect stays geometry alone.
    let plain = stroke_with_effect(json!({"scaleH": 200, "scaleV": 200, "strokes": false}));
    assert!(!has_transform_art(&plain));
}

#[test]
fn each_copy_of_a_strokes_own_transform_scales_its_weight_once_more() {
    let n = stroke_with_effect(json!({"scaleH": 200, "scaleV": 200, "copies": 2, "strokes": true}));
    let art = reshape(None, &n, None).unwrap();
    let widths: Vec<f64> = stroked_leaves(&art).iter().map(|p| stroke_of(p).0).collect();
    assert_eq!(widths, vec![8.0, 4.0, 2.0], "the original on top");
}

#[test]
fn a_fills_own_transform_with_scale_strokes_and_effects_leaves_its_later_effects() {
    let mut n = stroke_with_effect(json!({}));
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.effects.push(transform(json!({"scaleH": 300, "scaleV": 300, "strokes": true})));
        f.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5.0}), visible: true });
    }
    let art = reshape(None, &n, None).unwrap();
    let fill = leaves(&art).into_iter().find(|p| p.appearance.stroke().is_none()).unwrap();
    let AppearanceItem::Fill(f) = &fill.appearance.items[0] else { panic!("not a fill") };
    // The Offset Path applies to the transformed fill's path at its own 5 pt.
    assert!(f.effects.is_empty(), "{:?}", f.effects);
    let w = fill.geometric_bounds().unwrap().width();
    assert!(close(w, 310.0), "{w}");
}

#[test]
fn a_later_transform_on_a_stroke_turns_its_copies_about_their_combined_center() {
    for later in [json!({"rotate": 90}), json!({"rotate": 90, "strokes": true})] {
        let mut n = stroke_with_effect(json!({"moveH": 200, "copies": 1, "strokes": true}));
        if let Some(s) = n.appearance.stroke_mut() {
            s.effects.push(transform(later.clone()));
        }
        let art = reshape(None, &n, None).unwrap();
        let paths = stroked_leaves(&art);
        assert_eq!(paths.len(), 2, "{later}");
        // The copies span 0 to 300 by 0 to 100 before the turn; about the center (150, 50) both
        // go to x 100 to 200, one above the other.
        let boxes: Vec<Rect> = paths.iter().map(|p| p.geometric_bounds().unwrap()).collect();
        for b in &boxes {
            assert!(close(b.x0, 100.0) && close(b.x1, 200.0), "{later}: {boxes:?}");
        }
        let top = boxes.iter().map(|b| b.y0).fold(f64::INFINITY, f64::min);
        let bottom = boxes.iter().map(|b| b.y1).fold(f64::NEG_INFINITY, f64::max);
        assert!(close(top, -100.0) && close(bottom, 200.0), "{later}: {boxes:?}");
        for p in &paths {
            assert!(p.appearance.stroke().unwrap().effects.is_empty(), "{later}");
        }
    }
}

#[test]
fn a_fills_own_transform_moves_each_copys_pattern_with_transform_patterns() {
    let n = fill_with_effect(json!({"moveH": 30, "copies": 2, "patterns": true}));
    assert!(has_transform_options(&n));
    let art = reshape(None, &n, None).unwrap();
    let xs: Vec<f64> = pattern_leaves(&art).iter().map(|p| pattern_xf(p).as_coeffs()[4]).collect();
    assert_eq!(xs, vec![60.0, 30.0, 0.0], "the original on top");
    // Off, the pattern stays put.
    assert!(!has_transform_art(&fill_with_effect(json!({"moveH": 30, "copies": 2}))));
}

#[test]
fn a_strokes_own_transform_with_transform_objects_off_keeps_its_geometry() {
    let n = stroke_with_effect(json!({"scaleH": 50, "scaleV": 50, "moveH": 40, "copies": 3, "objects": false, "strokes": true}));
    let art = reshape(None, &n, None).unwrap();
    let paths = stroked_leaves(&art);
    assert_eq!(paths.len(), 1, "no copies");
    assert_eq!(paths[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(close(stroke_of(paths[0]).0, 1.0));
    let n = fill_with_effect(json!({"rotate": 45, "objects": false, "patterns": true}));
    let art = reshape(None, &n, None).unwrap();
    let paths = pattern_leaves(&art);
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0));
    assert_ne!(pattern_xf(paths[0]), Affine::IDENTITY);
}

#[test]
fn a_strokes_own_transform_draws_bakes_expands_and_measures_alike() {
    let n = stroke_with_effect(json!({"scaleH": 200, "scaleV": 200, "copies": 1, "strokes": true}));
    let drawn = reshape(None, &n, None).unwrap();
    let widths = |art: &Node| stroked_leaves(art).iter().map(|p| stroke_of(p).0).collect::<Vec<f64>>();
    assert_eq!(widths(&drawn), vec![4.0, 2.0], "the original on top");
    // Expand Appearance.
    assert_eq!(widths(&expand_outlined(None, &n, None).unwrap()), widths(&drawn));
    // Export.
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    d.raise_next_id(10_000);
    d.insert(Some(layer), 0, n.clone()).unwrap();
    let baked = bake_document(&d).unwrap();
    assert_eq!(widths(baked.node(NodeId(10)).unwrap()), widths(&drawn));
    // Use Preview Bounds: the copy's 4 pt stroke (on -50..150) reaches 2 pt past it.
    let symbols = d.symbol_boxes();
    let b = crate::preview::visual_bounds(&symbols, &n).unwrap();
    assert!(close(b.width(), 204.0), "{b:?}");
    assert_eq!(Some(b), drawn.visual_bounds_with(&symbols));
}

/// Use Preview Bounds leaves out the removed lobe of a butt-capped quarter arc, including in
/// groups, clipping paths and symbol instances, and after a stroke's own geometry effect.
/// A group's own stroke and a lobe introduced by scaling an instance or squeezing an envelope
/// are measured after trimming.
/// The swept box remains the measurement with trimming off.
#[test]
fn preview_bounds_follow_trimmed_strokes_through_groups_and_symbols() {
    use std::sync::Arc;

    use craft_geom::{BezPath, PathData, Point};
    use vectorcraft_doc::live::EnvelopeKind;
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    use vectorcraft_doc::{LineCap, Symbol};

    use crate::preview::{bounds_in, drawn_art, draws_geometry, visual_bounds};
    use crate::stroke::with_trim_inner_lobes;

    let mut path = BezPath::new();
    path.move_to((30.0, 0.0));
    let arc = kurbo::Arc::new(Point::ZERO, (30.0, 30.0), 0.0, std::f64::consts::FRAC_PI_2, 0.0);
    arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
    ap.stroke_mut().unwrap().cap = LineCap::Butt;
    let n = Arc::new(Node::path(NodeId(1), PathData::from_bezpath(&path), ap));
    let group = Node::group(NodeId(2), vec![n.clone()]);
    let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Arc".into(), xf: Affine::IDENTITY });
    let clip = Node::new(NodeId(4), NodeKind::Group { children: vec![n.clone()], clip: true });
    let member = Node::path(NodeId(5), PathData::from_bezpath(&path), Appearance::default());
    let mut painted_group = Node::group(NodeId(6), vec![Arc::new(member)]);
    painted_group.appearance = n.appearance.clone();
    let mut broad_arc = (*n).clone();
    broad_arc.transform(Affine::scale(4.0), false);
    let scaled_instance = Node::new(NodeId(7), NodeKind::SymbolInstance { symbol: "Broad Arc".into(), xf: Affine::scale(0.25) });
    let mut override_art = painted_group.clone();
    override_art.appearance.stroke_mut().unwrap().paint = Paint::None;
    let mut painted_instance = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Arc Group".into(), xf: Affine::IDENTITY });
    painted_instance.extras_mut().symbol_overrides.push(SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() });
    let mut effected = (*n).clone();
    effected.appearance.stroke_mut().unwrap().effects.push(transform(json!({"moveH": 60.0})));
    let mut d = Document::new(600.0, 600.0);
    d.symbols.push(Symbol { name: "Arc".into(), art: n.clone(), dynamic: false });
    let broad_arc = Arc::new(broad_arc);
    d.symbols.push(Symbol { name: "Broad Arc".into(), art: broad_arc.clone(), dynamic: false });
    d.symbols.push(Symbol { name: "Arc Group".into(), art: Arc::new(override_art), dynamic: true });
    let arc_box = n.geometric_bounds().unwrap();
    let envelope = Node::new(
        NodeId(9),
        NodeKind::Envelope {
            content: vec![broad_arc.clone()],
            kind: Box::new(EnvelopeKind::Mesh {
                rows: 1,
                cols: 1,
                points: vec![
                    Point::new(arc_box.x0, arc_box.y0),
                    Point::new(arc_box.x1, arc_box.y0),
                    Point::new(arc_box.x0, arc_box.y1),
                    Point::new(arc_box.x1, arc_box.y1),
                ],
                handles: vec![],
            }),
            fidelity: 0.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        },
    );
    let symbols = d.symbol_boxes();
    let (expanded_envelope, envelope_swept) = with_trim_inner_lobes(false, || {
        assert!(!draws_geometry(&symbols, &envelope));
        let expanded = crate::expanded_live_group(Some(&d), &envelope);
        let swept = visual_bounds(&symbols, &expanded).unwrap();
        (expanded, swept)
    });
    let moved = Affine::translate((20.0, 10.0));
    let (swept, moved_swept, effected_swept) = with_trim_inner_lobes(false, || {
        for node in [n.as_ref(), &group, &instance, &clip, &painted_group, &scaled_instance, &painted_instance] {
            assert_eq!(visual_bounds(&symbols, node), node.visual_bounds_with(&symbols));
            assert_eq!(bounds_in(&symbols, node, moved), node.bounds_in(&symbols, moved, true));
        }
        (n.visual_bounds_with(&symbols).unwrap(), n.bounds_in(&symbols, moved, true).unwrap(), visual_bounds(&symbols, &effected).unwrap())
    });
    with_trim_inner_lobes(true, || {
        let trimmed = visual_bounds(&symbols, &n).unwrap();
        let moved_trimmed = bounds_in(&symbols, &n, moved).unwrap();
        assert!(trimmed.x0 > swept.x0 && trimmed.y0 > swept.y0);
        assert!(moved_trimmed.x0 > moved_swept.x0 && moved_trimmed.y0 > moved_swept.y0);
        assert!(!draws_geometry(&symbols, &broad_arc));
        assert!(draws_geometry(&symbols, &envelope));
        let envelope_trimmed = visual_bounds(&symbols, &envelope).unwrap();
        assert_eq!(Some(envelope_trimmed), visual_bounds(&symbols, &expanded_envelope));
        assert!(envelope_trimmed.x0 > envelope_swept.x0 && envelope_trimmed.y0 > envelope_swept.y0);
        for node in [&group, &instance] {
            assert_eq!(visual_bounds(&symbols, node), Some(trimmed));
            assert_eq!(bounds_in(&symbols, node, moved), Some(moved_trimmed));
        }
        for node in [&painted_group, &scaled_instance] {
            assert!(draws_geometry(&symbols, node));
            let swept = node.visual_bounds_with(&symbols).unwrap();
            let trimmed = visual_bounds(&symbols, node).unwrap();
            assert!(trimmed.x0 > swept.x0 && trimmed.y0 > swept.y0, "{trimmed:?} vs {swept:?}");
        }
        assert!(draws_geometry(&symbols, &painted_instance));
        assert_eq!(visual_bounds(&symbols, &painted_instance), visual_bounds(&symbols, &painted_group));
        assert!(visual_bounds(&symbols, &clip).unwrap().x0 > clip.visual_bounds_with(&symbols).unwrap().x0);
        let effected_trimmed = visual_bounds(&symbols, &effected).unwrap();
        assert!(effected_trimmed.x0 > effected_swept.x0 && effected_trimmed.x0 > trimmed.x0);
        assert!(drawn_art(&symbols, &n).is_none());
    });
}

/// The scale and the stroke width in each place that `transforms` put the image of a Rasterize in, by
/// scale: the image of a 100 pt square with a 10 pt stroke and its left side at `x`.
fn placed_strokes(x: f64, transforms: impl IntoIterator<Item = Value>) -> Vec<[f64; 2]> {
    let square = shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0));
    let mut n = Node::path(NodeId(7), square, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0));
    n.appearance.effects = vec![Effect { id: crate::RASTERIZE.into(), params: json!({}), visible: true }];
    n.appearance.effects.extend(transforms.into_iter().map(transform));
    let d = Document::new(200.0, 200.0);
    let art = crate::preview::drawn_art(&d.symbol_boxes(), &n).expect("the smaller images are measured as art");
    let mut places: Vec<[f64; 2]> = leaves(&art).iter().map(|c| [c.geometric_bounds().unwrap().width() / 100.0, stroke_of(c).0]).collect();
    places.sort_by(|a, b| a[0].total_cmp(&b[0]));
    places
}

/// Asserts that `places` ([`placed_strokes`]) are `want`.
fn assert_places(places: &[[f64; 2]], want: &[[f64; 2]]) {
    assert_eq!(places.len(), want.len(), "{places:?}");
    for (place, want) in places.iter().zip(want) {
        assert!((place[0] - want[0]).abs() < 1e-6 && (place[1] - want[1]).abs() < 1e-6, "{places:?}");
    }
}

/// Transform effects after a Rasterize place its image four times, and only the first of them scales
/// strokes. Each place enlarges the 10 pt stroke by what that effect does to it there, at most by the
/// scale of the place, and a place that is smaller narrows it.
#[test]
fn each_place_of_an_image_has_the_stroke_its_own_transforms_make() {
    let places = placed_strokes(
        0.0,
        [
            json!({"scaleH": 200, "scaleV": 200, "copies": 1, "strokes": true}),
            json!({"scaleH": 300, "scaleV": 300, "copies": 1}),
            json!({"scaleH": 75, "scaleV": 75}),
        ],
    );
    assert_places(&places, &[[0.75, 7.5], [1.5, 15.0], [2.25, 10.0], [4.5, 20.0]]);
}

/// The second Transform effect makes one of its three copies, because the next one lies too far from
/// the origin. Every enlarged place then has the most that the effects enlarge a stroke in any place,
/// twice its width, and a place that is smaller narrows it.
#[test]
fn places_of_an_image_whose_copies_stop_early_share_the_widest_stroke() {
    let places = placed_strokes(
        crate::distort::MAX_REACH - 3550.0,
        [
            json!({"scaleH": 300, "scaleV": 300}),
            json!({"moveH": 2000, "copies": 3}),
            json!({"scaleH": 200, "scaleV": 200, "copies": 1, "strokes": true}),
            json!({"scaleH": 10, "scaleV": 10, "copies": 1}),
        ],
    );
    assert_places(&places, &[[0.3, 3.0], [0.3, 3.0], [0.6, 6.0], [0.6, 6.0], [3.0, 20.0], [3.0, 20.0], [6.0, 20.0], [6.0, 20.0]]);
}

/// Three strokes, each with three max-detail Roughens (#3578: nearly one effect budget on their
/// own) before its own Transform effect: their paths keep to one effect budget together, not one
/// each.
#[test]
fn strokes_with_their_own_transform_keep_to_one_effect_budget() {
    use crate::geometry::Budget;
    let rough = Effect { id: "distort.roughen".into(), params: json!({"size": 10000, "relative": false, "detail": 100}), visible: true };
    let mut n = Node::path(
        NodeId(11),
        shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, 1000.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0),
    );
    let Some(AppearanceItem::Stroke(s)) = n.appearance.items.iter().find(|i| matches!(i, AppearanceItem::Stroke(_))).cloned() else {
        panic!("no stroke")
    };
    n.appearance.items.retain(|i| !matches!(i, AppearanceItem::Stroke(_)));
    for _ in 0..3 {
        let mut s = s.clone();
        s.effects = vec![rough.clone(); 3];
        s.effects.push(transform(json!({"scaleH": 50, "scaleV": 50, "strokes": true})));
        n.appearance.items.push(AppearanceItem::Stroke(s));
    }
    let art = reshape(None, &n, None).unwrap();
    let paths = stroked_leaves(&art);
    assert_eq!(paths.len(), 3);
    let cost =
        paths.iter().filter_map(|p| crate::reshape::leaf_geometry(p)).fold(Budget { anchors: 0, lines: 0 }, |c, (g, _)| c.plus(Budget::of(&g)));
    assert!(Budget::EFFECTS.fits(cost) && cost.lines > crate::MAX_EFFECT_LINES / 2, "{cost:?}");
}

/// A path of 600,000 anchors with a fill below a stroke whose own Transform effect makes five
/// copies: the fill's path counts toward the effect budget, so the stroke's copies stop where the
/// whole art would pass it.
#[test]
fn a_fill_below_a_strokes_own_transform_counts_toward_the_effect_budget() {
    use crate::geometry::Budget;
    use craft_geom::{PathData, Point, SubPath};
    let points: Vec<Point> = (0..600_000).map(|i| Point::new(f64::from(i) * 1.0e-4, f64::from(i % 2))).collect();
    let gray = Paint::solid(Color::rgb(0.5, 0.5, 0.5));
    let mut n = Node::path(NodeId(12), PathData::single(SubPath::polyline(&points, false)), Appearance::basic(gray, Paint::solid(Color::BLACK), 1.0));
    if let Some(s) = n.appearance.stroke_mut() {
        s.effects.push(transform(json!({"moveH": 100, "copies": 5, "strokes": true})));
    }
    let art = reshape(None, &n, None).unwrap();
    let cost = leaves(&art)
        .iter()
        .filter_map(|p| crate::reshape::leaf_geometry(p))
        .fold(Budget { anchors: 0, lines: 0 }, |c, (g, _)| c.plus(Budget::of(&g)));
    assert_eq!(stroked_leaves(&art).len(), 2, "{cost:?}");
    assert!(Budget::EFFECTS.fits(cost), "{cost:?}");
}

/// A path of 600,000 anchors with a stroke whose own Transform effect makes two copies, below a
/// fill: the stroke's copies leave room for the fill painted after them.
#[test]
fn a_strokes_own_transform_leaves_room_for_a_fill_above_it() {
    use crate::geometry::Budget;
    use craft_geom::{PathData, Point, SubPath};
    let points: Vec<Point> = (0..600_000).map(|i| Point::new(f64::from(i) * 1.0e-4, f64::from(i % 2))).collect();
    let gray = Paint::solid(Color::rgb(0.5, 0.5, 0.5));
    let mut n = Node::path(NodeId(13), PathData::single(SubPath::polyline(&points, false)), Appearance::basic(gray, Paint::solid(Color::BLACK), 1.0));
    if let Some(s) = n.appearance.stroke_mut() {
        s.effects.push(transform(json!({"moveH": 100, "copies": 2, "strokes": true})));
    }
    n.appearance.items.reverse();
    assert!(matches!(n.appearance.items.first(), Some(AppearanceItem::Stroke(_))));
    let art = reshape(None, &n, None).unwrap();
    let cost = leaves(&art)
        .iter()
        .filter_map(|p| crate::reshape::leaf_geometry(p))
        .fold(Budget { anchors: 0, lines: 0 }, |c, (g, _)| c.plus(Budget::of(&g)));
    assert_eq!(stroked_leaves(&art).len(), 2, "{cost:?}");
    assert!(Budget::EFFECTS.fits(cost), "{cost:?}");
}

/// A 100 pt square at the origin painted with `fill` and a 1 pt white stroke, with the Transform
/// effect `params`.
fn filled_and_stroked(fill: Paint, params: Value) -> Node {
    let mut n = Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill, Paint::solid(Color::WHITE), 1.0));
    n.appearance.effects.push(transform(params));
    n
}

#[test]
fn copies_with_a_fill_and_a_stroke_are_drawn_one_below_another() {
    // Black fill, white stroke, each copy scaled and turned (#5920, #6316): each copy is an object
    // of its own below the one before, so the fills above cover the strokes of the copies below.
    let params = json!({"scaleH": 97, "scaleV": 97, "rotate": 10, "copies": 25});
    let n = filled_and_stroked(Paint::solid(Color::BLACK), params.clone());
    assert!(has_transform_art(&n));
    let art = reshape(None, &n, None).unwrap();
    let paths = leaves(&art);
    assert_eq!(paths.len(), 26, "the original and 25 copies");
    for p in &paths {
        assert!(matches!(p.kind, NodeKind::Path { .. }), "one shape each, not one path of every copy");
        assert!(!p.appearance.fill_paint().is_none() && p.appearance.stroke().is_some());
    }
    // The smallest copy is at the bottom, the original on top.
    assert_eq!(paths[25].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0));
    let bottom = paths[0].geometric_bounds().unwrap();
    assert!(bottom.width() < 100.0 && bottom.height() < 100.0, "{bottom:?}");
    // Drawn as Expand Appearance makes it.
    assert_eq!(leaves(&expand_outlined(None, &n, None).unwrap()).len(), 26);

    // One opaque stroke, or one nonzero fill, paints the copies alike as one path: no art.
    assert!(!has_transform_art(&filled_and_stroked(Paint::None, params.clone())));
    let mut fill_only = filled_and_stroked(Paint::solid(Color::BLACK), params.clone());
    fill_only.appearance.items.retain(AppearanceItem::is_fill);
    assert!(!has_transform_art(&fill_only));
    // A partly transparent fill paints where copies overlap twice.
    if let Some(AppearanceItem::Fill(f)) = fill_only.appearance.items.first_mut() {
        f.opacity = 0.5;
    }
    assert!(has_transform_art(&fill_only));
    // No copies: nothing to stack.
    assert!(!has_transform_art(&filled_and_stroked(Paint::solid(Color::BLACK), json!({"rotate": 10}))));
}

#[test]
fn copies_of_a_line_with_an_arrowhead_each_have_it() {
    // An open path with one opaque stroke, copied three times.
    let line = |arrow: Option<Arrowhead>, closed| {
        let corners = [Point::ZERO, Point::new(100.0, 0.0), Point::new(100.0, 5.0)];
        let path = PathData::single(SubPath::polyline(&corners, closed));
        let mut n = Node::path(NodeId(9), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
        n.appearance.stroke_mut().unwrap().end_arrow = arrow;
        n.appearance.effects.push(transform(json!({"moveV": 40, "copies": 3})));
        n
    };
    let n = line(Some(Arrowhead::Triangle), false);
    let art = reshape(None, &n, None).expect("each copy an object");
    let copies = leaves(&art);
    let tops: Vec<f64> = copies.iter().map(|c| c.geometric_bounds().unwrap().y0).collect();
    assert_eq!(tops, [120.0, 80.0, 40.0, 0.0], "the original on top");
    for c in &copies {
        let path = c.path_data().unwrap().to_bezpath();
        assert_eq!(stroke_pieces(&path, c.appearance.stroke().unwrap()).heads.len(), 1, "an arrowhead on each");
    }
    // A group's copies of its only member are made the same way.
    let mut member = n.clone();
    let effects = std::mem::take(&mut member.appearance.effects);
    let mut g = Node::group(NodeId(10), vec![std::sync::Arc::new(member)]);
    g.appearance.effects = effects;
    assert_eq!(leaves(&crate::evaluate_container(None, &g).unwrap()).len(), 4);

    // Without arrowheads, or with no end to put one on, one path paints the copies alike.
    assert!(!has_transform_art(&line(None, false)));
    assert!(!has_transform_art(&line(Some(Arrowhead::Triangle), true)));
    // The start arrowhead goes on the first subpath, which is closed here.
    let mut mixed = line(None, true);
    let NodeKind::Path { path, .. } = &mut mixed.kind else { panic!("a path") };
    path.subpaths.push(SubPath::polyline(&[Point::new(0.0, 20.0), Point::new(100.0, 20.0)], false));
    mixed.appearance.stroke_mut().unwrap().start_arrow = Some(Arrowhead::Triangle);
    assert!(!has_transform_art(&mixed));
    let mut brushed = n;
    brushed.appearance.stroke_mut().unwrap().brush = Some("Charcoal".into());
    assert!(!has_transform_art(&brushed), "brush art has no arrowheads");
}

/// An open line of 100 pt with an arrowhead at its end, whose stroke has the effects `fx`.
fn arrow_with_own_effects(closed: bool, fx: Vec<Effect>) -> Node {
    let corners = [Point::ZERO, Point::new(100.0, 0.0), Point::new(100.0, 5.0)];
    let path = PathData::single(SubPath::polyline(&corners, closed));
    let mut n = Node::path(NodeId(9), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
    let s = n.appearance.stroke_mut().unwrap();
    s.end_arrow = Some(Arrowhead::Triangle);
    s.effects = fx;
    n
}

/// How many arrowheads each path and compound path in `art` has.
fn heads_of(art: &Node) -> Vec<usize> {
    let line = |c: &Node| crate::reshape::leaf_geometry(c).unwrap().0.to_bezpath();
    let heads = |c: &Node| c.appearance.stroke().map(|s| stroke_pieces(&line(c), s).heads.len());
    leaves(art).into_iter().filter_map(heads).collect()
}

/// The copies that a stroke's own Transform effect makes each have the stroke's arrowheads, copies of
/// copies too. Where no copy takes one, they stay one path.
#[test]
fn copies_of_one_stroke_with_an_arrowhead_each_have_it() {
    let copying = |down: f64, copies: u32| transform(json!({"moveV": down, "copies": copies}));
    let offset = || Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true };
    let n = arrow_with_own_effects(false, vec![copying(40.0, 3)]);
    assert_eq!(heads_of(&reshape(None, &n, None).expect("each copy an object")), [1, 1, 1, 1]);
    assert_eq!(heads_of(&expand_outlined(None, &n, None).expect("each copy an object")), [1, 1, 1, 1]);
    let twice = arrow_with_own_effects(false, vec![copying(40.0, 1), copying(200.0, 1)]);
    assert_eq!(heads_of(&reshape(None, &twice, None).expect("each copy an object")), [1, 1, 1, 1]);
    let outline_zero = Effect { id: "path.outlineStroke".into(), params: json!({"width": 0}), visible: true };
    let n = arrow_with_own_effects(false, vec![outline_zero, copying(40.0, 3)]);
    assert_eq!(heads_of(&reshape(None, &n, None).expect("each copy an object")), [1, 1, 1, 1]);

    assert!(!has_transform_art(&arrow_with_own_effects(false, vec![copying(40.0, 0)])), "no copies");
    assert!(!has_transform_art(&arrow_with_own_effects(true, vec![copying(40.0, 3)])), "a closed path has no end");
    let outline = Effect { id: "path.outlineStroke".into(), params: json!({}), visible: true };
    assert!(!has_transform_art(&arrow_with_own_effects(false, vec![outline, copying(40.0, 3)])), "a stroke's outline has no end");
    assert!(!has_transform_art(&arrow_with_own_effects(false, vec![copying(40.0, 3), offset()])), "one outline of all the copies");
    assert!(!has_transform_art(&arrow_with_own_effects(false, vec![offset(), copying(40.0, 3)])), "an offset band has no end");
    let offset_zero = Effect { id: "path.offsetPath".into(), params: json!({"offset": 0}), visible: true };
    let n = arrow_with_own_effects(false, vec![offset_zero, copying(40.0, 3)]);
    assert_eq!(heads_of(&reshape(None, &n, None).expect("each copy an object")), [1, 1, 1, 1]);
    for id in ["stylize.scribble", "convertToShape.ellipse", crate::addons::path::CLOSE] {
        let closing = Effect { id: id.into(), params: json!({}), visible: true };
        assert!(!has_transform_art(&arrow_with_own_effects(false, vec![closing, copying(40.0, 3)])), "{id} leaves no end");
    }
}

/// Where an effect cuts a closed path open, each copy has the stroke's arrowhead: with both effects on the
/// stroke, both on the object, and the object's cut under the stroke's copies.
#[test]
fn copies_of_a_closed_path_that_an_effect_opens_each_have_the_arrowhead() {
    let split = || Effect { id: crate::addons::path::SPLIT.into(), params: json!({}), visible: true };
    let copying = || transform(json!({"moveV": 40, "copies": 3}));
    for (of_object, of_stroke) in [(vec![], vec![split(), copying()]), (vec![split(), copying()], vec![]), (vec![split()], vec![copying()])] {
        let mut n = arrow_with_own_effects(true, of_stroke);
        n.appearance.effects = of_object;
        assert_eq!(heads_of(&reshape(None, &n, None).expect("each copy an object")), [1, 1, 1, 1], "{:?}", n.appearance.effects);
    }
    // Dashes to Geometry opens the path too, unless its pattern has no length.
    let dashes = |params| Effect { id: crate::addons::path::DASHES.into(), params, visible: true };
    assert!(has_transform_art(&arrow_with_own_effects(true, vec![dashes(json!({})), copying()])));
    let none = dashes(json!({"dash1": 0, "gap1": 0}));
    assert!(!has_transform_art(&arrow_with_own_effects(true, vec![none.clone(), copying()])));
    assert!(has_transform_art(&arrow_with_own_effects(true, vec![split(), none, copying()])));
    // Cut after they are made, the copies are one path.
    let mut n = arrow_with_own_effects(true, vec![]);
    n.appearance.effects = vec![copying(), split()];
    assert!(!has_transform_art(&n));
    assert!(crate::makes_separate_copies(&[split(), copying()], &n));
    assert!(!crate::makes_separate_copies(&[copying(), split()], &n));
    // The path has corners only, so a cut at its smooth anchors leaves it closed until an effect rounds it.
    let split_at = |anchors: &str| Effect { params: json!({"anchors": anchors}), ..split() };
    let smooth = Effect { id: crate::addons::path::SMOOTH.into(), params: json!({}), visible: true };
    for (before, opens) in [(vec![split_at("corner")], true), (vec![split_at("smooth")], false), (vec![smooth, split_at("smooth")], true)] {
        let effects = [before, vec![copying()]].concat();
        assert_eq!(has_transform_art(&arrow_with_own_effects(true, effects.clone())), opens, "{effects:?} on the stroke");
        assert_eq!(crate::makes_separate_copies(&effects, &n), opens, "{effects:?} on the object");
    }
    // The cut is looked for without taking from the limit on copies, which has room here for none.
    let n = arrow_with_own_effects(true, vec![copying(), split_at("corner"), copying()]);
    let found = vectorcraft_doc::live::with_placement_work_limiting_copies(&mut 1, || (has_transform_art(&n), 0));
    assert_eq!(found, Some((true, 0)));
    // Outline Stroke outlines the stroke it is on. Only round joins have smooth anchors to cut at, and only on
    // the outer contour of the outline: the inner one stays closed. An end arrowhead goes on the last contour
    // and a start arrowhead on the first, so the stroke has both.
    let outline = Effect { id: "path.outlineStroke".into(), params: json!({}), visible: true };
    for (join, opens) in [(LineJoin::Round, true), (LineJoin::Miter, false)] {
        let mut n = arrow_with_own_effects(true, vec![outline.clone(), split_at("smooth"), copying()]);
        let s = n.appearance.stroke_mut().unwrap();
        (s.join, s.start_arrow) = (join, Some(Arrowhead::Triangle));
        n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 4.0)));
        assert_eq!(has_transform_art(&n), opens, "{join:?} under a stroke with miter joins");
    }
}

/// An effect makes no copies of a path without anchors, also where it changes the paint of each copy.
#[test]
fn a_path_without_anchors_has_no_separate_copies() {
    let scaled = [transform(json!({"moveH": 25, "copies": 2, "strokes": true}))];
    let square = PathData::single(SubPath::polyline(&[Point::ZERO, Point::new(10.0, 0.0), Point::new(10.0, 10.0)], true));
    for (path, separate) in [(square, true), (PathData::default(), false)] {
        let n = Node::path(NodeId(9), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
        assert_eq!(crate::makes_separate_copies(&scaled, &n), separate, "{:?}", n.path_data());
    }
}

/// The raster effects of a stroke whose copies are objects only for their arrowheads paint once around all
/// the copies, as around the one path of a stroke without arrowheads, and a Rasterize image keeps the
/// stroke's blend mode.
#[test]
fn raster_effects_paint_once_around_copies_with_arrowheads() {
    let copying = || transform(json!({"moveV": 40, "copies": 2}));
    let rasterize = || Effect { id: crate::RASTERIZE.into(), params: json!({"background": "white"}), visible: true };
    for fx in [vec![rasterize(), copying()], vec![copying(), rasterize()]] {
        let mut n = arrow_with_own_effects(false, fx);
        n.appearance.stroke_mut().unwrap().blend = vectorcraft_color::BlendMode::Multiply;
        let art = reshape(None, &n, None).expect("each copy an object");
        assert_eq!(heads_of(&art), [1, 1, 1]);
        let mut around = vec![];
        art.walk(&mut |p| {
            let own = p.appearance.stroke().map_or(0, |s| s.effects.len());
            if own + p.appearance.effects.len() > 0 {
                around.push((own, p.appearance.effects.len(), p.blend));
            }
        });
        assert_eq!(around, [(0, 1, vectorcraft_color::BlendMode::Multiply)]);
    }

    // A raster effect between two Transform effects does not join the second one's copies.
    let roughen = Effect { id: "distort.roughen".into(), params: json!({"size": 1, "detail": 5}), visible: true };
    let four = |fx: Vec<Effect>| heads_of(&reshape(None, &arrow_with_own_effects(false, fx), None).expect("each copy an object"));
    let once = |down: f64| transform(json!({"moveV": down, "copies": 1}));
    assert_eq!(four(vec![once(40.0), rasterize(), once(200.0), roughen]), [1, 1, 1, 1]);
    // Neither does a shadow that the first one's copies carry.
    let shadow = || Effect { id: "stylize.dropShadow".into(), params: json!({"x": 10, "y": 0, "blur": 0}), visible: true };
    assert_eq!(four(vec![shadow(), once(40.0), once(200.0)]), [1, 1, 1, 1]);
}

/// The stroke's blend mode goes to the image of the copies alone when a shadow with a mode of its own is
/// beside it, and a blur after copies made with Scale Strokes & Effects stays on each copy.
#[test]
fn raster_effects_of_copies_with_arrowheads_blend_and_blur_as_listed() {
    let multiply = vectorcraft_color::BlendMode::Multiply;
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    let once = |down: f64, strokes: bool| transform(json!({"moveV": down, "copies": 1, "strokes": strokes}));
    let shadow = effect("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "mode": "screen"}));
    let mut n = arrow_with_own_effects(false, vec![once(40.0, false), effect(crate::RASTERIZE, json!({})), shadow]);
    n.appearance.stroke_mut().unwrap().blend = multiply;
    let mut around = vec![];
    reshape(None, &n, None).expect("each copy an object").walk(&mut |p| {
        if !p.appearance.effects.is_empty() {
            around.push((p.appearance.effects.len(), p.blend, crate::raster::pixels_blend(p)));
        }
    });
    assert_eq!(around, [(2, vectorcraft_color::BlendMode::Normal, multiply)]);

    let blur = effect("blur.gaussian", json!({"radius": 4}));
    let n = arrow_with_own_effects(false, vec![once(40.0, false), once(200.0, true), blur]);
    let art = reshape(None, &n, None).expect("each copy an object");
    // The fill of no paint has a path of its own, below the copies of the stroke.
    let blurs: Vec<usize> = stroked_leaves(&art).iter().map(|c| c.appearance.stroke().unwrap().effects.len()).collect();
    assert_eq!(blurs, [1, 1, 1, 1]);
}

/// A shadow lifted with an SVG filter keeps its listed offset in either stacking order, and a filter
/// between copying Transform effects leaves each copy with its own arrowhead.
#[test]
fn svg_filter_between_stroke_effects_preserves_shadow_offset_and_arrowheads() {
    let filter = Effect { id: crate::SVG_FILTER.into(), params: json!({"xml": r#"<filter id="f"><feOffset dx="4"/></filter>"#}), visible: true };
    for order in ["below", "above"] {
        let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 10, "y": 0, "blur": 0}), visible: true };
        let turn = transform(json!({"rotate": 180, "moveV": 300, "copies": 1, "stackOrder": order}));
        let n = arrow_with_own_effects(false, vec![shadow, filter.clone(), turn]);
        let art = reshape(None, &n, None).expect("each copy an object");
        let mut offsets = vec![];
        art.walk(&mut |p| {
            if p.children().is_some() {
                offsets.extend(p.appearance.effects.iter().filter(|e| e.id == "stylize.dropShadow").map(|e| e.params["x"].as_f64()));
            }
        });
        assert_eq!(offsets, [Some(10.0)], "stackOrder {order}");
    }

    let first = transform(json!({"moveV": 40, "copies": 1, "strokes": true}));
    let second = transform(json!({"moveV": 200, "copies": 1}));
    let n = arrow_with_own_effects(false, vec![first, filter, second]);
    let art = reshape(None, &n, None).expect("each copy an object");
    assert_eq!(heads_of(&art), [1, 1, 1, 1]);
}

/// A shadow between two Transform effects goes with the copies of the second, each turned with its copy, also
/// after a hidden effect.
#[test]
fn copies_with_arrowheads_keep_the_shadow_a_later_transform_turns() {
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 10, "y": 0, "blur": 0}), visible: true };
    let turn = transform(json!({"moveV": 300, "rotate": 180, "copies": 1}));
    let hidden = Effect { id: "distort.roughen".into(), params: json!({}), visible: false };
    for between in [vec![shadow.clone()], vec![hidden, shadow]] {
        let copying = transform(json!({"moveV": 40, "copies": 1}));
        let effects = [vec![copying], between, vec![turn.clone()]].concat();
        let art = reshape(None, &arrow_with_own_effects(false, effects), None).expect("each copy an object");
        assert_eq!(heads_of(&art), [1, 1, 1, 1]);
        let across = |c: &Node| c.appearance.stroke()?.effects.iter().find(|e| e.visible)?.params["x"].as_f64();
        let shifts: Vec<i64> = leaves(&art).into_iter().filter_map(across).map(|x| x.round() as i64).collect();
        assert_eq!(
            (shifts.len(), shifts.iter().filter(|x| **x == 10).count(), shifts.iter().filter(|x| **x == -10).count()),
            (4, 2, 2),
            "{shifts:?}"
        );
    }
}

/// A group of two squares side by side, each with a black fill and a white stroke, with the
/// Transform effect `params`.
fn two_squares(params: Value) -> Node {
    let square = |id, x| {
        let a = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 4.0);
        std::sync::Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0)), a))
    };
    let mut g = Node::group(NodeId(20), vec![square(21, 0.0), square(22, 120.0)]);
    g.appearance.effects.push(transform(params));
    g
}

#[test]
fn a_groups_copies_are_whole_groups_below_the_original() {
    let art = crate::evaluate_container(None, &two_squares(json!({"scaleH": 95, "scaleV": 95, "copies": 10}))).unwrap();
    let copies = art.children().unwrap();
    assert_eq!(copies.len(), 11, "the original and 10 copies");
    for c in copies {
        assert_eq!(c.children().map(Vec::len), Some(2), "each copy holds both squares");
    }
    // The smallest copy is at the bottom, the original on top with its members in their order.
    let width = |i: usize| copies[i].geometric_bounds().unwrap().width();
    assert!((0..10).all(|i| width(i) < width(i + 1)), "{:?}", (0..11).map(width).collect::<Vec<_>>());
    assert_eq!(copies[10].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 220.0, 100.0));
    let members = copies[10].children().unwrap();
    assert_eq!(members[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0));
    assert_eq!(members[1].geometric_bounds().unwrap(), Rect::new(120.0, 0.0, 220.0, 100.0));

    // Without copies the members stay members of the art.
    let art = crate::evaluate_container(None, &two_squares(json!({"scaleH": 50, "scaleV": 50}))).unwrap();
    assert_eq!(art.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [NodeId(21), NodeId(22)]);

    // A group's own fill paints the shape of all its copies, so each member keeps its place.
    let mut own_fill = two_squares(json!({}));
    own_fill.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let copies = transform(json!({"moveH": 300, "copies": 2}));
    crate::reshape::reshape_leaves_within(&mut own_fill, &[&copies], crate::geometry::Budget::EFFECTS, None);
    assert_eq!(own_fill.children().map(Vec::len), Some(2), "a stack of copies per member");

    // A guide in the group stays one guide.
    let mut guided = two_squares(json!({}));
    let mut guide = Node::path(NodeId(23), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    if let NodeKind::Path { guide: on, .. } = &mut guide.kind {
        *on = true;
    }
    if let Some(members) = guided.children_mut() {
        members.push(std::sync::Arc::new(guide));
    }
    guided.appearance.effects.clear();
    crate::reshape::reshape_leaves_within(&mut guided, &[&copies], crate::geometry::Budget::EFFECTS, None);
    assert_eq!(guided.children().map(Vec::len), Some(3), "the original and 2 copies");
    let mut guides = 0;
    guided.walk(&mut |n| guides += usize::from(matches!(n.kind, NodeKind::Path { guide: true, .. })));
    assert_eq!(guides, 1);

    // A clipping group's first member stays its clip.
    let mut clipping = two_squares(json!({}));
    if let NodeKind::Group { clip, .. } = &mut clipping.kind {
        *clip = true;
    }
    clipping.appearance.effects.clear();
    crate::reshape::reshape_leaves_within(&mut clipping, &[&copies], crate::geometry::Budget::EFFECTS, None);
    assert_eq!(clipping.children().map(Vec::len), Some(2), "the clip and the clipped member");
}

#[test]
fn a_groups_copies_stop_at_the_node_limit() {
    // Empty groups cost no anchors, so only the count of nodes stops their copies.
    let empties = (0..5_000).map(|i| std::sync::Arc::new(Node::group(NodeId(100 + i), vec![])));
    let mut g = two_squares(json!({}));
    if let Some(members) = g.children_mut() {
        members.extend(empties);
    }
    g.appearance.effects.clear();
    let copies = transform(json!({"moveH": 1, "copies": 1000}));
    crate::reshape::reshape_leaves_within(&mut g, &[&copies], crate::geometry::Budget::EFFECTS, None);
    let mut nodes = 0usize;
    g.walk(&mut |_| nodes += 1);
    assert!(nodes <= crate::distort::MAX_COPY_OBJECTS + 1, "{nodes}");
    assert!(g.children().unwrap().len() < 1001, "the limit stopped the copies");
}

#[test]
fn a_groups_copies_count_the_art_of_opacity_masks() {
    let empties = (0..5_000).map(|i| std::sync::Arc::new(Node::group(NodeId(100 + i), vec![]))).collect();
    let mut g = two_squares(json!({}));
    if let Some(members) = g.children_mut() {
        let mask = vectorcraft_doc::OpacityMask::new(Node::group(NodeId(99), empties), true);
        std::sync::Arc::make_mut(&mut members[0]).extras_mut().mask = Some(Box::new(mask));
    }
    g.appearance.effects.clear();
    let copies = transform(json!({"moveH": 1, "copies": 1000}));
    crate::reshape::reshape_leaves_within(&mut g, &[&copies], crate::geometry::Budget::EFFECTS, None);
    let nodes = g.count_with_masks();
    assert!(nodes <= crate::distort::MAX_COPY_OBJECTS + 1, "{nodes}");
}

/// The anchors `n` draws with every effect inside it evaluated, group by group and member by
/// member as drawing and baking evaluate them. The count stops once it passes `limit`.
fn drawn_anchors(n: &Node, limit: usize) -> usize {
    fn count(n: &Node, limit: usize, total: &mut usize) {
        if *total > limit {
            return;
        }
        if n.children().is_some() && !matches!(n.kind, NodeKind::Compound { .. }) {
            let art = crate::evaluate_container(None, n).unwrap_or_else(|| n.clone());
            art.children().into_iter().flatten().for_each(|c| count(c, limit, total));
            return;
        }
        if let Some(art) = reshape(None, n, None) {
            count(&art, limit, total);
            return;
        }
        let Some((path, _)) = crate::reshape::leaf_geometry(n) else { return };
        let Some(bounds) = path.bounds() else { return };
        let own = crate::apply_geometry(&n.appearance.effects, &path, bounds);
        let items: Vec<usize> = n
            .appearance
            .items
            .iter()
            .filter(|i| crate::has_geometry(i.effects()))
            .filter_map(|i| Some(crate::apply_geometry(i.effects(), &own, own.bounds()?).anchor_count()))
            .collect();
        *total += if items.is_empty() { own.anchor_count() } else { items.iter().sum() };
    }
    let mut total = 0;
    count(n, limit, &mut total);
    total
}

#[test]
fn a_groups_copies_keep_what_the_effects_inside_them_make_to_the_budget() {
    let most = crate::geometry::MAX_EFFECT_ANCHORS;
    let copies = |key: &str| transform(json!({key: 1, "copies": 1000}));

    // Copies of a group whose member group makes copies of its own.
    let inner = two_squares(json!({"moveH": 1, "copies": 1000}));
    let mut outer = Node::group(NodeId(30), vec![std::sync::Arc::new(inner)]);
    outer.appearance.effects.push(copies("moveV"));
    let drawn = drawn_anchors(&outer, 2 * most);
    assert!(drawn <= most, "a group inside: {drawn}");

    // Copies of a group whose member path makes copies of its own.
    let mut own = two_squares(json!({"moveH": 1, "copies": 1000}));
    if let Some(members) = own.children_mut() {
        std::sync::Arc::make_mut(&mut members[0]).appearance.effects.push(copies("moveV"));
    }
    let drawn = drawn_anchors(&own, 2 * most);
    assert!(drawn <= most, "a path's own effect: {drawn}");

    // Copies of a group whose member's fill makes copies of its own.
    let mut item = two_squares(json!({"moveH": 1, "copies": 1000}));
    if let Some(members) = item.children_mut() {
        std::sync::Arc::make_mut(&mut members[0]).appearance.items[0].effects_mut().push(copies("moveV"));
    }
    let drawn = drawn_anchors(&item, 2 * most);
    assert!(drawn <= most, "a fill's own effect: {drawn}");
}

#[test]
fn copies_with_scaled_effects_keep_what_each_one_makes_to_the_budget() {
    // Each copy's Roughen is twice as large as the last's, and the rough edges take more lines.
    let roughen = Effect { id: "distort.roughen".into(), params: json!({"size": 40, "relative": false, "detail": 20}), visible: true };
    let lines = |budget: crate::geometry::Budget| {
        let mut g = two_squares(json!({}));
        if let Some(members) = g.children_mut() {
            let m = std::sync::Arc::make_mut(&mut members[0]);
            m.appearance.items.retain(AppearanceItem::is_fill);
            m.appearance.effects.push(roughen.clone());
            members.truncate(1);
        }
        g.appearance.effects.clear();
        let copies = transform(json!({"scaleH": 200, "scaleV": 200, "copies": 5, "strokes": true}));
        crate::reshape::reshape_leaves_within(&mut g, &[&copies], budget, None);
        let (mut count, mut lines) = (0, 0);
        for leaf in leaves(&g) {
            count += 1;
            let Some((path, _)) = crate::reshape::leaf_geometry(leaf) else { continue };
            let drawn = crate::apply_geometry(&leaf.appearance.effects, &path, path.bounds().unwrap());
            lines += crate::geometry::Budget::of(&drawn).lines;
        }
        (count, lines)
    };
    let (all, most) = lines(crate::geometry::Budget::EFFECTS);
    assert_eq!(all, 6, "the original and 5 copies");
    let cap = most / 2;
    let budget = crate::geometry::Budget { anchors: crate::geometry::MAX_EFFECT_ANCHORS, lines: cap };
    let (count, drawn) = lines(budget);
    assert!(count < all, "the budget stopped the copies");
    assert!(drawn <= cap, "{drawn} > {cap}");
}

#[test]
fn a_groups_copies_are_whole_only_when_nothing_inside_makes_more_art() {
    let copies = transform(json!({"moveH": 300, "copies": 2}));
    let effect = |id: &str| Effect { id: id.into(), params: json!({}), visible: true };
    let roughen = effect("distort.roughen");
    // Two squares under a group with `change` made to the first member.
    let whole = |change: &dyn Fn(&mut Node)| {
        let mut g = two_squares(json!({}));
        if let Some(members) = g.children_mut() {
            change(std::sync::Arc::make_mut(&mut members[0]));
        }
        g.appearance.effects.clear();
        crate::reshape::reshape_leaves_within(&mut g, &[&copies], crate::geometry::Budget::EFFECTS, None);
        g.children().unwrap().len() == 3
    };
    // A group of one square with effect `e`, in place of the member.
    let in_group = |m: &mut Node, e: &Effect| {
        let square = Node::path(NodeId(40), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let mut g = Node::group(NodeId(41), vec![std::sync::Arc::new(square), std::sync::Arc::new(m.clone())]);
        g.appearance.effects.push(e.clone());
        *m = g;
    };
    assert!(whole(&|_| {}));
    // Effects that only change pixels, and effects turned off, are copied with the art.
    assert!(whole(&|m| m.appearance.effects.push(effect("stylize.dropShadow"))));
    assert!(whole(&|m| m.appearance.effects.push(Effect { visible: false, ..roughen.clone() })));
    // Effects that draw nothing are copied with the art as well.
    assert!(
        whole(&|m| {
            m.visible = false;
            m.appearance.effects.push(roughen.clone());
        }),
        "a hidden member's effect"
    );
    assert!(
        whole(&|m| {
            *m.appearance.items[0].paint_mut() = Paint::None;
            m.appearance.items[0].effects_mut().push(roughen.clone());
        }),
        "the effect of a fill that paints nothing"
    );
    assert!(whole(&|m| m.appearance.effects.push(effect("no.such.effect"))), "an unknown effect");
    // Effects that make more art than a copy holds keep each member's copies in its place.
    assert!(!whole(&|m| m.appearance.effects.push(roughen.clone())), "a member's own effect");
    assert!(!whole(&|m| m.appearance.items[0].effects_mut().push(roughen.clone())), "a fill's own effect");
    assert!(!whole(&|m| in_group(m, &roughen)), "a group's own effect");
    assert!(!whole(&|m| in_group(m, &effect("pathfinder.add"))), "a Pathfinder effect");
    assert!(
        !whole(&|m| {
            let mut art = Node::group(NodeId(43), vec![]);
            in_group(&mut art, &roughen);
            m.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        }),
        "an effect in an opacity mask"
    );
}

#[test]
fn copies_above_stacks_each_copy_on_top_of_the_previous() {
    let params = json!({"moveH": 25, "scaleH": 90, "scaleV": 90, "copies": 4, "stackOrder": "above"});
    let n = filled_and_stroked(Paint::solid(Color::BLACK), params.clone());
    assert!(has_transform_art(&n));
    let art = reshape(None, &n, None).unwrap();
    let paths = leaves(&art);
    assert_eq!(paths.len(), 5, "the original and 4 copies");
    // Original sits at the bottom (index 0); each subsequent copy sits above and smaller.
    assert_eq!(paths[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0));
    let widths: Vec<f64> = paths.iter().map(|p| p.geometric_bounds().unwrap().width()).collect();
    assert!((0..4).all(|i| widths[i] > widths[i + 1]), "{widths:?}");
    // Expand Appearance preserves the same order.
    let expanded = expand_outlined(None, &n, None).unwrap();
    let exp_paths = leaves(&expanded);
    assert_eq!(exp_paths.len(), 5);
    assert_eq!(exp_paths[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0));
    let exp_widths: Vec<f64> = exp_paths.iter().map(|p| p.geometric_bounds().unwrap().width()).collect();
    assert_eq!(exp_widths, widths, "expanded copy order matches live copy order");
}

#[test]
fn a_groups_copies_above_are_whole_groups_on_top_of_the_original() {
    let mut g = two_squares(json!({"scaleH": 95, "scaleV": 95, "copies": 5, "stackOrder": "above"}));
    let mut guide = Node::path(NodeId(23), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    if let NodeKind::Path { guide: on, .. } = &mut guide.kind {
        *on = true;
    }
    if let Some(members) = g.children_mut() {
        members.push(std::sync::Arc::new(guide));
    }
    let art = crate::evaluate_container(None, &g).unwrap();
    let copies = art.children().unwrap();
    assert_eq!(copies.len(), 6, "original group + 5 copied groups");
    assert_eq!(copies[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 220.0, 100.0), "original group at bottom");
    let widths: Vec<f64> = copies.iter().map(|c| c.geometric_bounds().unwrap().width()).collect();
    assert!((0..5).all(|i| widths[i] > widths[i + 1]), "{widths:?}");
    let mut guides = 0;
    art.walk(&mut |n| guides += usize::from(matches!(n.kind, NodeKind::Path { guide: true, .. })));
    assert_eq!(guides, 1, "guide is not duplicated");
    for c in &copies[1..] {
        assert_eq!(c.children().map(Vec::len), Some(2), "each copy holds both squares without the guide");
    }
}

/// The copies of a brushed stroke are objects of their own when the Transform effect has a stack order, and
/// contours of one path without it. A hidden effect makes none.
#[test]
fn copies_of_a_brushed_stroke_are_separate_with_a_stack_order_only() {
    let mut n =
        Node::path(NodeId(31), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
    n.appearance.stroke_mut().unwrap().brush = Some("Charcoal".into());
    let ordered = transform(json!({"moveH": 25, "copies": 2, "stackOrder": "above"}));
    let unordered = transform(json!({"moveH": 25, "copies": 2}));
    let hidden = Effect { visible: false, ..ordered.clone() };
    for (effects, separate) in [(vec![ordered], true), (vec![unordered.clone()], false), (vec![unordered, hidden], false)] {
        assert_eq!(crate::makes_separate_copies(&effects, &n), separate, "{effects:?}");
    }
}

#[test]
fn art_brush_stroke_copies_match_expand_for_both_stack_orders() {
    for (order, want_first_x, want_last_x) in [("below", 50.0, 0.0), ("above", 0.0, 50.0)] {
        let mut n = Node::path(
            NodeId(31),
            shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0),
        );
        n.appearance.stroke_mut().unwrap().brush = Some("Charcoal".into());
        n.appearance.effects.push(transform(json!({"moveH": 25, "copies": 2, "stackOrder": order})));
        assert!(has_transform_art(&n), "art brush stroke paints copies apart for {order}");
        let live = reshape(None, &n, None).expect("live copies");
        let expanded = expand_outlined(None, &n, None).expect("expanded copies");
        let xs = |root: &Node| leaves(root).iter().map(|p| p.geometric_bounds().unwrap().x0).collect::<Vec<_>>();
        let live_xs = xs(&live);
        let exp_xs = xs(&expanded);
        assert_eq!(live_xs.len(), 3, "{order}: {live_xs:?}");
        assert_eq!(live_xs, exp_xs, "{order}: live matches expand");
        assert_eq!((live_xs[0], live_xs[2]), (want_first_x, want_last_x), "{order}: {live_xs:?}");
    }
}

#[test]
fn art_brush_row_transform_respects_stack_order_and_leaves_omitted_unsplit() {
    let make = |params: Value| {
        let mut n = Node::path(
            NodeId(32),
            shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0),
        );
        let s = n.appearance.stroke_mut().unwrap();
        s.brush = Some("Charcoal".into());
        s.effects.push(transform(params));
        n
    };
    let omitted = make(json!({"moveH": 10, "copies": 2}));
    assert!(!has_transform_art(&omitted), "omitted stackOrder keeps brushed row unsplit");
    assert!(crate::reshape::item_pieces(None, &omitted).is_none());

    for (order, want_xs) in [("below", vec![20.0, 10.0, 0.0]), ("above", vec![0.0, 10.0, 20.0])] {
        let n = make(json!({"moveH": 10, "copies": 2, "stackOrder": order}));
        assert!(has_transform_art(&n), "explicit stackOrder {order} splits brushed row");
        let art = crate::reshape::item_pieces(None, &n).expect("split row pieces");
        let xs: Vec<f64> = leaves(&art).into_iter().filter(|p| p.appearance.stroke().is_some()).map(|p| p.geometric_bounds().unwrap().x0).collect();
        assert_eq!(xs, want_xs, "{order}: {xs:?}");
    }
}
