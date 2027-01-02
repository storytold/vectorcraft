use craft_geom::{Affine, PathData, Point, Rect, Shape, SubPath, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::Effect;

use super::*;

mod clipfx;
mod envelopefx;
mod envelopeimages;
mod imageoutline;
mod loneanchor;
mod maskart;
mod mirrored;
mod offsetfx;
mod onart;
mod painted;
mod placedfx;
mod rasterfollow;
mod scale;
mod solidcontext;
mod tilework;
mod transformfx;
mod typecombine;
mod typereach;
mod typerows;
mod typestroke;

/// Store an empty file in `d` for each placed document in it without one. A document shows a kept
/// read only when it holds the bytes that read was made from, and these tests keep reads of no bytes.
pub(crate) fn store_empty_files(d: &mut vectorcraft_doc::Document) {
    let mut keys = vec![];
    d.visit_placed(|_, p| keys.push(p.key.clone()));
    for key in keys {
        d.images.entry(key).or_insert_with(empty_file);
    }
}

/// The empty file of [`store_empty_files`], in one buffer: a document prepared for output finds a kept
/// read only when it was made from the very buffer the document holds.
pub(crate) fn empty_file() -> vectorcraft_doc::ImageBlob {
    static EMPTY: std::sync::OnceLock<vectorcraft_doc::ImageBlob> = std::sync::OnceLock::new();
    EMPTY.get_or_init(|| vectorcraft_doc::ImageBlob::new("application/json", vec![])).clone()
}

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// A path with the id `id` and the effects `effects`.
fn listed(effects: &[Effect], id: u64) -> Node {
    let mut n = Node::path(vectorcraft_doc::NodeId(id), square(), vectorcraft_doc::Appearance::default_art());
    n.appearance.effects = effects.to_vec();
    n
}

/// [`crate::rasterize_stage`] of an object with the id `id` and the effects `effects`.
fn stage_of(effects: &[Effect], id: u64) -> Option<Vec<usize>> {
    crate::rasterize_stage(&listed(effects, id))
}

/// [`crate::stage_maps`] of an object with the id `id` and the effects `effects`, whose geometry
/// `geometry` makes.
fn places_of(effects: &[Effect], at: &[usize], geometry: &dyn Fn(&[Effect]) -> (PathData, Carry), id: u64) -> Option<Vec<Affine>> {
    crate::stage_maps(&listed(effects, id), at, geometry)
}

/// Every image under `n`, in document order (its placement's x).
fn image_xs(n: &Node, out: &mut Vec<f64>) {
    if let NodeKind::Image(im) = &n.kind {
        out.push(im.xf.as_coeffs()[4]);
    }
    for c in n.children().into_iter().flatten() {
        image_xs(c, out);
    }
}

/// Every symbol instance under `n`, in document order (its placement's x).
fn instance_xs(n: &Node, out: &mut Vec<f64>) {
    if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
        out.push(xf.as_coeffs()[4]);
    }
    for c in n.children().into_iter().flatten() {
        instance_xs(c, out);
    }
}

fn square() -> PathData {
    shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0))
}

/// The path that the SVG path data `d` draws.
pub(crate) fn svg_path(d: &str) -> PathData {
    PathData::from_bezpath(&craft_geom::BezPath::from_svg(d).unwrap())
}

/// A square with 1000 pt sides and an anchor at every point along them, and above its top side at x = 10 a loop
/// with 0.5 pt sides, which is part of the same outline. The loop winds `against` the square or as it does.
pub(crate) fn square_with_small_loop(against: bool) -> PathData {
    let along = || (0..1000).map(f64::from);
    let sides = along().map(|k| (k, 0.0)).chain(along().map(|k| (1000.0, k)));
    let sides = sides.chain(along().map(|k| (1000.0 - k, 1000.0))).chain(along().map(|k| (0.0, 1000.0 - k)));
    let mut points: Vec<Point> = sides.map(Point::from).collect();
    let mut around = [(10.0, -0.5), (9.5, -0.5), (9.5, 0.0)];
    if !against {
        around.reverse();
    }
    points.splice(11..11, around.into_iter().chain([(10.0, 0.0)]).map(Point::from));
    PathData::single(SubPath::polyline(&points, true))
}

/// A comb of 2000 teeth, 100 pt high and side by side on a strip of 2000 × 20 pt. Each corner of a tooth has a height
/// of its own. The outline does not cross itself.
pub(crate) fn comb_with_teeth_of_many_heights() -> PathData {
    let teeth = (0..=4000).map(|k| (f64::from(k) * 0.5, f64::from(k % 2) * 100.0 + f64::from(k) * 0.01));
    let points: Vec<Point> = teeth.chain([(2000.0, -20.0), (0.0, -20.0)]).map(Point::from).collect();
    PathData::single(SubPath::polyline(&points, true))
}

/// A solid black fill.
pub(crate) fn black_fill() -> vectorcraft_doc::AppearanceItem {
    vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK)))
}

/// The paths of all path objects in `n`.
pub(crate) fn paths_in(n: &vectorcraft_doc::Node) -> Vec<PathData> {
    let mut out = vec![];
    n.walk(&mut |c| {
        if let vectorcraft_doc::NodeKind::Path { path, .. } = &c.kind {
            out.push(path.clone());
        }
    });
    out
}

/// The copies are squares with an anchor in the middle of the top side, or open curves for the effects that do
/// nothing to a closed path with straight sides.
#[test]
fn joining_effects_reshape_two_copies_differently_from_the_same_subpaths_apart() {
    let corners = [(0.0, 0.0), (20.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)];
    let square = |x: f64| SubPath::polyline(&corners.map(|(dx, y)| Point::new(x + dx, y)), true);
    let curve = |x: f64| {
        let mut curve = SubPath::polyline(&[Point::new(x, 40.0), Point::new(x + 40.0, 40.0)], false);
        curve.anchors[0].h_out = Point::new(x, 0.0);
        curve.anchors[1].h_in = Point::new(x + 40.0, 0.0);
        curve
    };
    let cases = [
        ("addon.path.addAnchors", json!({"count": 2})),
        ("addon.path.close", json!({})),
        ("addon.path.dashes", json!({"dash1": 12, "gap1": 6})),
        ("addon.path.extend", json!({"startLength": 5, "endLength": 5})),
        ("addon.path.retract", json!({})),
        ("addon.path.reverse", json!({})),
        ("addon.path.simplify", json!({"tolerance": 8})),
        ("addon.path.smooth", json!({})),
        ("addon.path.split", json!({"anchors": "corner"})),
        ("convertToShape.ellipse", json!({"relative": true, "extraW": 6, "extraH": 8})),
        ("convertToShape.rectangle", json!({"relative": true, "extraW": -12, "extraH": 8})),
        ("convertToShape.roundedRectangle", json!({"relative": true, "extraW": 6, "extraH": 8, "radius": 4})),
        ("distort.freeDistort", json!({"corners": [[0, 0], [1.3, 0], [1, 1], [0, 1]]})),
        ("distort.puckerBloat", json!({"amount": 20})),
        ("distort.roughen", json!({"size": 12, "detail": 15})),
        ("distort.transform", json!({"rotate": 30})),
        ("distort.tweak", json!({"h": 14, "v": 12})),
        ("distort.twist", json!({"angle": 45})),
        ("distort.zigZag", json!({"size": 3, "ridges": 3})),
        ("path.offsetPath", json!({"offset": -6})),
        ("path.outlineObject", json!({})),
        ("path.outlineStroke", json!({"width": 8})),
        ("stylize.roundCorners", json!({"radius": 6})),
        ("stylize.scribble", json!({})),
        ("warp.arc", json!({"bend": 35})),
        ("warp.arcLower", json!({"bend": 35})),
        ("warp.arcUpper", json!({"bend": 35})),
        ("warp.arch", json!({"bend": 35})),
        ("warp.bulge", json!({"bend": 35})),
        ("warp.fish", json!({"bend": 35})),
        ("warp.fisheye", json!({"bend": 35})),
        ("warp.flag", json!({"bend": 35})),
        ("warp.inflate", json!({"bend": 35})),
        ("warp.rise", json!({"bend": 35})),
        ("warp.shellLower", json!({"bend": 35})),
        ("warp.shellUpper", json!({"bend": 35})),
        ("warp.squeeze", json!({"bend": 35})),
        ("warp.twist", json!({"bend": 35})),
        ("warp.wave", json!({"bend": 35})),
    ];
    let rows: std::collections::BTreeSet<&str> = cases.iter().map(|(id, _)| *id).collect();
    let geometry: std::collections::BTreeSet<&str> = effect_catalog().iter().map(|e| e.id).filter(|id| is_geometry(id)).collect();
    assert_eq!(rows, geometry, "each geometry effect has a row");
    for (id, params) in cases {
        let effect = fx(id, params);
        let open = matches!(id, "addon.path.close" | "addon.path.extend" | "addon.path.retract");
        let copies = [0.0, 35.0].map(|x| if open { curve(x) } else { square(x) });
        let path = PathData::new(copies.to_vec());
        let bounds = path.bounds().unwrap();
        let apply = |path: &PathData| apply_geometry(std::slice::from_ref(&effect), path, bounds);
        let together = apply(&path);
        // Outline Object changes only type.
        assert!(together != path || id == "path.outlineObject", "{id} changes the copies");
        let apart = PathData::new(copies.into_iter().flat_map(|copy| apply(&PathData::single(copy)).subpaths).collect());
        assert_eq!(crate::geometry::joins_copies([&effect]), together != apart, "{id}");
    }
}

fn run(id: &str, params: Value, p: &PathData) -> PathData {
    apply_geometry(&[fx(id, params)], p, p.bounds().unwrap())
}

/// Three open sides of a rectangle, then [`square`].
fn open_and_closed() -> PathData {
    let mut open = shapes::rectangle(Rect::new(120.0, 0.0, 160.0, 60.0));
    open.subpaths[0].closed = false;
    PathData::new([open, square()].into_iter().flat_map(|p| p.subpaths).collect())
}

/// An effect that does not fit the budget for the whole path is left out for the fill of its closed
/// subpaths too, which alone would fit it.
#[test]
fn the_closed_subpaths_of_a_path_keep_to_what_the_budget_allows_the_whole_path() {
    use vectorcraft_doc::open_fills;
    let path = open_and_closed();
    let effects = [fx(open_fills::CLOSED_PARTS, Value::Null), fx("addon.path.close", json!({})), fx("stylize.roundCorners", json!({"radius": 10}))];
    let made = |anchors: usize| {
        let budget = Budget { anchors, lines: 1_000_000 };
        crate::geometry::apply_geometry_within(&effects, &path, path.bounds().unwrap(), &GeomContext::default(), budget)
    };
    // Rounded, the square has 8 anchors and the whole path 16.
    assert_eq!(made(16).anchor_count(), 8);
    assert_eq!(made(10).subpaths, square().subpaths);
}

/// The subpaths that the fills of a path keep, as an effect of the object goes on the path in art,
/// share the budget, also where they are found in the whole path. Fills of the same ones count once,
/// and subpaths that an effect only moves stay in it.
#[test]
fn the_subpaths_that_fills_keep_share_the_budget() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, NodeId, open_fills};
    let path = open_and_closed();
    let b = path.bounds().unwrap();
    let mut n = Node::path(NodeId(7), path.clone(), Appearance::default());
    n.appearance.items = [open_fills::CLOSED_PARTS, open_fills::CLOSED_PARTS, open_fills::OPEN_PARTS]
        .map(|part| {
            let mut fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::WHITE)));
            fill.effects_mut().push(fx(part, Value::Null));
            fill
        })
        .to_vec();
    crate::geometry::start_parts(&mut n);
    let fits = |params: Value, anchors: usize| {
        let next = apply_geometry(&[fx("distort.transform", params.clone())], &path, b);
        let limit = Budget { anchors, lines: 1_000_000 };
        let effect = ("distort.transform", &params, b);
        let made = (&path, &next, crate::geometry::Copied::default());
        crate::geometry::advanced_parts(&n.appearance.items, effect, made, &GeomContext::default(), limit).is_some()
    };
    // Each subpath has 4 anchors, so three of each have 24.
    let copies = json!({"moveH": 200, "copies": 2});
    assert!(fits(copies.clone(), 24));
    assert!(!fits(copies, 23));
    assert!(fits(json!({"moveH": 200}), 1), "no more anchors than before");
}

/// A Transform effect that scales strokes makes art of the path, which its effects reshape one by one.
/// The fill of its closed subpaths then has the outline that its stroke has around them.
#[test]
fn the_fill_of_the_closed_subpaths_keeps_the_outline_of_its_stroke_in_art() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, NodeId, open_fills};
    let effects = [
        fx("distort.roughen", json!({"size": 10, "detail": 5})),
        fx("addon.path.close", json!({})),
        fx("distort.transform", json!({"rotate": 90, "moveH": 300, "strokes": true})),
    ];
    let mut n = Node::path(NodeId(7), open_and_closed(), Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0));
    n.appearance.items[0].effects_mut().push(fx(open_fills::CLOSED_PARTS, Value::Null));
    n.appearance.effects = effects.to_vec();
    let art = expand_outlined(None, &n, None).expect("the art of the path");
    let (mut fills, mut strokes) = (vec![], vec![]);
    art.walk(&mut |c| {
        let Some((path, _)) = crate::reshape::leaf_geometry(c) else { return };
        for item in &c.appearance.items {
            match item {
                AppearanceItem::Fill(_) => fills.push(path.clone()),
                AppearanceItem::Stroke(_) => strokes.push(path.clone()),
            }
        }
    });
    assert_eq!((fills.len(), strokes.len()), (1, 1));
    assert_eq!(strokes[0].subpaths.len(), 2);
    assert!(strokes[0].subpaths.iter().all(|sp| sp.closed));
    assert_eq!(fills[0].subpaths, strokes[0].subpaths[1..]);
}

/// [`open_and_closed`] with a stroke with the effects `row` and a fill of its closed subpaths, whose
/// open one an effect of the object closes.
fn closed_by_its_effect(row: Vec<Effect>) -> Node {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId, open_fills};
    let mut n = Node::path(NodeId(7), open_and_closed(), Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0));
    n.appearance.items[0].effects_mut().push(fx(open_fills::CLOSED_PARTS, Value::Null));
    n.appearance.items[1].effects_mut().extend(row);
    n.appearance.effects = vec![fx("addon.path.close", json!({}))];
    n
}

/// What each fill under `art` that still goes by some subpaths of its path paints.
fn parted_fills(art: &Node) -> Vec<Vec<SubPath>> {
    let mut out = vec![];
    art.walk(&mut |c| {
        let Some((path, _)) = crate::reshape::leaf_geometry(c) else { return };
        for item in c.appearance.items.iter().filter(|i| crate::geometry::paints_part(i)) {
            let ctx = GeomContext::of(c);
            out.push(apply_geometry_with(item.effects(), &path, path.bounds().unwrap(), &ctx.item(item)).subpaths);
        }
    });
    out
}

/// Art that holds the effects of the object in its paths, such as a fill beside a stroke with a 3D
/// effect: the fill still leaves out the subpath that was open.
#[test]
fn a_fill_of_closed_subpaths_keeps_to_them_in_art_with_the_effects_of_the_object() {
    let extruded = closed_by_its_effect(vec![fx(EXTRUDE, json!({}))]);
    let revolved = closed_by_its_effect(vec![fx(REVOLVE, json!({}))]);
    let plain = closed_by_its_effect(vec![]);
    let arts = [("extrude", solid_art(&extruded)), ("revolve", revolve_art(&revolved)), ("path", shape_art(None, &plain, None))];
    for (what, art) in arts {
        assert_eq!(parted_fills(&art.expect(what)), [square().subpaths], "{what}");
    }
}

/// A solid takes one path while its fill keeps the closed subpaths the whole path no longer identifies.
#[test]
fn a_solid_member_keeps_its_path_whole_and_only_keeps_needed_fill_parts() {
    use std::sync::Arc;
    use vectorcraft_doc::{AppearanceItem, NodeId};

    let closed = closed_by_its_effect(vec![]);
    let mut moved = closed.clone();
    moved.appearance.effects = vec![fx("distort.transform", json!({"moveH": 20}))];

    for (member, needs_part) in [(closed, true), (moved, false)] {
        let mut art = Node::group(NodeId(8), vec![Arc::new(member)]);
        crate::group::members_before_plane(None, &mut art, false, true);
        // An effect makes a compound path of a path with several subpaths. Its members have no paint.
        let mut paths = vec![];
        art.walk(&mut |c| {
            if crate::reshape::leaf_geometry(c).is_some() && !c.appearance.items.is_empty() {
                paths.push(c.clone());
            }
        });
        let [path] = paths.as_slice() else { panic!("one path supplies the solid, not {paths:?}") };
        let (geometry, _) = crate::reshape::leaf_geometry(path).unwrap();
        assert_eq!(geometry.subpaths.len(), 2);
        assert_eq!(geometry.subpaths.iter().all(|sp| sp.closed), needs_part);
        let AppearanceItem::Fill(fill) = &path.appearance.items[0] else { panic!("the fill comes first") };
        assert_eq!(fill.part.is_some(), needs_part);
        if needs_part {
            assert_eq!(parted_fills(path), [square().subpaths]);
            // The kept subpaths go on the plane with the path, here one that moves it 100 pt.
            let plane = craft_geom::Homography([[1.0, 0.0, 100.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
            crate::reshape::project_leaves(&mut art, &plane, None);
            let moved = square().bounds().unwrap() + craft_geom::Vec2::new(100.0, 0.0);
            let kept: Vec<Rect> = parted_fills(&art).into_iter().map(|subpaths| PathData { subpaths }.bounds().unwrap()).collect();
            assert!(matches!(kept[..], [b] if (b.x0 - moved.x0).abs() < 1e-6 && (b.x1 - moved.x1).abs() < 1e-6), "{kept:?}, not {moved:?}");
        } else {
            assert!(geometry.bounds().unwrap().x0 > 0.0, "the object effect moves the path");
        }
    }
}

/// A group that a Transform effect copies with its shadow has its stroke once on each copy in a solid, and not
/// on the group around the copies.
#[test]
fn the_copies_of_a_group_with_a_shadow_each_keep_its_stroke_in_a_solid() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId};

    let member = Node::path(NodeId(7), square(), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    let mut group = Node::group(NodeId(8), vec![Arc::new(member)]);
    group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
    group.appearance.effects = vec![fx("stylize.dropShadow", json!({})), fx("distort.transform", json!({"moveH": 200, "copies": 2}))];
    let mut art = Node::group(NodeId(9), vec![Arc::new(group)]);
    crate::group::members_before_plane(None, &mut art, false, true);

    let (mut squares, mut strokes) = (0, 0);
    art.walk(&mut |c| {
        squares += usize::from(c.path_data().is_some());
        strokes += usize::from(c.appearance.has_drawn_stroke());
    });
    assert_eq!((squares, strokes), (3, 3));
    let copies = art.children().unwrap()[0].as_ref();
    assert!(copies.appearance.stroke().is_none(), "the group around the copies has no stroke");
}

/// The pieces of a path whose fill holds the subpaths it paints count toward the budget of the art. A
/// path without room for them stays whole, and its fill paints the same.
#[test]
fn the_pieces_of_a_path_keep_to_the_budget_of_its_art() {
    let n = closed_by_its_effect(vec![]);
    let split = |anchors: usize| {
        let mut m = shape_art(None, &n, None).expect("the path with its effect");
        crate::reshape::split_parts_within(&mut m, None, Budget { anchors, lines: 1_000_000 });
        m
    };
    // The path has 8 anchors, and its square 4.
    let whole = split(11);
    assert!(whole.children().is_none());
    assert_eq!(parted_fills(&whole), [square().subpaths]);
    let pieces = split(12);
    let anchors: Vec<usize> =
        pieces.children().into_iter().flatten().filter_map(|c| crate::reshape::leaf_geometry(c)).map(|(p, _)| p.anchor_count()).collect();
    assert_eq!(anchors, [4, 8]);
}

/// The effects after [`open_fills::CLOSED_PARTS`] make of the closed subpaths what they make of them in
/// the whole path: Roughen moves each subpath by its place in the path, and Transform measures the path.
#[test]
fn the_closed_subpaths_of_a_path_take_an_effect_as_in_the_whole_path() {
    use vectorcraft_doc::open_fills;
    let path = open_and_closed();
    let b = path.bounds().unwrap();
    let transform = |params: Value| fx("distort.transform", params);
    let roughen = fx("distort.roughen", json!({"size": 10, "detail": 5}));
    // The effects, and the places of the closed subpaths in what they make of the whole path.
    let cases = [
        (vec![roughen.clone()], vec![1]),
        (vec![transform(json!({"rotate": 180}))], vec![1]),
        (vec![transform(json!({"moveH": 200, "copies": 2})), roughen.clone()], vec![1, 3, 5]),
        // Close Path closes the open subpath, and leaves each subpath its place.
        (vec![fx("addon.path.close", json!({})), roughen], vec![1]),
    ];
    for (effects, at) in cases {
        let ids: Vec<_> = effects.iter().map(|e| e.id.clone()).collect();
        let whole = apply_geometry(&effects, &path, b);
        let mut parted = vec![fx(open_fills::CLOSED_PARTS, Value::Null)];
        parted.extend(effects);
        let want: Vec<_> = at.iter().map(|&i| whole.subpaths[i].clone()).collect();
        assert_eq!(apply_geometry(&parted, &path, b).subpaths, want, "{ids:?}");
    }
}

/// A Transform effect that makes copies leaves the subpaths without anchors out, and the fill of the
/// closed subpaths still finds its own in each copy.
#[test]
fn the_closed_subpaths_are_found_in_the_copies_of_a_path_with_an_empty_subpath() {
    use vectorcraft_doc::open_fills;
    let mut path = open_and_closed();
    path.subpaths.insert(0, SubPath::polyline(&[], false));
    let b = path.bounds().unwrap();
    // Two copies make six subpaths of the two that are left, which is a multiple of the three before.
    let copies = fx("distort.transform", json!({"moveH": 200, "copies": 2}));
    let whole = apply_geometry(std::slice::from_ref(&copies), &path, b);
    assert_eq!(whole.subpaths.len(), 6);
    let want: Vec<_> = whole.subpaths.iter().filter(|sp| sp.closed).cloned().collect();
    assert_eq!(want.len(), 3);
    assert_eq!(apply_geometry(&[fx(open_fills::CLOSED_PARTS, Value::Null), copies], &path, b).subpaths, want);
}

/// The same for a fill that Roughen moves by the place of each subpath, once a Transform effect that
/// scales the strokes made each copy a path of its own.
#[test]
fn the_copies_of_a_path_with_an_empty_subpath_are_told_apart_in_art() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId, open_fills};
    let fills = |empty: bool| {
        let mut path = open_and_closed();
        if empty {
            path.subpaths.insert(0, SubPath::polyline(&[], false));
        }
        let mut n = Node::path(NodeId(7), path, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
        n.appearance.items[0].effects_mut().extend([
            fx(open_fills::CLOSED_PARTS, Value::Null),
            fx("distort.transform", json!({"moveH": 300, "copies": 1, "strokes": true})),
            fx("distort.roughen", json!({"size": 10, "detail": 5})),
        ]);
        let mut out = vec![];
        crate::reshape::reshape(None, &n, None).expect("the fill as a path of its own").walk(&mut |c| {
            if c.appearance.items.iter().any(|i| i.is_fill()) {
                out.extend(crate::reshape::leaf_geometry(c).map(|(path, _)| path));
            }
        });
        out
    };
    let want = fills(false);
    assert_eq!(want.len(), 2);
    assert_eq!(fills(true), want);
}

/// The same for effects of the object: once its Transform effect made each copy an object, Close Path
/// leaves no subpath of a copy open, and the fill still finds the closed ones.
#[test]
fn the_fill_of_each_copy_of_a_path_with_an_empty_subpath_keeps_to_the_closed_ones() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId, open_fills};
    let fills = |empty: bool| {
        let mut path = open_and_closed();
        if empty {
            path.subpaths.insert(0, SubPath::polyline(&[], false));
        }
        let mut n = Node::path(NodeId(7), path, Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0));
        n.appearance.items[0].effects_mut().push(fx(open_fills::CLOSED_PARTS, Value::Null));
        n.appearance.effects = vec![fx("distort.transform", json!({"moveH": 300, "copies": 1, "strokes": true})), fx("addon.path.close", json!({}))];
        let mut out = vec![];
        expand_outlined(None, &n, None).expect("the art of the path").walk(&mut |c| {
            if c.appearance.items.iter().any(|i| i.is_fill()) {
                out.extend(crate::reshape::leaf_geometry(c).map(|(path, _)| path));
            }
        });
        out
    };
    let want = fills(false);
    assert_eq!(want.iter().map(|path| path.subpaths.len()).collect::<Vec<_>>(), [1, 1]);
    assert_eq!(fills(true), want);
}

/// The copies of an effect after one that joins subpaths are charged to the placement limit once, for
/// the whole path, and not again for the fill of the closed subpaths.
#[test]
fn the_copies_of_the_closed_subpaths_are_charged_once() {
    use vectorcraft_doc::{live::with_inner_placement_work, open_fills};
    let path = open_and_closed();
    let b = path.bounds().unwrap();
    let spent = |effects: &[Effect]| {
        let mut left = 100;
        with_inner_placement_work(&mut left, || (apply_geometry(effects, &path, b), 0)).expect("within the limit");
        100 - left
    };
    let effects = [fx("path.offsetPath", json!({"offset": 5})), fx("distort.transform", json!({"moveH": 300, "copies": 2}))];
    let whole = spent(&effects);
    assert!(whole > 0);
    let parted: Vec<_> = std::iter::once(fx(open_fills::CLOSED_PARTS, Value::Null)).chain(effects).collect();
    assert_eq!(spent(&parted), whole);
}

/// Where the budget stops the copies of the whole path, the fill of its closed subpaths has no more of
/// them, also after an effect that can join subpaths.
#[test]
fn the_closed_subpaths_have_no_more_copies_than_the_whole_path() {
    use vectorcraft_doc::open_fills;
    let path = open_and_closed();
    let effects = [fx("path.offsetPath", json!({"offset": 5})), fx("distort.transform", json!({"moveH": 300, "copies": 5}))];
    let made = |parted: bool, anchors: usize| {
        let part = parted.then(|| fx(open_fills::CLOSED_PARTS, Value::Null));
        let effects: Vec<_> = part.into_iter().chain(effects.iter().cloned()).collect();
        let budget = Budget { anchors, lines: 1_000_000 };
        crate::geometry::apply_geometry_within(&effects, &path, path.bounds().unwrap(), &GeomContext::default(), budget)
    };
    let one = apply_geometry(&effects[..1], &path, path.bounds().unwrap());
    // Room for the path and two copies of it.
    let whole = made(false, one.anchor_count() * 3);
    assert_eq!(whole.subpaths.len(), one.subpaths.len() * 3);
    let closed = apply_geometry(&effects[..1], &square(), path.bounds().unwrap()).subpaths.len();
    assert!(closed > 0);
    assert_eq!(made(true, one.anchor_count() * 3).subpaths.len(), closed * 3);
}

/// The path that a moved Rasterize image is made of has the effects before the image still to be
/// applied, so its fill does not hold the closed subpaths as they were before those.
#[test]
fn the_path_of_a_moved_image_finds_the_closed_subpaths_after_its_effects() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, NodeId, open_fills};
    let mut n = Node::path(NodeId(7), open_and_closed(), Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0));
    n.appearance.items[0].effects_mut().push(fx(open_fills::CLOSED_PARTS, Value::Null));
    n.appearance.effects = vec![
        fx("distort.transform", json!({"moveH": 300})),
        fx(crate::RASTERIZE, json!({})),
        fx("distort.transform", json!({"scaleH": 200})),
        fx("stylize.dropShadow", json!({})),
    ];
    let group = crate::placed_image_group(&n).expect("the image is moved");
    let [piece] = group.children().unwrap().as_slice() else { panic!("one path") };
    assert_eq!(piece.appearance.effects.len(), 3);
    let AppearanceItem::Fill(fill) = &piece.appearance.items[0] else { panic!("the fill comes first") };
    assert_eq!(fill.effects, [fx(open_fills::CLOSED_PARTS, Value::Null)]);
    assert!(fill.part.is_none());
}

/// The same for a fill with a Transform effect that scales its strokes and effects, which makes the
/// fill a path of its own: Roughen and Tweak after it move the closed subpath by its place in the whole path.
#[test]
fn the_closed_subpaths_of_a_transformed_fill_keep_their_places_for_later_effects() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId, open_fills};
    let turn = fx("distort.transform", json!({"rotate": 30, "strokes": true}));
    let copies = fx("distort.transform", json!({"moveH": 200, "copies": 2}));
    // Its copies are objects, which Roughen moves alike.
    let objects = fx("distort.transform", json!({"moveH": 200, "copies": 2, "strokes": true}));
    let roughen = fx("distort.roughen", json!({"size": 10, "detail": 5}));
    let tweak = fx("distort.tweak", json!({"h": 10, "v": 10}));
    // The effects, and the places of the closed subpaths in what they make of the whole path.
    let cases = [
        (vec![turn.clone(), roughen.clone()], vec![1]),
        (vec![turn.clone(), tweak.clone()], vec![1]),
        (vec![turn.clone(), copies, roughen.clone(), tweak], vec![1, 3, 5]),
        (vec![objects.clone(), roughen.clone(), turn.clone()], vec![1, 3, 5]),
        (vec![turn.clone(), objects, roughen, turn], vec![1, 3, 5]),
    ];
    for (effects, at) in cases {
        let ids: Vec<_> = effects.iter().map(|e| e.id.clone()).collect();
        let made = |parted: bool| {
            let mut n = Node::path(NodeId(7), open_and_closed(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let row = n.appearance.items[0].effects_mut();
            row.extend(parted.then(|| fx(open_fills::CLOSED_PARTS, Value::Null)));
            row.extend(effects.iter().cloned());
            let mut subpaths = vec![];
            crate::reshape::reshape(None, &n, None).expect("the fill as a path of its own").walk(&mut |c| {
                if c.appearance.items.iter().any(|i| i.is_fill()) {
                    subpaths.extend(crate::reshape::leaf_geometry(c).into_iter().flat_map(|(path, _)| path.subpaths));
                }
            });
            subpaths
        };
        let (whole, parted) = (made(false), made(true));
        assert_eq!((whole.len(), parted.len()), (2 * at.len(), at.len()), "{ids:?}");
        for (&i, got) in at.iter().zip(&parted) {
            let want = &whole[i];
            assert_eq!((got.closed, got.anchors.len()), (want.closed, want.anchors.len()), "{ids:?}, subpath {i}");
            let near =
                got.anchors.iter().zip(&want.anchors).all(|(a, b)| [a.p - b.p, a.h_in - b.h_in, a.h_out - b.h_out].iter().all(|d| d.hypot() < 1e-6));
            assert!(near, "{ids:?}, subpath {i}: {got:?} for {want:?}");
        }
    }
}

/// Copies of the whole path that only measure it take nothing from a placement limit: the fill of the
/// closed subpaths takes what the same fill takes on a path of those alone.
#[test]
fn measuring_the_whole_path_takes_nothing_from_the_placement_limit() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId, open_fills};
    let left = |path: PathData, parted: bool| {
        let mut n = Node::path(NodeId(7), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let row = n.appearance.items[0].effects_mut();
        row.extend(parted.then(|| fx(open_fills::CLOSED_PARTS, Value::Null)));
        row.push(fx("distort.transform", json!({"moveH": 200, "copies": 3, "strokes": true})));
        row.push(fx("distort.transform", json!({"moveV": 200, "copies": 3})));
        let mut left = 1000;
        let made = vectorcraft_doc::live::with_inner_placement_work(&mut left, || (crate::reshape::reshape(None, &n, None), 0));
        assert!(made.is_some_and(|(art, _)| art.is_some()), "parted: {parted}");
        left
    };
    let alone = left(square(), false);
    assert!(alone < 1000, "the copies count");
    assert_eq!(left(open_and_closed(), true), alone);
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn all_finite(p: &PathData) -> bool {
    p.subpaths.iter().flat_map(|s| &s.anchors).all(|a| a.p.x.is_finite() && a.p.y.is_finite() && a.h_in.x.is_finite() && a.h_out.y.is_finite())
}

/// Plug-in, 3D, Pathfinder and Vector Halftone effects can draw another shape for another paint;
/// raster effects, color adjustments, Crop Marks and the built-in geometry effects do not.
#[test]
fn effects_shaped_by_the_paint_they_are_given() {
    let with = |on_fill: bool, e: Effect| {
        let mut n = Node::path(vectorcraft_doc::NodeId(1), square(), vectorcraft_doc::Appearance::default_art());
        if on_fill {
            n.appearance.items[0].effects_mut().push(e);
        } else {
            n.appearance.effects.push(e);
        }
        n
    };
    for on_fill in [false, true] {
        for id in ["plugin.test.not-installed", EXTRUDE, REVOLVE, ROTATE, "pathfinder.add", addons::halftone::HALFTONE] {
            assert!(has_effect_shaped_by_paint(&with(on_fill, fx(id, json!({})))), "{id}, on a fill {on_fill}");
            assert!(!has_effect_shaped_by_paint(&with(on_fill, Effect { visible: false, ..fx(id, json!({})) })), "hidden {id}");
        }
        for id in ["stylize.dropShadow", "blur.gaussian", RASTERIZE, "stylize.roundCorners", "distort.transform", CROP_MARKS] {
            assert!(!has_effect_shaped_by_paint(&with(on_fill, fx(id, json!({})))), "{id}, on a fill {on_fill}");
        }
    }
}

/// Every geometry effect with non-trivial parameters.
fn geometry_cases() -> Vec<(&'static str, Value)> {
    let mut v = vec![
        ("distort.freeDistort", json!({"corners": [[0.1, 0.0], [0.9, 0.1], [1.0, 1.0], [0.0, 0.8]]})),
        ("distort.puckerBloat", json!({"amount": 40})),
        ("distort.puckerBloat", json!({"amount": -40})),
        ("distort.roughen", json!({})),
        ("distort.roughen", json!({"points": "corner", "size": 3, "relative": false})),
        ("distort.transform", json!({"scaleH": 50, "rotate": 30, "moveH": 10})),
        ("distort.tweak", json!({})),
        ("distort.twist", json!({"angle": 90})),
        ("distort.zigZag", json!({})),
        ("distort.zigZag", json!({"points": "corner", "ridges": 3})),
        ("path.offsetPath", json!({"offset": 5})),
        ("path.outlineStroke", json!({"width": 4})),
        ("convertToShape.rectangle", json!({})),
        ("convertToShape.roundedRectangle", json!({})),
        ("convertToShape.ellipse", json!({})),
        ("stylize.roundCorners", json!({"radius": 10})),
    ];
    for (s, _) in WARP_STYLES {
        let id: &'static str = Box::leak(format!("warp.{s}").into_boxed_str());
        v.push((id, json!({"bend": 50})));
    }
    v
}

#[test]
fn catalog_complete_and_unique() {
    let cat = effect_catalog();
    let mut ids: Vec<_> = cat.iter().map(|e| e.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), cat.len());
    assert!(cat.len() >= 34);
    for e in &cat {
        assert!(e.defaults.is_object(), "{}", e.id);
        assert!(!e.params.is_empty());
        assert_eq!(e.menu[0], "Effect");
        assert_eq!(is_raster(e.id), e.raster);
    }
}

#[test]
fn defaults_match_dialogs() {
    let d = default_params("stylize.dropShadow").unwrap();
    assert_eq!(d["opacity"], json!(75.0));
    assert_eq!(d["x"], json!(7.0));
    assert_eq!(d["mode"], json!("multiply"));
    let r = default_params("distort.roughen").unwrap();
    assert_eq!(r["size"], json!(5.0));
    assert_eq!(r["detail"], json!(10.0));
    assert!(default_params("nope").is_none());
}

#[test]
fn merged_params_override_defaults() {
    let e = new_effect("distort.twist", &json!({"angle": 45})).unwrap();
    assert_eq!(e.params["angle"], json!(45));
    let e = new_effect("path.offsetPath", &json!({})).unwrap();
    assert_eq!(e.params["joins"], json!("miter"));
    assert!(new_effect("bogus.effect", &json!({})).is_none());
}

#[test]
fn every_geometry_effect_changes_geometry_and_keeps_closedness() {
    let sq = square();
    for (id, params) in geometry_cases() {
        let out = run(id, params.clone(), &sq);
        assert!(!out.is_empty(), "{id} produced nothing");
        assert!(out.is_closed(), "{id} opened the path");
        assert!(all_finite(&out), "{id} produced NaN");
        assert_ne!(out.to_bezpath(), sq.to_bezpath(), "{id} did nothing");
    }
}

#[test]
fn geometry_effects_are_deterministic() {
    let sq = square();
    for (id, params) in geometry_cases() {
        let a = run(id, params.clone(), &sq);
        let b = run(id, params, &sq);
        assert_eq!(a, b, "{id} is not deterministic");
    }
}

/// #14834: with Bevel joins, a live Offset Path that insets a shape with inward corners leaves what
/// Round joins leave, plus the part between the arc at each of those corners and its flat cut.
#[test]
fn a_live_bevel_inset_keeps_a_shape_with_inward_corners() {
    let corners = [
        (0.0, 0.0),
        (50.0, 0.0),
        (100.0, 90.0),
        (150.0, 0.0),
        (200.0, 0.0),
        (200.0, 200.0),
        (150.0, 200.0),
        (150.0, 130.0),
        (100.0, 190.0),
        (50.0, 130.0),
        (50.0, 200.0),
        (0.0, 200.0),
    ]
    .map(Point::from);
    let letter_m = PathData::single(SubPath::polyline(&corners, true));
    let area = |p: &PathData| craft_pathops::area(p, craft_geom::FillRule::NonZero);
    // The angle that the outline turns by at each inward corner.
    let turns = [2, 7, 9].map(|i| {
        let (a, b) = ((corners[i] - corners[i - 1]).normalize(), (corners[i + 1] - corners[i]).normalize());
        a.dot(b).acos()
    });
    for d in [11.0, 20.0, 23.0] {
        let inset = |joins: &str| run("path.offsetPath", json!({"offset": -d, "joins": joins}), &letter_m);
        let (round, bevel) = (inset("round"), inset("bevel"));
        // The part of a circle of radius `d` between an arc of `turn` and the arc's chord.
        let cuts: f64 = turns.iter().map(|turn| d * d / 2.0 * (turn - turn.sin())).sum();
        let (kept, more) = (area(&round), area(&bevel) - area(&round));
        assert!(kept > 0.0, "inset by {d}: Round joins leave the shape");
        assert!(close(more, cuts, 0.02 * cuts), "inset by {d}: Bevel joins leave {more} more than Round joins, not {cuts}");
    }
}

/// The effects that symbol art across 9-slice guides draws once around all its cells are raster
/// effects that do not reshape it.
#[test]
fn nine_slice_painted_effects_are_raster_effects() {
    for id in vectorcraft_doc::PAINTED_EFFECTS {
        assert!(is_raster(id) && !is_geometry(id), "{id}");
    }
}

/// The effects that leave a colorized image overprinting as a whole are the geometry effects.
#[test]
fn image_overprint_reshaping_effects_are_the_geometry_effects() {
    for id in crate::catalog::catalog_index().keys() {
        assert_eq!(vectorcraft_doc::overprint::reshapes_only(id), is_geometry(id), "{id}");
    }
}

#[test]
fn open_paths_stay_open() {
    let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(50.0, 20.0), Point::new(100.0, 0.0)], false));
    for id in ["distort.roughen", "distort.zigZag", "distort.twist", "distort.tweak", "warp.arc", "warp.flag", "stylize.roundCorners"] {
        let out = run(id, json!({}), &line);
        assert!(!out.is_closed(), "{id}");
        assert_eq!(out.subpaths.len(), 1);
    }
}

#[test]
fn warp_keeps_bounds_sane() {
    let sq = square();
    let d = 100.0f64.hypot(100.0);
    for (s, _) in WARP_STYLES {
        for bend in [-100.0, -50.0, 50.0, 100.0] {
            for orient in ["horizontal", "vertical"] {
                let out = run(&format!("warp.{s}"), json!({"bend": bend, "horizontal": 30, "vertical": -30, "orientation": orient}), &sq);
                let b = out.bounds().unwrap();
                assert!(all_finite(&out), "warp.{s}");
                assert!(b.width() > 1.0 && b.height() > 1.0, "warp.{s} collapsed: {b:?}");
                assert!(b.width() < 3.0 * d && b.height() < 3.0 * d, "warp.{s} exploded: {b:?}");
                assert!(b.center().distance(Point::new(50.0, 50.0)) < d, "warp.{s} drifted");
            }
        }
    }
}

#[test]
fn warp_zero_bend_is_identity_ish() {
    let sq = square();
    for (s, _) in WARP_STYLES {
        let out = run(&format!("warp.{s}"), json!({"bend": 0}), &sq);
        let b = out.bounds().unwrap();
        assert!(close(b.x0, 0.0, 1e-6) && close(b.x1, 100.0, 1e-6) && close(b.y1, 100.0, 1e-6), "warp.{s}: {b:?}");
    }
}

/// `warp::bends` says a warp moves placed gradients exactly when the warp moves the outline:
/// Arc leaves the outline as it is under a bend of 0.0001 % and moves it above that, and the other
/// styles move it at any bend.
#[test]
fn warp_bends_when_the_warp_moves_the_outline() {
    // A star: Fisheye moves nothing on the edge of the box, where an ellipse or a rectangle lies.
    let oval = shapes::star(Point::new(51.7, 34.3), 40.9, 17.3, 5, 7.0);
    for (s, _) in WARP_STYLES {
        let id = format!("warp.{s}");
        let flat = run(&id, json!({"bend": 0}), &oval);
        for bend in [0.0, 1e-5, -1e-5, 0.9e-4, -0.9e-4, 1.1e-4, -1.1e-4] {
            let p = json!({ "bend": bend });
            let moved = run(&id, p.clone(), &oval) != flat;
            assert_eq!(crate::warp::bends(&id, &p), moved, "{id} at {bend} %");
        }
    }
}

#[test]
fn warp_arc_bends_the_top_edge() {
    let out = run("warp.arc", json!({"bend": 50}), &square());
    // The ends droop below the original bottom while the middle keeps the top.
    let b = out.bounds().unwrap();
    assert!(b.y1 > 101.0 && close(b.y0, 0.0, 0.5), "{b:?}");
    let out = run("warp.arc", json!({"bend": 50, "orientation": "vertical"}), &square());
    let b = out.bounds().unwrap();
    assert!(b.x0 < -1.0 || b.x1 > 101.0, "{b:?}");
}

/// A Warp of `version` 1 bends its bounds as its style's Bézier net; one without a version, as
/// saved before the version existed, draws as it always did. Flag at 60 % on a 200 × 100 box: the
/// net moves the top edge up to 6 × 0.6 × 100 × max u(1 - u)(1 - 2u) = 34.64 out, the earlier map
/// moves it 0.6 × 25 = 15.
#[test]
fn a_warp_draws_with_the_map_its_version_names() {
    let rect = shapes::rectangle(Rect::new(10.0, 20.0, 210.0, 120.0));
    // u(1 - u)(1 - 2u) peaks at √3 / 18.
    let peak = 360.0 * 3f64.sqrt() / 18.0;
    for (version, out) in [(json!(1), peak), (json!(null), 15.0), (json!(0), 15.0)] {
        let b = run("warp.flag", json!({"bend": 60, "version": version}), &rect).bounds().unwrap();
        assert!(close(b.y0, 20.0 - out, 0.1) && close(b.y1, 120.0 + out, 0.1), "version {version}: {b:?}");
        assert!(close(b.x0, 10.0, 1e-9) && close(b.x1, 210.0, 1e-9), "version {version}: {b:?}");
    }
}

/// A straight line has a box with no width or no height, and the net bends it as the middle of
/// the patch along that side: under Arc a vertical line stays vertical, and under Bulge, Fisheye,
/// Inflate and Squeeze a horizontal line stays straight.
#[test]
fn a_warp_bends_a_flat_box_as_the_middle_of_its_patch() {
    let anchors = |p: &PathData| p.subpaths.iter().flat_map(|s| s.anchors.clone()).collect::<Vec<_>>();
    let vertical = shapes::line(Point::new(100.0, 0.0), Point::new(100.0, 100.0));
    let out = anchors(&run("warp.arc", json!({"bend": 50, "version": 1}), &vertical));
    assert!(out.len() >= 2, "{out:?}");
    assert!(out.iter().all(|a| close(a.p.x, 100.0, 1e-9) && close(a.h_in.x, 100.0, 1e-9) && close(a.h_out.x, 100.0, 1e-9)), "{out:?}");
    let horizontal = shapes::line(Point::new(0.0, 50.0), Point::new(200.0, 50.0));
    for style in ["bulge", "fisheye", "inflate", "squeeze"] {
        let out = anchors(&run(&format!("warp.{style}"), json!({"bend": 50, "version": 1}), &horizontal));
        assert!(out.len() >= 2, "{style}: {out:?}");
        assert!(out.iter().all(|a| close(a.p.y, 50.0, 1e-9) && close(a.h_in.y, 50.0, 1e-9) && close(a.h_out.y, 50.0, 1e-9)), "{style}: {out:?}");
    }
}

/// A new Warp takes the nets' version unless one is given, and the catalog's defaults carry none,
/// so a saved warp's params don't gain one.
#[test]
fn new_warps_take_the_nets_version() {
    for (s, _) in WARP_STYLES {
        let id = format!("warp.{s}");
        let Some(e) = crate::new_effect(&id, &json!({"bend": 20})) else { panic!("{id}") };
        assert_eq!(e.params["version"], json!(crate::WARP_NET), "{id}");
        let Some(e) = crate::new_effect(&id, &json!({"version": 0})) else { panic!("{id}") };
        assert_eq!(e.params["version"], json!(0), "{id}");
        assert!(crate::merged_params(&id, &json!({"bend": 20})).get("version").is_none(), "{id}");
    }
    let Some(e) = crate::new_effect("distort.twist", &json!({})) else { panic!("twist") };
    assert!(e.params.get("version").is_none());
}

#[test]
fn transform_copies_and_move() {
    let out = run("distort.transform", json!({"moveH": 20, "copies": 3}), &square());
    assert_eq!(out.subpaths.len(), 4);
    // The square, then three copies, each 20 to the right of the one before.
    for (k, copy) in out.subpaths.iter().enumerate() {
        let want = square().transformed(Affine::translate((20.0 * k as f64, 0.0)));
        assert_eq!(copy.closed, want.subpaths[0].closed, "copy {k}");
        let (got, want) = (&copy.anchors, &want.subpaths[0].anchors);
        assert_eq!(got.len(), want.len(), "copy {k}: {got:?}");
        for (a, b) in got.iter().zip(want) {
            let off = [(a.p, b.p), (a.h_in, b.h_in), (a.h_out, b.h_out)].map(|(got, want)| got.distance(want));
            assert!(off.iter().all(|&d| d < 1e-9), "copy {k}: {a:?} is not {b:?}");
        }
    }
    let r = run("distort.transform", json!({"scaleH": 50, "scaleV": 50}), &square()).bounds().unwrap();
    assert!(close(r.width(), 50.0, 1e-9) && close(r.center().x, 50.0, 1e-9));
    let f = run("distort.transform", json!({"reflectX": true, "moveV": 5}), &square()).bounds().unwrap();
    assert!(close(f.y0, 5.0, 1e-9));
}

#[test]
fn transform_scales_and_rotates_about_its_reference_point() {
    // Bottom right (8) stays put while the square halves; the top left (0) while it rotates.
    let r = run("distort.transform", json!({"scaleH": 50, "scaleV": 50, "reference": 8}), &square()).bounds().unwrap();
    assert!(close(r.x0, 50.0, 1e-9) && close(r.y0, 50.0, 1e-9) && close(r.x1, 100.0, 1e-9) && close(r.y1, 100.0, 1e-9), "{r:?}");
    let r = run("distort.transform", json!({"rotate": 90, "reference": 0}), &square()).bounds().unwrap();
    assert!(close(r.x0, 0.0, 1e-9) && close(r.x1, 100.0, 1e-9) && close(r.y0, -100.0, 1e-9) && close(r.y1, 0.0, 1e-9), "{r:?}");
    // Reflect X about the right edge's middle (5): a mirrored copy beside the original.
    let out = run("distort.transform", json!({"reflectX": true, "reference": 5, "copies": 1}), &square());
    assert_eq!(out.bounds().map(|b| (b.x0.round(), b.x1.round())), Some((0.0, 200.0)));
    // A point off the grid clamps to it.
    assert_eq!(run("distort.transform", json!({"scaleH": 50, "reference": 99}), &square()).bounds().map(|b| b.x0), Some(50.0));
}

#[test]
fn random_transform_is_stable_per_object_and_within_the_values() {
    let b = Rect::new(0.0, 0.0, 100.0, 100.0);
    let bounds = |params: Value, seed| {
        apply_geometry_with(&[fx("distort.transform", params)], &square(), b, &GeomContext { seed, ..Default::default() }).bounds().unwrap()
    };
    let random = |seed| bounds(json!({"scaleH": 50, "moveH": 40, "random": true}), seed);
    let first = random(7);
    assert_eq!(random(7), first, "the same object always gets the same result");
    assert_ne!(random(8), first, "another object varies its own way");
    for seed in 0..50 {
        let r = random(seed);
        // Scale between 100 % and 50 %, move between 0 and 40 pt.
        assert!(r.width() >= 50.0 - 1e-9 && r.width() <= 100.0 + 1e-9, "{r:?}");
        assert!(r.center().x >= 50.0 - 1e-9 && r.center().x <= 90.0 + 1e-9, "{r:?}");
    }
    // Without Random the values apply in full whatever the seed.
    let r = bounds(json!({"scaleH": 50, "moveH": 40}), 3);
    assert!(close(r.width(), 50.0, 1e-9) && close(r.center().x, 90.0, 1e-9), "{r:?}");
}

/// #1705: stacked Transform effects multiply their copies; the anchors they make are bounded,
/// whatever each one's count.
#[test]
fn stacked_transform_copies_stay_within_the_anchor_budget() {
    let p = json!({"copies": 1000});
    let b = square().bounds().unwrap();
    let mut path = square();
    let mut counts = vec![];
    for _ in 0..3 {
        path = crate::distort::transform_within(&path, b, &p, 0, 100, false);
        counts.push(path.anchor_count());
    }
    assert_eq!(counts, [100, 100, 100], "25 squares, then no room for a copy of them");
    // Within the budget every copy is made, and the effect's own budget takes a thousand copies.
    assert_eq!(crate::distort::transform_within(&square(), b, &json!({"copies": 24}), 0, 100, false).subpaths.len(), 25);
    assert_eq!(run("distort.transform", p, &square()).subpaths.len(), 1001);
}

/// #2042: stacked Transform effects multiply their image copies as they do their anchors; the
/// image nodes they make are bounded, whatever each one's count.
#[test]
fn stacked_transform_copies_stay_within_the_image_budget() {
    use std::sync::Arc;

    use vectorcraft_doc::{ImageObject, NodeId};
    let id = NodeId(9);
    let image = || {
        Node::new(
            id,
            NodeKind::Image(Box::new(ImageObject {
                key: "k".into(),
                width: 40,
                height: 40,
                xf: Affine::translate((10.0, 0.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        )
    };
    let count = |art: &Node| {
        let mut xs = vec![];
        image_xs(art, &mut xs);
        xs.len()
    };
    let m = Affine::translate((70.0, 0.0));
    let mut art = Node::group(id, vec![Arc::new(image())]);
    let mut counts = vec![];
    for _ in 0..3 {
        crate::reshape::transform_placed_within(&mut art, m, 1000, 100);
        counts.push(count(&art));
    }
    // The art's group, the group of the copies and 98 images.
    assert_eq!(counts, [98, 98, 98], "97 copies, then no room for a copy of them");
    // Within the budget every copy is made, and the effect's own budget takes a thousand copies.
    let mut art = Node::group(id, vec![Arc::new(image())]);
    crate::reshape::transform_placed_within(&mut art, m, 24, 100);
    assert_eq!(count(&art), 25);
    let mut g = Node::group(id, vec![Arc::new(image())]);
    g.appearance.effects.push(fx("distort.transform", json!({"moveH": 70, "copies": 1000})));
    assert_eq!(count(&evaluate_container(None, &g).unwrap()), 1001);
}

/// The art of an image's linked opacity mask is moved only for the copies that there is room for.
#[test]
fn the_mask_of_an_image_is_not_copied_without_room() {
    use std::sync::Arc;

    use vectorcraft_doc::live::{CopiesMade, with_copy_room};
    use vectorcraft_doc::{Appearance, NodeId, OpacityMask};

    use crate::distort::MASKS_MOVED;
    let mut image = (*warp_test_image(1)).clone();
    let mask = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default_art());
    image.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
    let copied = |room: usize| {
        let mut art = Node::group(NodeId(9), vec![Arc::new(image.clone())]);
        MASKS_MOVED.set(0);
        let ((), made) = with_copy_room(room, || crate::reshape::transform_placed_within(&mut art, Affine::translate((70.0, 0.0)), 3, 100));
        let mut xs = vec![];
        image_xs(&art, &mut xs);
        (xs.len(), MASKS_MOVED.get(), made)
    };
    // Each copy holds the 4 anchors of the mask.
    assert_eq!(copied(12), (4, 3, CopiesMade { copied: true, cut: false }));
    // GUARDS: the mask of the copy that was then refused was moved as well.
    assert_eq!(copied(4), (2, 1, CopiesMade { copied: true, cut: true }));
    assert_eq!(copied(0), (1, 0, CopiesMade { copied: false, cut: true }));
}

/// A 40 × 40 px image placed at (0, 0) at one point a pixel, with id `id`.
pub(crate) fn warp_test_image(id: u64) -> std::sync::Arc<Node> {
    use vectorcraft_doc::{ImageObject, NodeId};
    let im = ImageObject { key: "k".into(), width: 40, height: 40, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    std::sync::Arc::new(Node::new(NodeId(id), NodeKind::Image(Box::new(im))))
}

/// [`warp_test_image`] with its top right corner moved out.
pub(crate) fn distorted_warp_test_image(id: u64) -> std::sync::Arc<Node> {
    let mut image = (*warp_test_image(id)).clone();
    let corners = [(0.0, 0.0), (50.0, 0.0), (40.0, 40.0), (0.0, 40.0)];
    image.extras_mut().image_quad = Some(Box::new(corners.map(|(x, y)| Point::new(x, y))));
    std::sync::Arc::new(image)
}

/// A square path under the image of [`warp_test_image`].
fn warp_test_square(id: u64) -> std::sync::Arc<Node> {
    let path = shapes::rectangle(Rect::new(0.0, 60.0, 40.0, 100.0));
    std::sync::Arc::new(Node::path(vectorcraft_doc::NodeId(id), path, vectorcraft_doc::Appearance::default()))
}

/// How many images `art` holds, and the keys they have.
fn warp_test_images(art: &Node) -> (usize, std::collections::BTreeSet<String>) {
    let (mut n, mut keys) = (0, std::collections::BTreeSet::new());
    art.walk(&mut |c| {
        if let NodeKind::Image(im) = &c.kind {
            n += 1;
            keys.insert(im.key.clone());
        }
    });
    (n, keys)
}

#[test]
fn warped_images_stay_within_the_object_budget() {
    use std::rc::Rc;
    use std::sync::Arc;

    use vectorcraft_doc::NodeId;
    let lift: crate::reshape::WarpMap = Rc::new(|p: Point| Point::new(p.x, p.y - p.x * 0.1));
    let cost = vectorcraft_doc::live::mesh_warp_cost(crate::reshape::WARP_IMAGE_CELLS);
    let none = std::collections::HashSet::new();
    let k = || std::collections::BTreeSet::from(["k".to_string()]);
    let warp = |art: &mut Node, warps: usize| {
        let mut warped = crate::reshape::WarpedImages::new();
        for _ in 0..warps {
            crate::reshape::mark_warped_images(art, &lift, &none, false, &mut 0, &mut warped);
        }
        warped
    };
    // The art has room for one image's pieces only: neither image is cut, and each gets its own
    // key back.
    let mut art = Node::group(NodeId(1), vec![warp_test_image(2), warp_test_image(3)]);
    let warped = warp(&mut art, 1);
    let max = art.count() + cost;
    assert!(!crate::reshape::cut_warped_images_within(&mut art, &warped, max));
    assert_eq!(warp_test_images(&art), (2, k()));
    // With room for both, each is cut into 200 pieces once, however many warps it took.
    let mut art = Node::group(NodeId(1), vec![warp_test_image(2), warp_test_image(3)]);
    let warped = warp(&mut art, 3);
    let max = art.count() + 2 * cost;
    assert!(crate::reshape::cut_warped_images_within(&mut art, &warped, max));
    assert_eq!(warp_test_images(&art), (400, k()));
    // A limit on the work takes the pieces of both before they are made, or refuses them.
    for (room, images) in [(2 * cost - 1, 2), (2 * cost, 400)] {
        let mut art = Node::group(NodeId(1), vec![warp_test_image(2), warp_test_image(3)]);
        let warped = warp(&mut art, 1);
        let mut left = room;
        let cut = || (crate::reshape::cut_warped_images_within(&mut art, &warped, usize::MAX), 0);
        let made = vectorcraft_doc::live::with_inner_placement_work(&mut left, cut);
        assert_eq!(made, (images == 400).then_some((true, 0)), "room for {room} objects");
        assert_eq!(warp_test_images(&art), (images, k()), "room for {room} objects");
        assert!(images == 2 || left == 0, "{left} of {room} objects left");
    }
    // An image squashed to no height is not cut, so it takes no room from the image beside it:
    // undistorted and squashed between two warps, or distorted and squashed after one.
    for (distorted, after) in [(false, true), (true, false)] {
        let squashed = if distorted { distorted_warp_test_image(2) } else { warp_test_image(2) };
        let mut art = Node::group(NodeId(1), vec![squashed, warp_test_image(3)]);
        let mut warped = warp(&mut art, 1);
        if let Some(NodeKind::Image(im)) = art.children_mut().map(|c| &mut Arc::make_mut(&mut c[0]).kind) {
            im.xf = Affine::scale_non_uniform(1.0, 0.0) * im.xf;
        }
        if after {
            crate::reshape::mark_warped_images(&mut art, &lift, &none, false, &mut 0, &mut warped);
        }
        let mut left = cost;
        let max = art.count() + cost;
        let cut = || (crate::reshape::cut_warped_images_within(&mut art, &warped, max), 0);
        let made = vectorcraft_doc::live::with_inner_placement_work(&mut left, cut);
        assert_eq!((made, left), (Some((true, 0)), 0), "distorted: {distorted}");
        assert_eq!(warp_test_images(&art), (201, k()), "distorted: {distorted}");
    }
    // A distorted image that a Warp bends and a Transform then flattens is not cut. A limit without
    // room to measure it bent still refuses the art, as the Transform is placed by those bounds.
    let (arc, flat) = (fx("warp.arc", json!({"bend": 50})), fx("distort.transform", json!({"scaleV": 0})));
    let run = || {
        let mut art = Node::group(NodeId(1), vec![distorted_warp_test_image(2), warp_test_square(3)]);
        crate::reshape::reshape_leaves_within(&mut art, &[&arc, &flat], Budget::EFFECTS, None);
        (art.children().and_then(|c| c[1].geometric_bounds()), 0)
    };
    let placed = run();
    for (mut left, room) in [(cost - 1, false), (2 * cost, true)] {
        assert_eq!(vectorcraft_doc::live::with_inner_placement_work(&mut left, run), room.then_some(placed), "room to measure: {room}");
    }
    // Images clipped by their frames: the second frame (the second path) kept its shape, so its
    // image stays whole, and the first is cut. The third's frame is a group of two paths, the
    // second of them kept, with an image after them, and its image sits in a group of its own:
    // both stay whole too.
    let frame = |id: u64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Default::default()));
    let clip_group = |id: u64, children: Vec<Arc<Node>>| Arc::new(Node::new(NodeId(id), NodeKind::Group { children, clip: true }));
    let nested = clip_group(
        4,
        vec![
            Arc::new(Node::group(NodeId(4), vec![frame(4), frame(4), warp_test_image(5)])),
            Arc::new(Node::group(NodeId(4), vec![warp_test_image(4)])),
        ],
    );
    let mut art =
        Node::group(NodeId(1), vec![clip_group(2, vec![frame(2), warp_test_image(2)]), clip_group(3, vec![frame(3), warp_test_image(3)]), nested]);
    let (mut at, mut warped) = (0, crate::reshape::WarpedImages::new());
    crate::reshape::mark_warped_images(&mut art, &lift, &std::collections::HashSet::from([1, 3]), false, &mut at, &mut warped);
    assert_eq!(at, 4);
    crate::reshape::cut_warped_images_within(&mut art, &warped, usize::MAX);
    assert_eq!(warp_test_images(&art), (203, k()));
}

/// A projected type node for tests that supply its outline art directly.
fn projected_type_for_warp() -> Node {
    use vectorcraft_doc::{NodeId, PerspectiveAttachment, text::TextObject};
    let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "A", Default::default()))));
    let mut attachment = PerspectiveAttachment::new("right", 0.0);
    attachment.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
    n.extras_mut().perspective = Some(Box::new(attachment));
    n
}

/// Supplied bitmap glyphs can all fit as Transform copies yet exceed the mesh-warp budget.
#[test]
fn checked_type_outlines_refuse_warped_bitmap_copies_over_budget() {
    // With a shadow before the Transform effect, each copy carries it.
    for before in [vec![], vec![fx("stylize.dropShadow", json!({}))]] {
        let shadows = before.len();
        let mut type_node = projected_type_for_warp();
        let outlines = Node::group(type_node.id, (2..6).map(warp_test_image).collect());
        type_node.appearance.effects = before;
        type_node.appearance.effects.push(fx("distort.transform", json!({"copies": 1000, "moveH": 1})));
        assert!(reshape_type_checked(None, &type_node, &outlines).is_some(), "{shadows} shadows: the copies alone fit");
        type_node.appearance.effects.push(fx("warp.arc", json!({"bend": 50})));
        assert!(reshape_type_checked(None, &type_node, &outlines).is_none(), "{shadows} shadows: the mesh pieces do not fit");
    }
}

/// A Warp refused because a supplied image has a linked mask is incomplete too.
#[test]
fn checked_type_outlines_refuse_warp_that_leaves_a_linked_mask() {
    let mut type_node = projected_type_for_warp();
    let mut image = (*warp_test_image(2)).clone();
    let mask = Node::path(image.id, square(), Appearance::default());
    image.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    let outlines = Node::group(type_node.id, vec![std::sync::Arc::new(image)]);
    type_node.appearance.effects.push(fx("warp.arc", json!({"bend": 50})));
    assert!(reshape_type_checked(None, &type_node, &outlines).is_none());
}

/// An Outline Stroke effect whose stroke is too complex to outline completely is incomplete too.
#[test]
fn checked_type_outlines_refuse_a_stroke_too_complex_to_outline() {
    use vectorcraft_doc::WidthProfile;
    use vectorcraft_doc::color::{Color, Paint};
    for (subpaths, fits) in [(1, true), (2048, false)] {
        let mut type_node = projected_type_for_warp();
        let mut path = craft_geom::BezPath::new();
        for _ in 0..subpaths {
            path.move_to((0.0, 0.0));
            path.line_to((1.0, 0.0));
            path.line_to((1.0, 1.0));
        }
        let mut letter = Node::path(type_node.id, PathData::from_bezpath(&path), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0));
        letter.appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        let outlines = Node::group(type_node.id, vec![std::sync::Arc::new(letter)]);
        type_node.appearance.effects.push(fx("path.outlineStroke", json!({})));
        assert_eq!(reshape_type_checked(None, &type_node, &outlines).is_some(), fits, "{subpaths} subpaths");
    }
}

/// Bitmap-only outlines have no path on which a missing plug-in run could report failure.
#[test]
fn checked_bitmap_type_outlines_refuse_a_missing_plugin() {
    let mut type_node = projected_type_for_warp();
    let outlines = Node::group(type_node.id, vec![warp_test_image(2)]);
    type_node.appearance.effects.push(fx("plugin.test.effects.absentbitmap", json!({})));
    assert!(reshape_type_checked(None, &type_node, &outlines).is_none());
}

/// An image key from the document that looks like a key of the table is not read as one, and a
/// hidden image stays out of the bounds the later effects take, as it does before it is warped.
#[test]
fn warped_images_keep_document_keys_and_hidden_images_apart() {
    use std::rc::Rc;
    use std::sync::Arc;

    use vectorcraft_doc::NodeId;
    let lift: crate::reshape::WarpMap = Rc::new(|p: Point| Point::new(p.x, p.y - p.x * 0.1));
    let none = std::collections::HashSet::new();
    let mut warped = crate::reshape::WarpedImages::new();
    let lookalike = format!("{}0", warped.prefix());
    let mut b = (*warp_test_image(3)).clone();
    if let NodeKind::Image(im) = &mut b.kind {
        im.key = lookalike.clone();
    }
    let mut art = Node::group(NodeId(1), vec![warp_test_image(2), Arc::new(b)]);
    warped.reserve(&art);
    crate::reshape::mark_warped_images(&mut art, &lift, &none, false, &mut 0, &mut warped);
    crate::reshape::cut_warped_images_within(&mut art, &warped, usize::MAX);
    assert_eq!(warp_test_images(&art), (400, std::collections::BTreeSet::from(["k".to_string(), lookalike])));
    // A layer of a 10 × 10 square and a hidden 40 × 40 image: the warped image is not measured.
    let square = Arc::new(Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default()));
    let mut hidden = (*warp_test_image(5)).clone();
    hidden.visible = false;
    let mut layer = Node::layer(NodeId(6), "Layer 1", vectorcraft_doc::LayerColor::Preset(0));
    if let Some(children) = layer.children_mut() {
        *children = vec![square, Arc::new(hidden)];
    }
    let before = layer.geometric_bounds();
    let mut warped = crate::reshape::WarpedImages::new();
    warped.reserve(&layer);
    crate::reshape::mark_warped_images(&mut layer, &lift, &none, false, &mut 0, &mut warped);
    assert_eq!(warped.bounds(None, &layer), before);
    // A shown image is measured by the pieces it is cut into.
    let mut art = Node::group(NodeId(1), vec![warp_test_image(2)]);
    let mut warped = crate::reshape::WarpedImages::new();
    warped.reserve(&art);
    crate::reshape::mark_warped_images(&mut art, &lift, &none, false, &mut 0, &mut warped);
    let measured = warped.bounds(None, &art);
    crate::reshape::cut_warped_images_within(&mut art, &warped, usize::MAX);
    assert_eq!(measured, art.geometric_bounds());
    assert!(measured.is_some_and(|b| b.y0 < -3.9), "{measured:?}");
    // An image placed at a tiny scale (a placement with a tiny determinant) is cut too; one placed
    // with no area is not.
    for (scale, pieces) in [(1e-7, 200), (0.0, 1)] {
        let mut image = (*warp_test_image(2)).clone();
        if let NodeKind::Image(im) = &mut image.kind {
            im.xf = Affine::scale(scale);
        }
        let mut art = Node::group(NodeId(1), vec![Arc::new(image)]);
        let mut warped = crate::reshape::WarpedImages::new();
        crate::reshape::mark_warped_images(&mut art, &lift, &none, false, &mut 0, &mut warped);
        crate::reshape::cut_warped_images_within(&mut art, &warped, usize::MAX);
        assert_eq!(warp_test_images(&art).0, pieces, "{scale}");
    }
}

/// A distorted image that a later effect leaves with no area after its warp is not cut, and its
/// corners stay finite.
#[test]
fn a_distorted_image_left_with_no_area_after_its_warp_keeps_finite_corners() {
    use std::rc::Rc;
    use std::sync::Arc;

    use vectorcraft_doc::NodeId;
    let lift: crate::reshape::WarpMap = Rc::new(|p: Point| Point::new(p.x, p.y - p.x * 0.1));
    let mut image = (*warp_test_image(2)).clone();
    image.set_image_corners([(10.0, 0.0), (30.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y))).unwrap();
    let mut art = Node::group(NodeId(1), vec![Arc::new(image)]);
    let mut warped = crate::reshape::WarpedImages::new();
    warped.reserve(&art);
    crate::reshape::mark_warped_images(&mut art, &lift, &std::collections::HashSet::new(), false, &mut 0, &mut warped);
    // A later effect squeezes the placement flat.
    if let Some(c) = art.children_mut()
        && let NodeKind::Image(im) = &mut Arc::make_mut(&mut c[0]).kind
    {
        im.xf = Affine::scale_non_uniform(1.0, 0.0);
    }
    crate::reshape::cut_warped_images_within(&mut art, &warped, usize::MAX);
    let mut finite = true;
    art.walk(&mut |c| {
        if let Some(q) = c.extras().image_quad.as_deref() {
            finite &= q.iter().all(|p| p.x.is_finite() && p.y.is_finite());
        }
    });
    assert!(finite);
    assert_eq!(warp_test_images(&art).0, 1, "not cut");
}

/// An image whose frame keeps its shape because the warp would pass the anchor budget keeps its
/// pixels as they are; within the budget, both bend.
#[test]
fn an_image_whose_frame_passes_the_budget_stays_whole() {
    use std::sync::Arc;

    use vectorcraft_doc::NodeId;
    let clipped = || {
        let mut frame = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default());
        if let NodeKind::Path { clipping, .. } = &mut frame.kind {
            *clipping = true;
        }
        Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(frame), warp_test_image(1)], clip: true })
    };
    let arc = fx("warp.arc", json!({"bend": 50, "version": 1}));
    let k = || std::collections::BTreeSet::from(["k".to_string()]);
    let mut art = clipped();
    crate::reshape::reshape_leaves_within(&mut art, &[&arc], Budget { anchors: 0, lines: 0 }, None);
    assert_eq!(art.children().and_then(|c| c.first()).and_then(|c| c.path_data()).map(|p| p.anchor_count()), Some(4));
    assert_eq!(warp_test_images(&art), (1, k()));
    let mut art = clipped();
    crate::reshape::reshape_leaves_within(&mut art, &[&arc], Budget::EFFECTS, None);
    assert!(art.children().and_then(|c| c.first()).and_then(|c| c.path_data()).is_some_and(|p| p.anchor_count() > 4));
    assert_eq!(warp_test_images(&art), (200, k()));
}

/// The first image under `n` (the first piece of a cut image).
fn first_image(n: &Node) -> Option<vectorcraft_doc::ImageObject> {
    let mut first = None;
    n.walk(&mut |c| {
        if first.is_none()
            && let NodeKind::Image(im) = &c.kind
        {
            first = Some((**im).clone());
        }
    });
    first
}

#[test]
fn effects_after_a_warp_reshape_an_images_frame_and_not_its_pieces() {
    let image = |effects: Vec<Effect>| {
        let mut n = (*warp_test_image(1)).clone();
        n.appearance.effects = effects;
        n
    };
    // Each piece's clipping path, and the image's frame (the outer clip group's clipping path).
    let clips = |art: &Node| {
        let (mut pieces, mut frame) = (vec![], None);
        art.walk(&mut |c| {
            if let NodeKind::Group { children, clip: true } = &c.kind
                && let Some(path) = children.first().and_then(|p| p.path_data())
            {
                if matches!(children.get(1).map(|i| &i.kind), Some(NodeKind::Image(_))) && path.anchor_count() == 3 {
                    pieces.push(path.anchor_count());
                } else if frame.is_none() {
                    frame = Some(path.anchor_count());
                }
            }
        });
        (pieces, frame)
    };
    let arc = fx("warp.arc", json!({"bend": 50, "version": 1}));
    for after in [
        fx("distort.roughen", json!({"size": 5, "detail": 10})),
        fx("stylize.roundCorners", json!({"radius": 5})),
        fx("path.offsetPath", json!({"offset": -2})),
    ] {
        let art = crate::reshape::reshape(None, &image(vec![arc.clone(), after.clone()]), None).unwrap();
        let (pieces, frame) = clips(&art);
        assert_eq!(pieces.len(), 200, "{}", after.id);
        assert!(frame.is_some_and(|n| n > 4), "{}: {frame:?}", after.id);
        assert_eq!(warp_test_images(&art), (200, std::collections::BTreeSet::from(["k".to_string()])), "{}", after.id);
    }
    // Two warps cut the image once, through both maps; a Transform after them moves the pieces.
    let flag = fx("warp.flag", json!({"bend": 30, "version": 1}));
    let mv = fx("distort.transform", json!({"moveH": 100, "moveV": 0}));
    let art = crate::reshape::reshape(None, &image(vec![arc.clone(), flag.clone()]), None).unwrap();
    assert_eq!(warp_test_images(&art).0, 200);
    let moved = crate::reshape::reshape(None, &image(vec![arc.clone(), flag.clone(), mv]), None).unwrap();
    assert_eq!(warp_test_images(&moved).0, 200);
    let box1 = Rect::new(0.0, 0.0, 40.0, 40.0);
    let f1 = crate::warp::warp_map(box1, crate::warp::WarpStyle::Arc, &merged_params("warp.arc", &arc.params));
    // The flag bends the box the arc leaves, which the arc's frame measures.
    let box2 = crate::reshape::reshape(None, &image(vec![arc.clone()]), None).unwrap().geometric_bounds().unwrap();
    let f2 = crate::warp::warp_map(box2, crate::warp::WarpStyle::Flag, &merged_params("warp.flag", &flag.params));
    // The first piece's corners: the pixels (0, 0), (4, 0) and (4, 4).
    for (art, by) in [(&art, 0.0), (&moved, 100.0)] {
        let piece = first_image(art).unwrap();
        for p in [Point::new(0.0, 0.0), Point::new(4.0, 0.0), Point::new(4.0, 4.0)] {
            let want = f2(f1(p)) + craft_geom::Vec2::new(by, 0.0);
            assert!((piece.xf * p).distance(want) < 1e-6, "{p:?}: {:?} {want:?}", piece.xf * p);
        }
    }
}

/// The pieces an image's own Warp cuts it into take the effects of the group around it after that
/// Warp: a Warp or Transform effect moves the corners of each piece, and the other effects leave the
/// pieces as they are and reshape the image's frame.
#[test]
fn a_groups_effects_move_the_pieces_of_an_image_warped_by_its_own() {
    use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
    let doc = Document::new(200.0, 200.0);
    let arc = fx("warp.arc", json!({"bend": 50, "version": 1}));
    let mut image = (*warp_test_image(1)).clone();
    image.appearance.effects = vec![arc.clone()];
    let in_group = |e: &Effect| {
        let mut g = Node::group(NodeId(10), vec![std::sync::Arc::new(image.clone())]);
        g.appearance.effects = vec![e.clone()];
        crate::evaluate_container(Some(&doc), &g).unwrap()
    };
    let f1 = crate::warp::warp_map(Rect::new(0.0, 0.0, 40.0, 40.0), crate::warp::WarpStyle::Arc, &merged_params("warp.arc", &arc.params));
    let bounds = crate::reshape::reshape(None, &image, None).unwrap().geometric_bounds().unwrap();
    let flag = fx("warp.flag", json!({"bend": 30, "version": 1}));
    let f2 = crate::warp::warp_map(bounds, crate::warp::WarpStyle::Flag, &merged_params("warp.flag", &flag.params));
    let moved = |p: Point| p + craft_geom::Vec2::new(100.0, 0.0);
    let stays = |p: Point| p;
    let cases: [(Effect, &dyn Fn(Point) -> Point); 4] = [
        (flag, &f2),
        (fx("distort.transform", json!({"moveH": 100})), &moved),
        (fx("path.offsetPath", json!({"offset": -2})), &stays),
        (fx("distort.roughen", json!({"size": 5, "detail": 10})), &stays),
    ];
    for (e, f) in cases {
        let art = in_group(&e);
        let mut pieces = vec![];
        art.walk(&mut |c| pieces.extend(vectorcraft_doc::live::warp_piece_corners(c).zip(c.warp_piece_image().cloned())));
        assert_eq!(pieces.len(), 200, "{}: the image is cut once", e.id);
        // Two pieces a cell of 4 by 4 pixels, by rows: the image of each stands where the maps take the
        // pixels at its corners, and its triangle reaches at most half a point past them.
        for (at, (corners, piece)) in pieces.iter().enumerate() {
            let (x, y) = (4.0 * (at / 2 % 10) as f64, 4.0 * (at / 20) as f64);
            let pixels = if at % 2 == 0 { [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0)] } else { [(0.0, 0.0), (4.0, 4.0), (0.0, 4.0)] };
            let NodeKind::Image(piece) = &piece.kind else { panic!("{}: an image", e.id) };
            for (corner, (dx, dy)) in corners.iter().zip(pixels) {
                let p = Point::new(x + dx, y + dy);
                let want = f(f1(p));
                assert!((piece.xf * p).distance(want) < 1e-6, "{} piece {at}: {:?} {want:?}", e.id, piece.xf * p);
                assert!(corner.distance(want) < 0.5 + 1e-6, "{} piece {at}: {corner:?} {want:?}", e.id);
            }
        }
    }
    let copied = in_group(&fx("distort.transform", json!({"moveH": 100, "copies": 2})));
    assert_eq!(warp_test_images(&copied).0, 600, "each copy has the pieces");
}

/// A warp with no version (VectorCraft's earlier map) bends an image's pixels with that map, as it
/// bends the frame.
#[test]
fn an_images_pixels_take_the_map_their_warps_version_names() {
    for version in [json!(null), json!(0), json!(1)] {
        let mut params = json!({"bend": 50});
        if !version.is_null() {
            params["version"] = version.clone();
        }
        let mut n = (*warp_test_image(1)).clone();
        n.appearance.effects = vec![fx("warp.arc", params.clone())];
        let art = crate::reshape::reshape(None, &n, None).unwrap();
        let f = crate::warp::warp_map(Rect::new(0.0, 0.0, 40.0, 40.0), crate::warp::WarpStyle::Arc, &merged_params("warp.arc", &params));
        let piece = first_image(&art).unwrap();
        for p in [Point::new(0.0, 0.0), Point::new(4.0, 0.0), Point::new(4.0, 4.0)] {
            assert!((piece.xf * p).distance(f(p)) < 1e-6, "{version}: {p:?}");
        }
        // The frame has an anchor where the map takes each corner.
        let frame = art.children().and_then(|c| c.first()).and_then(|c| c.path_data()).unwrap();
        for corner in [Point::new(0.0, 0.0), Point::new(40.0, 0.0), Point::new(40.0, 40.0), Point::new(0.0, 40.0)] {
            let near = frame.subpaths.iter().flat_map(|s| &s.anchors).any(|a| a.p.distance(f(corner)) < 1e-6);
            assert!(near, "{version}: {corner:?}");
        }
    }
}

/// Under a group's Warp effect, a nested group's own placed gradient follows the nested group's
/// bounds to where its image's pieces draw them.
#[test]
fn a_nested_groups_gradient_follows_its_warped_image() {
    use std::sync::Arc;

    use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, NodeId};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let geom = GradientGeom { start: (5.0, 20.0).into(), end: (35.0, 20.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }));
    let mut inner = Node::group(NodeId(5), vec![warp_test_image(1)]);
    inner.appearance.items.push(AppearanceItem::Fill(FillLayer::new(placed)));
    let square = Node::path(NodeId(2), shapes::rectangle(Rect::new(60.0, 0.0, 100.0, 40.0)), Appearance::default());
    let mut g = Node::group(NodeId(10), vec![Arc::new(inner), Arc::new(square)]);
    g.appearance.effects.push(fx("warp.arc", json!({"bend": 50, "version": 1})));
    let art = crate::group::evaluate_container(None, &g).unwrap();
    assert_eq!(warp_test_images(&art).0, 200);
    let (from, mut to) = (Rect::new(0.0, 0.0, 40.0, 40.0), None);
    art.walk(&mut |c| {
        if c.id == NodeId(5) && to.is_none() {
            to = c.geometric_bounds();
        }
    });
    let to = to.unwrap();
    assert!(to.y0 < from.y0 - 1.0, "the pieces draw the image bent: {to:?}");
    let follow = |p: Point| Point::new(to.x0 + (p.x - from.x0) / from.width() * to.width(), to.y0 + (p.y - from.y0) / from.height() * to.height());
    let mut checked = 0;
    art.walk(&mut |c| {
        if c.id != NodeId(5) {
            return;
        }
        for item in &c.appearance.items {
            let Paint::Gradient(gp) = item.paint() else { continue };
            let got = gp.geom.unwrap();
            assert!(got.start.distance(follow(geom.start)) < 1e-6 && got.end.distance(follow(geom.end)) < 1e-6, "{got:?} in {to:?}");
            checked += 1;
        }
    });
    assert!(checked > 0);
}

/// An image under a geometry effect other than a Warp draws as the image does: colorized by
/// a grayscale image's fill color, overprinting as it does, and smoothed or not.
#[test]
fn an_image_under_a_geometry_effect_keeps_its_color_and_smoothing() {
    let mut n = (*warp_test_image(1)).clone();
    n.appearance.effects = vec![fx("distort.roughen", json!({"size": 5, "detail": 10}))];
    n.extras_mut().colorize = Some(Box::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0))));
    n.extras_mut().colorize_overprint = true;
    n.extras_mut().pixelated = true;
    let art = crate::reshape::reshape(None, &n, None).unwrap();
    let mut seen = vec![];
    art.walk(&mut |c| {
        if matches!(c.kind, NodeKind::Image(_)) {
            seen.push((c.extras().colorize.clone(), c.colorize_overprints(), c.extras().pixelated));
        }
    });
    assert_eq!(seen, vec![(n.extras().colorize.clone(), true, true)]);
}

/// Standard base64 of `bytes`, with padding: the form a live effect gives its overlay's data in.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0_u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            let sextet = ((n >> (18 - 6 * i)) & 63) as usize;
            out.push(if i <= chunk.len() { char::from(ALPHABET[sextet]) } else { '=' });
        }
    }
    out
}

/// A live effect's overlay shows only with its geometry. Geometry past the chain's budget is left
/// out, as drawing leaves it out, and the canvas then shows no overlay for it (#3807's review).
#[test]
fn an_overlay_is_left_out_with_geometry_past_the_budget() {
    use vectorcraft_plugins::overlay::{FORMAT, Line, Overlay};
    const ID: &str = "test.effects.overlay.budget";
    let overlay = Overlay { lines: vec![Line { color: [0, 0, 255, 255], width: 2.0, points: vec![[1.0, 1.0], [9.0, 9.0]] }] };
    // The plug-in answers any path with one of 8 anchors, and shows a line.
    let corners: Vec<Point> = (0..8).map(|i| Point::new(f64::from(i), f64::from(i % 2) * 5.0)).collect();
    let eight = PathData::single(SubPath::polyline(&corners, true));
    let output = json!({"objects": [{"path": eight}], "overlay": {"format": FORMAT, "data": base64(&overlay.encode())}});
    install_showing(ID, &output);
    let effects = [fx(&vectorcraft_plugins::effect::effect_id(ID), json!({}))];
    let square = PathData::single(SubPath::polyline(&[(0.0, 0.0), (9.0, 0.0), (9.0, 9.0), (0.0, 9.0)].map(|(x, y)| Point::new(x, y)), true));
    let (bounds, ctx) = (square.bounds().unwrap(), GeomContext::default());
    let shown = |budget: Budget| {
        let mut overlays = Vec::new();
        let path = crate::geometry::chain(&effects, &square, bounds, &ctx, budget, (None, Some((&mut overlays, &mut Steps::default())), None));
        (path, overlays.iter().map(|o| (**o).clone()).collect::<Vec<Overlay>>())
    };
    // Drawing runs the plug-in, which leaves its result in the cache the canvas reads.
    assert_eq!(within(&effects, &square, Budget::EFFECTS), eight, "the plug-in's geometry, within the budget");
    assert_eq!(shown(Budget::EFFECTS), (Some(eight.clone()), vec![overlay.clone()]), "the geometry fits: its overlay shows");
    // A budget of the square's own 4 anchors: the plug-in's 8 don't fit, and the square stays.
    let tight = Budget { anchors: 4, lines: usize::MAX };
    assert_eq!(within(&effects, &square, tight), square, "drawing leaves the geometry out");
    assert_eq!(shown(tight), (Some(square.clone()), vec![]), "and the canvas shows no overlay for it");
    vectorcraft_plugins::registry::remove(ID);
}

/// Installs live-effect plug-in `id` at the level that shows overlays, answering any run with
/// `output`.
fn install_showing(id: &str, output: &Value) {
    let manifest = vectorcraft_plugins::wat::showing_effect(id);
    let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &output.to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
}

/// While a plug-in's result isn't in its cache, looking for an object's overlays again (when the
/// cache changes) repeats only the plug-in's lookup: the Offset Path before it ran once, and its
/// result comes from the object's steps. Without them it runs on every look (#3807's review).
#[test]
fn looking_again_repeats_only_the_plug_in_lookup() {
    use vectorcraft_plugins::overlay::{FORMAT, Line, Overlay};
    const ID: &str = "test.effects.overlay.steps";
    let overlay = Overlay { lines: vec![Line { color: [0, 0, 255, 255], width: 0.0, points: vec![[1.0, 1.0], [9.0, 9.0]] }] };
    install_showing(ID, &json!({"overlay": {"format": FORMAT, "data": base64(&overlay.encode())}}));
    let effects = [fx("path.offsetPath", json!({"offset": 4.0, "joins": "round"})), fx(&vectorcraft_plugins::effect::effect_id(ID), json!({}))];
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let (bounds, ctx) = (square.bounds().unwrap(), GeomContext::default());
    let offsets = || crate::geometry::OFFSET_SUBPATHS.with(std::cell::Cell::get);
    let look = |steps: &mut Steps| {
        let mut overlays = Vec::new();
        let found = apply_geometry_bez_showing(&effects, &square.to_bezpath(), bounds, &ctx, (&mut overlays, steps)).is_some();
        (found, overlays.len())
    };
    let mut steps = Steps::default();
    let first = offsets();
    assert_eq!(look(&mut steps), (false, 0), "the plug-in hasn't run");
    let once = offsets();
    assert!(once > first, "the first look offsets the square");
    assert_eq!(look(&mut steps), (false, 0));
    assert_eq!(offsets(), once, "looking again doesn't offset it again");
    // Drawing runs the plug-in: the next look finds its result and its overlay, still without
    // offsetting the square again.
    apply_geometry(&effects, &square, bounds);
    let drawn = offsets();
    assert_eq!(look(&mut steps), (true, 1));
    assert_eq!(offsets(), drawn);
    // A look without the object's steps offsets the square again.
    assert_eq!(look(&mut Steps::default()), (true, 1));
    assert!(offsets() > drawn);
    vectorcraft_plugins::registry::remove(ID);
}

/// What `effects` make of `path` within `budget`.
fn within(effects: &[Effect], path: &PathData, budget: Budget) -> PathData {
    apply_geometry_within(effects, path, path.bounds().unwrap(), &GeomContext::default(), budget)
}

/// What `effects` make of `path` within a budget of `max` anchors (and any number of lines).
fn anchors_within(effects: &[Effect], path: &PathData, max: usize) -> PathData {
    within(effects, path, Budget { anchors: max, lines: usize::MAX })
}

/// An evaluation that requires whole effects fails when one does not fit its budget, makes fewer
/// copies than it asks for, can't work on the path or is a missing plug-in, and passes when the
/// same effect fits.
#[test]
fn an_evaluation_of_whole_effects_reports_one_left_incomplete() {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let zigzag: Vec<Point> = (0..50_001).map(|i| Point::new(f64::from(i), f64::from(i % 2))).collect();
    let long = PathData::single(SubPath::polyline(&zigzag, false));
    let far = square.transformed(Affine::translate((1e13, 0.0)));
    let endless = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(1e9, 0.0)], false));
    // Overlapping squares too complex to offset together.
    let squares = (0..300).map(|i| shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0) + kurbo::Vec2::splat(f64::from(i) * 0.1)));
    let stacked = PathData::new(squares.flat_map(|p| p.subpaths).collect());
    let (all, few) = (Budget::EFFECTS, Budget { anchors: 10, lines: usize::MAX });
    for (effect, path, budget, whole) in [
        (fx("path.offsetPath", json!({"offset": 5, "joins": "round"})), &square, all, true),
        (fx("path.offsetPath", json!({"offset": 5, "joins": "round"})), &stacked, all, false),
        (fx("distort.transform", json!({"copies": 3, "moveH": 20})), &square, all, true),
        (fx("distort.transform", json!({"copies": 3, "moveH": 20})), &square, few, false),
        (fx("distort.transform", json!({"copies": 3, "moveH": 20, "objects": false})), &square, few, true),
        (fx("convertToShape.ellipse", json!({})), &square, Budget { anchors: 0, lines: 4 }, false),
        (fx(crate::addons::path::ADD_ANCHORS, json!({"count": 1})), &square, few, true),
        (fx(crate::addons::path::ADD_ANCHORS, json!({"count": 5})), &square, few, false),
        (fx(crate::addons::path::SIMPLIFY, json!({})), &square, all, true),
        (fx(crate::addons::path::SIMPLIFY, json!({})), &long, all, false),
        (fx(crate::addons::path::REVERSE, json!({})), &far, all, false),
        (fx(crate::addons::path::DASHES, json!({"dash1": 2, "gap1": 1})), &square, all, true),
        (fx(crate::addons::path::DASHES, json!({"dash1": 0, "gap1": 0})), &square, all, true),
        (fx(crate::addons::path::DASHES, json!({"dash1": 1, "gap1": 1})), &endless, all, false),
        (fx("plugin.test.effects.absent", json!({})), &square, all, false),
    ] {
        let drawn = within(std::slice::from_ref(&effect), path, budget);
        let got = crate::try_whole_effects(|| within(std::slice::from_ref(&effect), path, budget));
        assert_eq!(got, if whole { Ok(drawn) } else { Err(crate::IncompleteEffect) }, "{effect:?} within {budget:?}");
    }
}

/// An incomplete effect in a trial, or in an evaluation of whole effects inside another, does not
/// fail the evaluation around it.
#[test]
fn an_incomplete_effect_fails_only_the_evaluation_it_is_in() {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let absent = [fx("plugin.test.effects.absent", json!({}))];
    let draw = || within(&absent, &square, Budget::EFFECTS);
    let outer = crate::try_whole_effects(|| {
        assert_eq!(crate::trial_effects(draw), (square.clone(), true));
        assert_eq!(crate::try_whole_effects(draw), Err(crate::IncompleteEffect));
    });
    assert_eq!(outer, Ok(()));
    let outer = crate::try_whole_effects(|| {
        assert_eq!(crate::noting_incomplete_effects(draw), (square.clone(), true), "what it drew without the effect");
        assert!(!crate::whole_effects_failed(), "not in the evaluation around it");
        draw();
        assert!(crate::whole_effects_failed());
    });
    assert_eq!(outer, Err(crate::IncompleteEffect));
    assert!(!crate::whole_effects_failed(), "nothing requires whole effects");
    assert_eq!(crate::trial_effects(draw), (square.clone(), false), "nothing requires whole effects");
    assert_eq!(crate::try_whole_effects(|| ()), Ok(()), "nothing is left from the calls before");
}

/// An evaluation with an incomplete effect runs again as it is drawn, also when only a measurement in
/// it was incomplete, which is not reported. One whose effects are whole runs once.
#[test]
fn incomplete_effects_are_noted_with_what_is_drawn() {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let absent = [fx("plugin.test.effects.absent", json!({}))];
    let offset = [fx("path.offsetPath", json!({"offset": 5}))];
    // The effect, whether it is only measured, then whether the last run requires whole effects, how
    // many runs there are, and whether an incomplete effect is reported.
    for (effect, measured, want) in [(&absent, false, (false, 2, true)), (&absent, true, (false, 2, false)), (&offset, false, (true, 1, false))] {
        let mut runs = 0;
        let run = || {
            runs += 1;
            let draw = || within(effect, &square, Budget::EFFECTS);
            if measured {
                crate::measuring_effects(draw)
            } else {
                draw()
            };
            crate::requires_whole_effects()
        };
        let (strict, incomplete) = crate::noting_incomplete_effects_as_drawn(run);
        assert_eq!((strict, runs, incomplete), want, "{effect:?}, measured {measured}");
    }
    assert!(!crate::requires_whole_effects(), "nothing requires whole effects afterward");
}

/// An effect that the steps left for 3D geometry refuse is reported as incomplete, whichever of its
/// counts is refused, and one that takes no steps is whole.
#[test]
fn an_effect_past_the_steps_left_is_incomplete() {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let offset = |by: f64| [fx("path.offsetPath", json!({"offset": by}))];
    let steps = |effects: &[Effect]| {
        let before = vectorcraft_three_d::geometry_work();
        within(effects, &square, Budget::EFFECTS);
        vectorcraft_three_d::geometry_work() - before
    };
    let limited = |effects: &[Effect], left: u64| {
        vectorcraft_three_d::within_geometry_work(left, || crate::try_whole_effects(|| within(effects, &square, Budget::EFFECTS)))
    };
    let (wide, none) = (offset(5.0), offset(0.0));
    // An offset of 0 counts the anchors read before it and made after it, and outlines nothing.
    let (all, read) = (steps(&wide), steps(&none) / 2);
    assert!(read > 0 && all > 2 * read);
    let drawn = within(&wide, &square, Budget::EFFECTS);
    assert_ne!(drawn, square);
    assert_eq!(limited(&wide, all), Ok(drawn));
    // Refused before the effect runs, and as Offset Path outlines the square.
    for left in [read - 1, read] {
        assert_eq!(limited(&wide, left), Err(crate::IncompleteEffect), "{left} steps");
    }
    assert_eq!(limited(&none, 2 * read), Ok(square.clone()), "an offset of 0 is whole");
    let trial = || crate::trial_effects(|| within(&wide, &square, Budget::EFFECTS));
    let reported = vectorcraft_three_d::within_geometry_work(read, || crate::try_whole_effects(|| assert_eq!(trial(), (square.clone(), true))));
    assert_eq!(reported, Err(crate::IncompleteEffect), "the steps stay taken after a trial");
    let empty = PathData::default();
    let of_empty = || apply_geometry_within(&wide, &empty, Rect::ZERO, &GeomContext::default(), Budget::EFFECTS);
    let whole = vectorcraft_three_d::within_geometry_work(0, || crate::try_whole_effects(of_empty));
    assert_eq!(whole, Ok(empty.clone()), "an empty path takes no steps");
}

/// #3578: stacked Roughens multiply their points (up to 2000 a segment); the anchors they make
/// stay within the budget, each Roughen spacing its points further apart where it must.
#[test]
fn stacked_roughens_stay_within_the_anchor_budget() {
    let rough = fx("distort.roughen", json!({"size": 10000, "relative": false, "detail": 100}));
    let outs: Vec<PathData> = (1..=3).map(|n| anchors_within(&vec![rough.clone(); n], &square(), 10_000)).collect();
    let counts: Vec<usize> = outs.iter().map(PathData::anchor_count).collect();
    // 100 pt sides at 100 points per inch: 139 points each, within the budget.
    assert_eq!(counts[0], 4 * 139);
    assert_eq!(outs[0], run("distort.roughen", rough.params.clone(), &square()));
    assert!(counts[1..].iter().all(|&c| c > 5_000 && c <= 10_000), "{counts:?}");
    // The third Roughen still roughens, with its points spaced to fit.
    assert_ne!(outs[2], outs[1]);
    assert!(outs.iter().all(all_finite));
}

/// #3578: stacked Zig Zags multiply their points (up to 101 a segment); each segment gets as many
/// ridges as fit the budget.
#[test]
fn stacked_zig_zags_stay_within_the_anchor_budget() {
    let zig = fx("distort.zigZag", json!({"ridges": 100, "points": "corner"}));
    let counts: Vec<usize> = (1..=3).map(|n| anchors_within(&vec![zig.clone(); n], &square(), 10_000).anchor_count()).collect();
    // 4 × 101 points; then 23 ridges a segment fit (404 × 24); then none, each point displaced.
    assert_eq!(counts, [404, 9_696, 9_696]);
    let twice = anchors_within(&vec![zig.clone(); 2], &square(), 10_000);
    assert_ne!(anchors_within(&vec![zig.clone(); 3], &square(), 10_000), twice);
    // An open path's end point counts as well.
    let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], false));
    assert_eq!(anchors_within(&[zig], &line, 30).anchor_count(), 30, "the start, 28 ridges and the end");
}

/// #3578: every effect that multiplies anchors builds within the budget, stacked or not, and one
/// that doesn't (Round Corners doubles them) is left out where it would pass it.
#[test]
fn stacked_geometry_effects_stay_within_the_anchor_budget() {
    let star = shapes::star(Point::new(150.0, 100.0), 70.0, 32.0, 5, 0.0);
    for (id, params) in [
        ("distort.roughen", json!({"size": 50, "detail": 100})),
        ("distort.zigZag", json!({"ridges": 100, "size": 30})),
        ("distort.twist", json!({"angle": 3600})),
        ("distort.freeDistort", json!({"corners": [[0.3, -2], [1, 0], [4, 1], [0, 3]]})),
        ("warp.twist", json!({"bend": 100})),
        ("distort.transform", json!({"copies": 1000, "moveH": 1})),
    ] {
        for n in 1..=4 {
            let out = anchors_within(&vec![fx(id, params.clone()); n], &star, 2_000);
            assert!(out.anchor_count() <= 2_000 && all_finite(&out), "{id} × {n}: {}", out.anchor_count());
        }
    }
    let zig = fx("distort.zigZag", json!({"ridges": 100, "points": "corner"}));
    let full = anchors_within(&[zig.clone(), zig.clone()], &square(), 10_000);
    let round = fx("stylize.roundCorners", json!({"radius": 1}));
    assert_eq!(anchors_within(&[zig.clone(), zig.clone(), round.clone()], &square(), 10_000), full);
    assert_ne!(anchors_within(&[zig, round], &square(), 10_000), run("distort.zigZag", json!({"ridges": 100, "points": "corner"}), &square()));
}

/// #3578: a path with more anchors than the budget keeps its count as its budget: effects that
/// add none apply, and the others add none.
#[test]
fn a_path_past_the_anchor_budget_still_takes_effects() {
    let star = shapes::star(Point::new(150.0, 100.0), 70.0, 32.0, 25, 0.0);
    let n = star.anchor_count();
    for (id, params) in [
        ("distort.tweak", json!({})),
        ("distort.roughen", json!({"detail": 100})),
        ("distort.zigZag", json!({"ridges": 100})),
        ("distort.twist", json!({"angle": 90})),
    ] {
        let out = anchors_within(&[fx(id, params)], &star, 10);
        assert_eq!(out.anchor_count(), n, "{id}");
        assert_ne!(out, star, "{id}");
    }
}

/// #3578: the effects on type, symbols and images reshape all their paths within one budget.
#[test]
fn stacked_effects_on_art_stay_within_the_anchor_budget() {
    use std::sync::Arc;

    use vectorcraft_doc::NodeId;
    let id = NodeId(9);
    let leaf = |x: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0)), Appearance::default()));
    let mut art = Node::group(id, (0..10).map(|k| leaf(k as f64 * 120.0)).collect());
    let rough = fx("distort.roughen", json!({"size": 50, "detail": 100}));
    crate::reshape::reshape_leaves_within(&mut art, &[&rough, &rough, &rough], Budget { anchors: 5_000, lines: usize::MAX }, None);
    let mut total = 0;
    let mut reshaped = 0;
    for c in art.children().into_iter().flatten() {
        let path = c.path_data().unwrap();
        total += path.anchor_count();
        reshaped += usize::from(path.anchor_count() > 4);
    }
    // One Roughen alone makes 10 × 556: the budget binds, and goes to the paths in turn.
    assert!(total > 4_000 && total <= 5_000, "{total}");
    assert_eq!(reshaped, 10);
}

/// A path that keeps its shape because its Transform effect would pass the budget keeps the
/// gradients that paint the art as a whole in place too, also with Scale Strokes & Effects on.
#[test]
fn art_past_the_budget_keeps_its_own_gradients_in_place() {
    use std::sync::Arc;

    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{AppearanceItem, FillLayer, NodeId, color::Paint};
    let id = NodeId(9);
    let stops = vec![GradientStop::new(0.0, vectorcraft_color::Color::BLACK), GradientStop::new(1.0, vectorcraft_color::Color::WHITE)];
    let geom = GradientGeom { start: (0.0, 50.0).into(), end: (100.0, 50.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }));
    let circle = || Arc::new(Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default()));
    // The group's own fill, a gradient placed across the circle, after `carry` moves it.
    let own_end = |carry: &crate::Carry| {
        let mut ap = Appearance::default();
        ap.items.push(AppearanceItem::Fill(FillLayer::new(placed.clone())));
        carry.apply(&mut ap);
        match ap.fill_paint() {
            Paint::Gradient(g) => g.geom.map(|g| g.end.x),
            _ => None,
        }
    };
    for params in [json!({"scaleH": 1000, "scaleV": 1000}), json!({"scaleH": 1000, "scaleV": 1000, "strokes": true})] {
        let grow = fx("distort.transform", params.clone());
        let mut art = Node::group(id, vec![circle()]);
        let carry = crate::reshape::reshape_leaves_within(&mut art, &[&grow], Budget::EFFECTS, None);
        let end = own_end(&carry).unwrap();
        assert!((end - 550.0).abs() < 1e-6, "{params}: within the budget the group's gradient grows with the circle: {end}");
        // No room beyond what the circle costs: scaled up, it would be drawn with more lines.
        let mut art = Node::group(id, vec![circle()]);
        let carry = crate::reshape::reshape_leaves_within(&mut art, &[&grow], Budget { anchors: usize::MAX, lines: 0 }, None);
        let b = art.geometric_bounds().unwrap();
        assert!(b.width() < 101.0 && b.height() < 101.0, "{params}: the circle keeps its shape: {b:?}");
        assert_eq!(own_end(&carry), Some(100.0), "{params}: the group's gradient stays where it was placed");
        // A group inside the art whose square took the effect moves its own gradient all the same.
        let square = Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default()));
        let mut inner = Node::group(NodeId(2), vec![square]);
        inner.appearance.items.push(AppearanceItem::Fill(FillLayer::new(placed.clone())));
        let mut art = Node::group(id, vec![circle(), Arc::new(inner)]);
        let carry = crate::reshape::reshape_leaves_within(&mut art, &[&grow], Budget { anchors: usize::MAX, lines: 0 }, None);
        assert_eq!(own_end(&carry), Some(100.0), "{params}: the art's own gradient stays");
        let inner = &art.children().unwrap()[1];
        let Paint::Gradient(g) = inner.appearance.fill_paint() else { panic!("a gradient") };
        assert!((g.geom.unwrap().end.x - 550.0).abs() < 1e-6, "{params}: the inner group's gradient: {:?}", g.geom);
    }
}

/// A hidden path in a layer that keeps its shape past the budget does not hold the layer's
/// gradients in place: the layer's bounds leave it out, so the layer's own gradient moves with
/// the visible art under a Transform effect and Free Distort, as does the art's when the layer is
/// the art.
#[test]
fn a_hidden_path_past_the_budget_leaves_a_layers_gradients_free_to_move() {
    use std::sync::Arc;

    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{AppearanceItem, FillLayer, LayerColor, NodeId, NodeKind, color::Paint};
    let stops = vec![GradientStop::new(0.0, vectorcraft_color::Color::BLACK), GradientStop::new(1.0, vectorcraft_color::Color::WHITE)];
    let geom = GradientGeom { start: (0.0, 50.0).into(), end: (100.0, 50.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }));
    let end = |ap: &Appearance| match ap.fill_paint() {
        Paint::Gradient(g) => g.geom.map(|g| g.end.x),
        _ => None,
    };
    // A layer with a visible square and a hidden circle, both 0..100, and a gradient fill of its own.
    let layer = || {
        let square = Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default()));
        let mut circle = Node::path(NodeId(4), shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
        circle.visible = false;
        let mut layer = Node::layer(NodeId(2), "Layer 1", LayerColor::Preset(0));
        if let NodeKind::Layer { children, .. } = &mut layer.kind {
            *children = vec![square, Arc::new(circle)];
        }
        layer.appearance.items.push(AppearanceItem::Fill(FillLayer::new(placed.clone())));
        layer
    };
    // No room beyond what the paths cost: the square takes each effect, the circle would be drawn
    // with more lines and keeps its shape.
    let budget = Budget { anchors: usize::MAX, lines: 0 };
    // Each scales the art ten times about its center: 0..100 becomes -450..550.
    let corners = json!({"corners": [[-4.5, -4.5], [5.5, -4.5], [5.5, 5.5], [-4.5, 5.5]]});
    for grow in [fx("distort.transform", json!({"scaleH": 1000, "scaleV": 1000})), fx("distort.freeDistort", corners)] {
        let mut art = layer();
        let carry = crate::reshape::reshape_leaves_within(&mut art, &[&grow], budget, None);
        let circle = art.children().unwrap()[1].geometric_bounds().unwrap();
        assert!(circle.width() < 101.0, "{}: the hidden circle keeps its shape: {circle:?}", grow.id);
        let square = art.children().unwrap()[0].geometric_bounds().unwrap();
        assert!((square.x1 - 550.0).abs() < 1e-6, "{}: the square takes the effect: {square:?}", grow.id);
        let mut own = Appearance::clone(&art.appearance);
        carry.apply(&mut own);
        assert_eq!(end(&own), Some(550.0), "{}: the layer's gradient, as the art", grow.id);
        let mut art = Node::group(NodeId(9), vec![Arc::new(layer())]);
        crate::reshape::reshape_leaves_within(&mut art, &[&grow], budget, None);
        assert_eq!(end(&art.children().unwrap()[0].appearance), Some(550.0), "{}: the layer's gradient, inside the art", grow.id);
    }
}

/// Under a Warp effect a hidden path in a layer that keeps its shape past the budget does not hold
/// the layer's gradient in place either: it moves and scales from the layer's bounds to the warped
/// square's bounds, as the art and inside the art.
#[test]
fn a_hidden_path_past_the_budget_leaves_a_layers_gradients_free_to_follow_a_warp() {
    use std::sync::Arc;

    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{AppearanceItem, FillLayer, LayerColor, NodeId, NodeKind, color::Paint};
    let stops = vec![GradientStop::new(0.0, vectorcraft_color::Color::BLACK), GradientStop::new(1.0, vectorcraft_color::Color::WHITE)];
    let geom = GradientGeom { start: (0.0, 50.0).into(), end: (100.0, 50.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }));
    let ends = |ap: &Appearance| match ap.fill_paint() {
        Paint::Gradient(g) => g.geom.map(|g| (g.start, g.end)),
        _ => None,
    };
    let oval = || shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
    // A layer with a visible square and a hidden circle, both 0..100, and a gradient fill of its own.
    let layer = || {
        let square = Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default()));
        let mut circle = Node::path(NodeId(4), oval(), Appearance::default());
        circle.visible = false;
        let mut layer = Node::layer(NodeId(2), "Layer 1", LayerColor::Preset(0));
        if let NodeKind::Layer { children, .. } = &mut layer.kind {
            *children = vec![square, Arc::new(circle)];
        }
        layer.appearance.items.push(AppearanceItem::Fill(FillLayer::new(placed.clone())));
        layer
    };
    // The box map from the layer's bounds (the square's) to `b`: (0, 50) and (100, 50) go to the
    // middles of b's sides.
    let near = |got: Option<(Point, Point)>, b: Rect| {
        let mid = (b.y0 + b.y1) / 2.0;
        got.is_some_and(|(s, e)| s.distance(Point::new(b.x0, mid)) < 1e-6 && e.distance(Point::new(b.x1, mid)) < 1e-6)
    };
    for style in ["arc", "inflate", "flag"] {
        let warp = fx(&format!("warp.{style}"), json!({"bend": 40.0, "horizontal": 20.0}));
        // Room for the warped square beside the circle as it was, and not for the warped circle
        // beside the warped square: the paths take the budget in turn, so the circle keeps its shape.
        let mut probe = layer();
        crate::reshape::reshape_leaves_within(&mut probe, &[&warp], Budget::EFFECTS, None);
        let warped = |k: usize| util::line_estimate(probe.children().unwrap()[k].path_data().unwrap());
        let circle = util::line_estimate(&oval());
        assert!(warped(1) > circle, "warp.{style}: the warped circle is drawn with more lines");
        let budget = Budget { anchors: usize::MAX, lines: warped(0) + circle };
        let mut art = layer();
        let carry = crate::reshape::reshape_leaves_within(&mut art, &[&warp], budget, None);
        assert_eq!(art.children().unwrap()[1].path_data(), Some(&oval()), "{}: the hidden circle keeps its shape", warp.id);
        let square = art.children().unwrap()[0].geometric_bounds().unwrap();
        assert!(square != Rect::new(0.0, 0.0, 100.0, 100.0), "{}: the square takes the effect: {square:?}", warp.id);
        let mut own = Appearance::clone(&art.appearance);
        carry.apply(&mut own);
        assert!(near(ends(&own), square), "{}: the layer's gradient, as the art: {:?} for {square:?}", warp.id, ends(&own));
        let mut art = Node::group(NodeId(9), vec![Arc::new(layer())]);
        crate::reshape::reshape_leaves_within(&mut art, &[&warp], budget, None);
        let got = ends(&art.children().unwrap()[0].appearance);
        assert!(near(got, square), "{}: the layer's gradient, inside the art: {got:?} for {square:?}", warp.id);
    }
}

/// A freeform gradient whose points were edited moves its points with a Warp effect from the
/// bounds before the warp to the bounds after it, on a path, on a group inside the art and on the
/// art itself, as a placed gradient does.
#[test]
fn edited_freeform_points_follow_a_warp() {
    use std::sync::Arc;

    use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint};
    use vectorcraft_doc::{AppearanceItem, FillLayer, NodeId, color::Paint};
    let mut ramp = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
    let pt = |x: f64, c| FreeformPoint::new(Point::new(x, 50.0), c);
    ramp.set_freeform(Freeform { points: vec![pt(0.0, Color::BLACK), pt(100.0, Color::WHITE)], ..Default::default() });
    assert!(ramp.geom.is_none() && !ramp.is_placed());
    let freeform = Paint::Gradient(Box::new(ramp));
    let points = |ap: &Appearance| match ap.fill_paint() {
        Paint::Gradient(g) => g.freeform.as_ref().map(|f| f.points.iter().map(|p| p.at).collect::<Vec<_>>()),
        _ => None,
    };
    let square = |ap: Appearance| Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), ap));
    // The box map from the square's bounds to `b`: (0, 50) and (100, 50) go to the middles of b's sides.
    let near = |got: Option<Vec<Point>>, b: Rect| {
        let mid = (b.y0 + b.y1) / 2.0;
        got.is_some_and(|p| p.len() == 2 && p[0].distance(Point::new(b.x0, mid)) < 1e-6 && p[1].distance(Point::new(b.x1, mid)) < 1e-6)
    };
    for style in ["arc", "inflate", "rise"] {
        let e = fx(&format!("warp.{style}"), json!({"bend": 40.0, "vertical": 20.0}));
        let mut inner = Node::group(NodeId(2), vec![square(Appearance::default())]);
        inner.appearance.items.push(AppearanceItem::Fill(FillLayer::new(freeform.clone())));
        let mut art = Node::group(NodeId(9), vec![square(Appearance::basic(freeform.clone(), Paint::None, 0.0)), Arc::new(inner)]);
        art.appearance.items.push(AppearanceItem::Fill(FillLayer::new(freeform.clone())));
        let carry = crate::reshape::reshape_leaves_within(&mut art, &[&e], Budget::EFFECTS, None);
        let b = art.geometric_bounds().unwrap();
        assert!(b != Rect::new(0.0, 0.0, 100.0, 100.0), "{}: the warp changes the bounds: {b:?}", e.id);
        let members = art.children().unwrap();
        assert!(near(points(&members[0].appearance), b), "{}: the path's points {:?} for {b:?}", e.id, points(&members[0].appearance));
        assert!(near(points(&members[1].appearance), b), "{}: the inner group's points {:?} for {b:?}", e.id, points(&members[1].appearance));
        let mut own = Appearance::clone(&art.appearance);
        carry.apply(&mut own);
        assert!(near(points(&own), b), "{}: the art's own points {:?} for {b:?}", e.id, points(&own));
    }
}

/// A freeform gradient whose points were edited (its vector still fitted to the bounds) moves its
/// points with a Transform effect and Free Distort, on a path, on a group inside the art and on the
/// art itself, as a placed gradient does.
#[test]
fn edited_freeform_points_follow_a_transform_effect_and_free_distort() {
    use std::sync::Arc;

    use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint};
    use vectorcraft_doc::{AppearanceItem, FillLayer, NodeId, color::Paint};
    let mut ramp = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
    let pt = |x: f64, c| FreeformPoint::new(Point::new(x, 50.0), c);
    ramp.set_freeform(Freeform { points: vec![pt(0.0, Color::BLACK), pt(100.0, Color::WHITE)], ..Default::default() });
    assert!(ramp.geom.is_none() && !ramp.is_placed());
    let freeform = Paint::Gradient(Box::new(ramp));
    let xs = |ap: &Appearance| match ap.fill_paint() {
        Paint::Gradient(g) => g.freeform.as_ref().map(|f| f.points.iter().map(|p| p.at.x).collect::<Vec<_>>()),
        _ => None,
    };
    let square = |ap: Appearance| Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), ap));
    // Each moves the art 30 pt right.
    let corners = json!({"corners": [[0.3, 0.0], [1.3, 0.0], [1.3, 1.0], [0.3, 1.0]]});
    for e in [fx("distort.transform", json!({"moveH": 30})), fx("distort.freeDistort", corners)] {
        let mut inner = Node::group(NodeId(2), vec![square(Appearance::default())]);
        inner.appearance.items.push(AppearanceItem::Fill(FillLayer::new(freeform.clone())));
        let mut art = Node::group(NodeId(9), vec![square(Appearance::basic(freeform.clone(), Paint::None, 0.0)), Arc::new(inner)]);
        art.appearance.items.push(AppearanceItem::Fill(FillLayer::new(freeform.clone())));
        let carry = crate::reshape::reshape_leaves_within(&mut art, &[&e], Budget::EFFECTS, None);
        let members = art.children().unwrap();
        assert_eq!(xs(&members[0].appearance), Some(vec![30.0, 130.0]), "{}: the path's points", e.id);
        assert_eq!(xs(&members[1].appearance), Some(vec![30.0, 130.0]), "{}: the inner group's points", e.id);
        let mut own = Appearance::clone(&art.appearance);
        carry.apply(&mut own);
        assert_eq!(xs(&own), Some(vec![30.0, 130.0]), "{}: the art's own points", e.id);
    }
}

/// #3578: a large Roughen draws each of its points as many lines; they stay within the budget,
/// the Roughen built again with fewer points where they wouldn't.
#[test]
fn large_roughens_stay_within_the_line_budget() {
    let rough = fx("distort.roughen", json!({"size": 10000, "relative": false, "detail": 100}));
    let budget = Budget { anchors: 100_000, lines: 200_000 };
    let once = within(std::slice::from_ref(&rough), &square(), budget);
    assert_eq!(once, run("distort.roughen", rough.params.clone(), &square()), "within both budgets");
    let twice = within(&[rough.clone(), rough], &square(), budget);
    let cost = Budget::of(&twice);
    assert!(budget.fits(cost) && cost.lines > 100_000, "{cost:?}");
    assert!(cost.anchors < 10_000 && twice != once, "the second Roughen with fewer points: {cost:?}");
    // Art of small curves draws its anchors as a few lines each: the anchors bind first.
    let zig = fx("distort.zigZag", json!({"ridges": 100, "size": 2}));
    let out = within(&[zig.clone(), zig], &square(), Budget { anchors: 10_000, lines: 100_000 });
    assert!(out.anchor_count() > 9_000 && util::line_estimate(&out) < 50_000, "{}", util::line_estimate(&out));
}

/// Straight segments are one line each, and a curve as many as Wang's formula takes at 0.25 px.
#[test]
fn line_estimate_counts_the_lines_a_path_is_drawn_with() {
    assert_eq!(util::line_estimate(&square()), 4);
    let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
    assert_eq!(util::line_estimate(&circle), 4 * 9, "a quarter circle of 50 pt in 9 lines");
    let big = shapes::ellipse(Rect::new(0.0, 0.0, 10_000.0, 10_000.0));
    assert_eq!(util::line_estimate(&big), 4 * 84, "100 times as large: about 10 times the lines");
}

/// #3578: the issue's input, a large rectangle with three max-detail Roughens of the largest
/// size, at the real budgets: two million anchors of it were 141 million lines to draw.
#[test]
fn three_max_detail_roughens_stay_within_the_effect_budget() {
    let rough = fx("distort.roughen", json!({"size": 10000, "relative": false, "detail": 100}));
    let rect = shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, 1000.0));
    let out = apply_geometry(&vec![rough.clone(); 3], &rect, rect.bounds().unwrap());
    let cost = Budget::of(&out);
    assert!(Budget::EFFECTS.fits(cost) && cost.lines > MAX_EFFECT_LINES / 2, "{cost:?}");
    assert_ne!(out, apply_geometry(&[rough], &rect, rect.bounds().unwrap()), "more than one Roughen applies");
}

#[test]
fn transform_copies_before_offset_path_evaluates_without_ram_spike() {
    let effects = [
        fx("distort.transform", json!({"moveH": -0.66, "moveV": 0.66, "copies": 30})),
        fx("path.offsetPath", json!({"offset": 10.0, "joins": "round"})),
    ];
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    crate::geometry::OFFSET_SUBPATHS.with(|n| n.set(0));
    let out = apply_geometry(&effects, &path, path.bounds().unwrap());
    // Offset Path offsets the one rectangle, not the 31 overlapping copies.
    assert_eq!(crate::geometry::OFFSET_SUBPATHS.with(|n| n.get()), path.subpaths.len());
    assert_eq!(out.subpaths.len(), 31);
}

#[test]
fn reshape_leaves_within_optimizes_transform_before_terminal_offset_path() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let id = NodeId(10);
    let leaf = |x: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::default()));
    let mut art = Node::group(id, (0..5).map(|k| leaf(k as f64 * 30.0)).collect());
    let transform = fx("distort.transform", json!({"moveH": 2.0, "moveV": 2.0, "copies": 10}));
    let offset = fx("path.offsetPath", json!({"offset": 4.0, "joins": "round"}));

    crate::geometry::OFFSET_SUBPATHS.with(|n| n.set(0));
    crate::reshape::reshape_leaves_within(&mut art, &[&transform, &offset], Budget::EFFECTS, None);
    // Offset Path offsets each leaf's one rectangle, not its 11 copies.
    assert_eq!(crate::geometry::OFFSET_SUBPATHS.with(|n| n.get()), 5);

    let children = art.children().unwrap();
    assert_eq!(children.len(), 5);
    for c in children {
        let (p, _) = crate::reshape::leaf_geometry(c).unwrap();
        // Base rectangle offset once, then copied 10 times -> 11 subpaths
        assert_eq!(p.subpaths.len(), 11);
    }
}

#[test]
fn reshape_leaves_within_preserves_order_when_not_terminal_or_not_style_safe() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};

    let id = NodeId(11);
    // 1. EvenOdd fill rule: preserving order causes Transform copies to union in Offset Path into 1 subpath.
    let mut leaf = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
    if let NodeKind::Path { rule, .. } = &mut leaf.kind {
        *rule = FillRule::EvenOdd;
    }
    let mut art_evenodd = Node::group(id, vec![Arc::new(leaf)]);
    let transform = fx("distort.transform", json!({"moveH": 2.0, "moveV": 2.0, "copies": 2}));
    let offset = fx("path.offsetPath", json!({"offset": 4.0}));
    crate::reshape::reshape_leaves_within(&mut art_evenodd, &[&transform, &offset], Budget::EFFECTS, None);
    let p = art_evenodd.children().unwrap()[0].path_data().unwrap();
    assert_eq!(p.subpaths.len(), 1, "EvenOdd does not swap; copies union into 1 outer subpath");

    // 2. Non-terminal Offset Path: followed by Round Corners, must preserve order.
    let leaf_round = Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default()));
    let mut art_round = Node::group(id, vec![leaf_round]);
    let round_corners = fx("stylize.roundCorners", json!({"radius": 2.0}));
    crate::reshape::reshape_leaves_within(&mut art_round, &[&transform, &offset, &round_corners], Budget::EFFECTS, None);
    let p = art_round.children().unwrap()[0].path_data().unwrap();
    assert_eq!(p.subpaths.len(), 1, "Non-terminal Offset Path does not swap; copies union into 1 outer subpath");

    // 3. Non-round join (e.g. miter): preserving order is required as corners differ (#4145).
    let leaf_miter = Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default()));
    let mut art_miter = Node::group(id, vec![leaf_miter]);
    let offset_miter = fx("path.offsetPath", json!({"offset": 4.0, "joins": "miter"}));
    crate::reshape::reshape_leaves_within(&mut art_miter, &[&transform, &offset_miter], Budget::EFFECTS, None);
    let p = art_miter.children().unwrap()[0].path_data().unwrap();
    assert_eq!(p.subpaths.len(), 1, "Miter join does not swap; copies union into 1 outer subpath");
}

#[test]
fn consecutive_transforms_before_terminal_offset_path_all_move_after() {
    let t1 = fx("distort.transform", json!({"moveH": 1.0, "moveV": 0.0, "copies": 2}));
    let t2 = fx("distort.transform", json!({"moveH": 0.0, "moveV": 1.0, "copies": 3}));
    let offset = fx("path.offsetPath", json!({"offset": 4.0, "joins": "round"}));

    let opt = crate::geometry::optimize_geometry_effects(&[&t1, &t2, &offset], true);
    assert_eq!(opt.len(), 3);
    assert_eq!(opt[0].id, "path.offsetPath");
    assert_eq!(opt[1].id, "distort.transform");
    assert_eq!(opt[2].id, "distort.transform");
}

#[test]
fn transform_copies_stop_before_they_overflow() {
    let out = run("distort.transform", json!({"scaleH": 100000, "scaleV": 100000, "copies": 1000}), &square());
    assert!(all_finite(&out) && out.subpaths.len() < 10, "{}", out.subpaths.len());
}

/// #2023: a Transform effect on a group moves, scales and copies its images like its paths: the
/// map goes into each image's placement, and every copy is an image node of its own.
#[test]
fn transform_on_a_group_moves_and_copies_its_images() {
    use std::sync::Arc;

    use vectorcraft_doc::{Appearance, ImageObject, Node, NodeId, NodeKind};
    let id = NodeId(9);
    let sq = Node::path(id, square(), Appearance::default());
    let image = Node::new(
        id,
        NodeKind::Image(Box::new(ImageObject {
            key: "k".into(),
            width: 40,
            height: 40,
            xf: Affine::translate((10.0, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut g = Node::group(id, vec![Arc::new(sq), Arc::new(image)]);
    g.appearance.effects.push(fx("distort.transform", json!({"moveH": 70, "copies": 2})));
    let art = evaluate_container(None, &g).unwrap();
    let mut xs = vec![];
    image_xs(&art, &mut xs);
    xs.sort_by(f64::total_cmp);
    assert_eq!(xs, [10.0, 80.0, 150.0], "the image and its two copies, 70 pt apart");
    // Without copies the image itself takes the transform, as a path does.
    let mut g = Node::group(
        id,
        vec![Arc::new(Node::new(
            id,
            NodeKind::Image(Box::new(ImageObject {
                key: "k".into(),
                width: 40,
                height: 40,
                xf: Affine::translate((10.0, 0.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        ))],
    );
    g.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50, "scaleV": 50, "reference": 8})));
    let art = evaluate_container(None, &g).unwrap();
    let mut xs = vec![];
    image_xs(&art, &mut xs);
    // The bounds are the image itself, so the bottom-right reference is its own: it halves in place.
    assert_eq!(xs, [30.0], "scaled about its own bottom-right corner");
}

/// #2023: a Transform effect on a group moves and copies its symbol instances as it does its paths
/// and images: the map goes into each instance's placement, and every copy is an instance of its
/// own.
#[test]
fn transform_on_a_group_moves_and_copies_its_symbol_instances() {
    use std::sync::Arc;

    use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};
    let id = NodeId(9);
    let instance = || Node::new(id, NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::translate((5.0, 40.0)) });
    let xs = |art: &Node| {
        let mut xs = vec![];
        instance_xs(art, &mut xs);
        xs.sort_by(f64::total_cmp);
        xs
    };
    let mut g = Node::group(id, vec![Arc::new(Node::path(id, square(), Appearance::default())), Arc::new(instance())]);
    g.appearance.effects.push(fx("distort.transform", json!({"moveH": 70, "copies": 2})));
    assert_eq!(xs(&evaluate_container(None, &g).unwrap()), [5.0, 75.0, 145.0], "the instance and its two copies, 70 pt apart");
    // Without copies the instance itself takes the transform, as a path does.
    let mut g = Node::group(id, vec![Arc::new(instance())]);
    g.appearance.effects.push(fx("distort.transform", json!({"moveH": 70})));
    assert_eq!(xs(&evaluate_container(None, &g).unwrap()), [75.0]);
}

/// The art a geometry effect makes of an image or a symbol instance is hidden and locked as the
/// object is, and the copies in it that each carry a shadow are shown and unlocked.
#[test]
fn art_of_an_image_or_instance_keeps_its_visibility_and_lock() {
    use vectorcraft_doc::{Appearance, ImageObject, Node, NodeId, NodeKind};
    let symbol_art = Node::group(NodeId(1), vec![std::sync::Arc::new(Node::path(NodeId(2), square(), Appearance::default()))]);
    let image = ImageObject { key: "k".into(), width: 40, height: 40, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut image = Node::new(NodeId(9), NodeKind::Image(Box::new(image)));
    let mut n = Node::new(NodeId(9), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
    for (object, symbol_art) in [(&mut image, None), (&mut n, Some(&symbol_art))] {
        object.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2})));
        for state in [(true, false), (false, false), (true, true)] {
            (object.visible, object.locked) = state;
            let art = crate::expand_outlined(None, object, symbol_art).unwrap();
            assert_eq!((art.visible, art.locked), state, "{}", object.kind_label());
        }
    }
    n.appearance.effects = vec![fx("stylize.dropShadow", json!({})), fx("distort.transform", json!({"moveH": 70, "copies": 2}))];
    (n.visible, n.locked) = (false, true);
    let art = crate::expand_outlined(None, &n, Some(&symbol_art)).unwrap();
    assert_eq!((art.visible, art.locked), (false, true));
    let copies = art.children().unwrap();
    assert_eq!(copies.len(), 3);
    assert!(copies.iter().all(|c| c.visible && !c.locked), "unlocking the art unlocks its copies");
}

/// Images and symbol instances share the copy budget: copies of one leave less room for the other.
#[test]
fn images_and_symbol_instances_share_the_copy_budget() {
    use std::sync::Arc;

    use vectorcraft_doc::{ImageObject, NodeId};
    let id = NodeId(9);
    let image = Node::new(
        id,
        NodeKind::Image(Box::new(ImageObject {
            key: "k".into(),
            width: 40,
            height: 40,
            xf: Affine::translate((10.0, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let instance = Node::new(id, NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
    let mut art = Node::group(id, vec![Arc::new(image), Arc::new(instance)]);
    crate::reshape::transform_placed_within(&mut art, Affine::translate((70.0, 0.0)), 1000, 100);
    let (mut images, mut instances) = (vec![], vec![]);
    image_xs(&art, &mut images);
    instance_xs(&art, &mut instances);
    // Beside the art's group, the instance and the group of the copies, there is room for the image
    // and 96 copies of it; none is left for the instance.
    assert_eq!((images.len(), instances.len()), (97, 1));
}

/// As a path's do, a Transform effect's copies of an image stop before one reaches further than
/// `MAX_REACH` from the origin.
#[test]
fn transform_copies_of_images_stop_at_the_reach_limit() {
    use std::sync::Arc;

    use vectorcraft_doc::{ImageObject, NodeId};
    let id = NodeId(9);
    let image = Node::new(
        id,
        NodeKind::Image(Box::new(ImageObject {
            key: "k".into(),
            width: 40,
            height: 40,
            xf: Affine::translate((10.0, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut g = Node::group(id, vec![Arc::new(image)]);
    // The largest move: every copy is 1e7 pt further right, so the 100th would end past 1e9.
    g.appearance.effects.push(fx("distort.transform", json!({"moveH": 1.0e7, "copies": 1000})));
    let mut xs = vec![];
    image_xs(&evaluate_container(None, &g).unwrap(), &mut xs);
    assert_eq!(xs.len(), 100, "the image and the 99 copies that stay within reach");
    assert!(xs.iter().all(|x| x + 40.0 <= 1.0e9));
}

#[test]
fn pucker_bloat_moves_anchors_in_opposite_directions() {
    // The corner (0, 0) of the square around (50, 50), whose handles lie on it.
    let corner = |amount: f64| {
        let out = run("distort.puckerBloat", json!({"amount": amount}), &square());
        assert_eq!(out.subpaths[0].anchors.len(), 4, "{amount}: no anchors are added");
        out.subpaths[0].anchors[0]
    };
    let near = |p: Point, x: f64, y: f64| (p.x - x).abs() < 1e-9 && (p.y - y).abs() < 1e-9;
    // Where the anchor goes, on both axes; its handles go as far the other way.
    for (amount, anchor) in [(50.0, 25.0), (-50.0, -25.0), (100.0, 50.0), (200.0, 100.0), (-200.0, -100.0)] {
        let (a, handle) = (corner(amount), -anchor);
        assert!(near(a.p, anchor, anchor), "{amount}: the anchor {a:?}");
        assert!(near(a.h_in, handle, handle) && near(a.h_out, handle, handle), "{amount}: the handles {a:?}");
    }
    assert_eq!(run("distort.puckerBloat", json!({"amount": 0}), &square()), square());
}

#[test]
fn pucker_bloat_moves_a_curves_own_handles() {
    use craft_geom::Anchor;
    let (p, q) = (Point::new(0.0, 0.0), Point::new(100.0, 100.0));
    let anchors = vec![Anchor::with_handles(p, p, Point::new(40.0, 0.0)), Anchor::with_handles(q, Point::new(100.0, 60.0), q)];
    let path = PathData::single(SubPath::new(anchors, false));
    let out = crate::distort::pucker_bloat(&path, Rect::new(0.0, 0.0, 100.0, 100.0), -50.0);
    let [a, z] = [out.subpaths[0].anchors[0], out.subpaths[0].anchors[1]];
    assert_eq!((a.p, a.h_out), (Point::new(-25.0, -25.0), Point::new(45.0, 25.0)));
    assert_eq!((z.p, z.h_in), (Point::new(125.0, 125.0), Point::new(75.0, 55.0)));
}

#[test]
fn roughen_seed_changes_result_and_detail_adds_points() {
    let a = run("distort.roughen", json!({"seed": 1}), &square());
    let b = run("distort.roughen", json!({"seed": 2}), &square());
    assert_ne!(a, b);
    let lo = run("distort.roughen", json!({"detail": 1}), &square());
    let hi = run("distort.roughen", json!({"detail": 50}), &square());
    assert!(hi.anchor_count() > lo.anchor_count());
    // Displacement is bounded by size (5% of 100 = 5 pt).
    let bb = a.bounds().unwrap();
    assert!(bb.x0 > -8.0 && bb.x1 < 108.0);
}

#[test]
fn catmull_rom_keeps_a_turn_back_smooth() {
    // #1643: the path runs out to (10, 0) and turns back to (0.5, 0.2). The Catmull-Rom tangent
    // `next - prev` is almost zero there; the anchor gets handles along the chords' bisector
    // (here nearly perpendicular to them), collinear and as long as half the longer chord / 6.
    let pts = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(0.5, 0.2), Point::new(10.0, 5.0)];
    let sp = util::catmull_rom(&pts, false, 1.0);
    let a = sp.anchors[1];
    let (hin, hout) = (a.h_in - a.p, a.h_out - a.p);
    assert!(close(hin.x, -hout.x, 1e-9) && close(hin.y, -hout.y, 1e-9), "collinear: {a:?}");
    assert!(close(hout.hypot(), 0.5 * 10.0 / 6.0, 1e-3), "{a:?}");
    assert!(hout.x.abs() < 0.05 * hout.hypot(), "across the chords: {a:?}");
    // A regular turn keeps the plain Catmull-Rom tangent.
    let pts = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)];
    let a = util::catmull_rom(&pts, false, 1.0).anchors[1];
    let (got, want) = (a.h_out - a.p, (pts[2] - pts[0]) / 6.0);
    assert!(close(got.x, want.x, 1e-12) && close(got.y, want.y, 1e-12), "{got:?} vs {want:?}");
}

#[test]
fn roughen_smooth_makes_no_cusps() {
    // #1643: wherever Roughen's jitter turns the path back, the smooth points stay smooth: no
    // anchor's handles shrink below 1/12 of its longer chord (a cusp that PDF viewers miter).
    let star = shapes::star(Point::new(150.0, 100.0), 70.0, 32.0, 5, 0.0);
    for seed in 0..50 {
        let out = run("distort.roughen", json!({"size": 3, "detail": 10, "seed": seed}), &star);
        for sp in &out.subpaths {
            let n = sp.anchors.len();
            for i in 0..n {
                let a = sp.anchors[i];
                let (prev, next) = (sp.anchors[(i + n - 1) % n].p, sp.anchors[(i + 1) % n].p);
                let chord = (a.p - prev).hypot().max((next - a.p).hypot());
                assert!((a.h_out - a.p).hypot() >= chord / 12.0 - 1e-9, "seed {seed}: cusp at {:?}", a.p);
            }
        }
    }
}

#[test]
fn roughen_at_size_0_keeps_the_outline_and_spaces_its_points_evenly() {
    use craft_geom::AnchorKind;
    use craft_geom::kurbo::{ParamCurve, ParamCurveArclen, ParamCurveNearest};
    let (a, b) = (Point::new(0.0, 0.0), Point::new(300.0, 0.0));
    let curve = PathData::single(SubPath::new(
        vec![craft_geom::Anchor::with_handles(a, a, Point::new(10.0, 40.0)), craft_geom::Anchor::with_handles(b, Point::new(100.0, 200.0), b)],
        false,
    ));
    let ellipse = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 50.0));
    // Two subpaths with lines and curves: a closed one whose last segment is a line, and an open
    // one that ends with a line.
    let (c, d, e, f) = (Point::new(100.0, 100.0), Point::new(200.0, 0.0), Point::new(300.0, 0.0), Point::new(300.0, 100.0));
    let mixed = PathData::new(vec![
        SubPath::new(
            vec![
                craft_geom::Anchor::corner(a),
                craft_geom::Anchor::with_handles(Point::new(100.0, 0.0), Point::new(100.0, 0.0), Point::new(160.0, 20.0)),
                craft_geom::Anchor::with_handles(c, Point::new(160.0, 80.0), c),
            ],
            true,
        ),
        SubPath::new(
            vec![
                craft_geom::Anchor::with_handles(d, d, Point::new(220.0, 60.0)),
                craft_geom::Anchor::with_handles(e, Point::new(280.0, 60.0), e),
                craft_geom::Anchor::corner(f),
            ],
            false,
        ),
    ]);
    for path in [square(), ellipse, curve, mixed] {
        let all: Vec<_> = path.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(|i| sp.segment(i))).collect();
        let off = |q: Point| all.iter().map(|c| c.nearest(q, 1e-9).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
        for params in
            [json!({"size": 0}), json!({"size": 0, "points": "corner"}), json!({"size": 0, "relative": false, "points": "corner", "seed": 7})]
        {
            let out = run("distort.roughen", params.clone(), &path);
            assert!(out.anchor_count() > path.anchor_count(), "{params}: the points are added");
            assert_eq!(out.subpaths.len(), path.subpaths.len(), "{params}");
            for (sp, got) in path.subpaths.iter().zip(&out.subpaths) {
                assert_eq!(got.closed, sp.closed);
                // Walk the result one original segment at a time: its pieces end on the segment's end anchor.
                let mut at = 0;
                for i in 0..sp.segment_count() {
                    let (orig, end) = (sp.segment(i), sp.anchors[(i + 1) % sp.anchors.len()]);
                    let start = got.anchors[at];
                    let was = sp.anchors[i];
                    assert_eq!((start.p, start.kind, start.has_in(), start.has_out()), (was.p, was.kind, was.has_in(), was.has_out()), "{params}");
                    let mut pieces = vec![];
                    loop {
                        let piece = got.segment(at);
                        for j in 0..=8 {
                            let q = piece.eval(j as f64 / 8.0);
                            assert!(off(q) < 1e-6, "{params}: {q:?} is {} off the outline", off(q));
                        }
                        pieces.push(piece.arclen(1e-6));
                        at += 1;
                        if piece.p3.distance(end.p) < 1e-9 {
                            break;
                        }
                        // A point the effect added: a corner without handles on a line, a smooth
                        // point whose handles follow the curve.
                        let added = got.anchors[at];
                        if sp.segment_is_line(i) {
                            assert_eq!((added.kind, added.has_in(), added.has_out()), (AnchorKind::Corner, false, false), "{params}");
                        } else {
                            assert_eq!(added.kind, AnchorKind::Smooth, "{params}");
                            let (hi, ho) = (added.h_in - added.p, added.h_out - added.p);
                            assert!(hi.cross(ho).abs() < 1e-6 * hi.hypot() * ho.hypot() && hi.dot(ho) < 0.0, "{params}: {added:?}");
                        }
                    }
                    assert!(pieces.len() > 1, "{params}: segment {i} is split");
                    assert!(close(pieces.iter().sum::<f64>(), orig.arclen(1e-6), 1e-3), "{params}: {pieces:?}");
                    let (lo, hi) = pieces.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), &l| (lo.min(l), hi.max(l)));
                    assert!(hi - lo < 1e-3, "{params}: segment {i}'s pieces from {lo} to {hi}");
                }
                assert_eq!(at, got.segment_count(), "{params}");
                if !sp.closed {
                    let (last, was) = (got.anchors[at], sp.anchors[sp.anchors.len() - 1]);
                    assert_eq!((last.p, last.kind, last.has_in(), last.has_out()), (was.p, was.kind, was.has_in(), was.has_out()), "{params}");
                }
            }
        }
    }
}

#[test]
fn zigzag_ridge_count_and_amplitude() {
    let out = run("distort.zigZag", json!({"ridges": 4, "points": "corner", "size": 10}), &square());
    assert_eq!(out.anchor_count(), 4 * 5);
    let b = out.bounds().unwrap();
    assert!(b.width() > 100.0 && b.width() <= 120.0 + 1e-6, "{b:?}");
    // A ridge at each corner and four between, a fifth of the side apart, each 10 out and across the side from the
    // one before. A ridge of the side points straight out, and one of a corner halfway between its two sides.
    let corners: Vec<Point> = square().subpaths[0].anchors.iter().map(|a| a.p).collect();
    let ridges: Vec<Point> = out.subpaths[0].anchors.iter().map(|a| a.p).collect();
    // Square to a side, to the same hand of each.
    let normal = |side: usize| {
        let along = (corners[(side + 1) % 4] - corners[side % 4]).normalize();
        craft_geom::Vec2::new(-along.y, along.x)
    };
    for side in 0..4 {
        let (from, to) = (corners[side], corners[(side + 1) % 4]);
        let along = (to - from).normalize();
        // From the ridge of the first corner to the one of the next.
        let off: Vec<_> = (0..=5).map(|j| ridges[(side * 5 + j) % ridges.len()] - from.lerp(to, j as f64 / 5.0)).collect();
        assert!(off.iter().all(|v| close(v.hypot(), 10.0, 1e-3)), "side {side}: {off:?}");
        assert!(off[1..5].iter().all(|v| close(v.dot(along), 0.0, 1e-3)), "side {side}: {off:?}");
        // As far out of the side as out of the one it meets there, or as far in. The other diagonal of the corner goes
        // out of one side and into the other.
        for (corner, beside) in [(off[0], side + 3), (off[5], side + 1)] {
            let (out_of_side, out_of_beside) = (corner.dot(normal(side)), corner.dot(normal(beside)));
            assert!(close(out_of_side.abs(), 50f64.sqrt(), 1e-3) && close(out_of_side, out_of_beside, 1e-3), "side {side}: {corner:?} in {off:?}");
        }
        assert!(off.windows(2).all(|pair| pair[0].dot(pair[1]) < 0.0), "side {side}: {off:?}");
    }
}

#[test]
fn zigzag_spaces_ridges_evenly_along_a_straight_line() {
    // #1554: on a straight line every ridge is the same distance from the line and as far from
    // the next one, whether the points are corners or smooth.
    let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(0.0, 500.0)], false));
    for points in ["corner", "smooth"] {
        let out = run("distort.zigZag", json!({"ridges": 4, "points": points, "size": 20}), &line);
        let ps: Vec<Point> = out.subpaths[0].anchors.iter().map(|a| a.p).collect();
        assert_eq!(ps.len(), 6, "{points}");
        for (k, q) in ps.iter().enumerate() {
            assert!(close(q.x.abs(), 20.0, 1e-6), "{points} {k}: {q:?}");
            assert!(close(q.y, 100.0 * k as f64, 1e-3), "{points} {k}: {q:?}");
        }
    }
}

/// #2343: Smooth points make a continuous wave, not a zigzag with rounded tips. Every peak and
/// valley is a smooth point whose handles run parallel to the line and reach halfway to the next
/// ridge, even where the ridges are much taller than they are apart.
#[test]
fn zigzag_smooth_is_a_wave() {
    let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], false));
    for size in [3.0, 30.0] {
        let out = run("distort.zigZag", json!({"ridges": 9, "points": "smooth", "size": size}), &line);
        let sp = &out.subpaths[0];
        assert_eq!(sp.anchors.len(), 11);
        for a in &sp.anchors {
            assert!(close(a.h_in.y, a.p.y, 1e-9) && close(a.h_out.y, a.p.y, 1e-9), "size {size}: handles not level at {a:?}");
        }
        for (i, a) in sp.anchors.iter().enumerate() {
            let (x, up) = (10.0 * i as f64, if i.is_multiple_of(2) { -size } else { size });
            assert!(close(a.p.x, x, 1e-3) && close(a.p.y, up, 1e-9), "size {size}: ridge {i} at {:?}", a.p);
            let before = if i == 0 { x } else { x - 5.0 };
            let after = if i == 10 { x } else { x + 5.0 };
            assert!(close(a.h_in.x, before, 1e-3) && close(a.h_out.x, after, 1e-3), "size {size}: handles of ridge {i}: {a:?}");
        }
    }
}

/// The ridge on a corner between straight sides stands square to the line between the points one step
/// before and after it: on a 100 by 50 pt rectangle it leans toward the short side.
#[test]
fn zigzag_on_a_corner_stands_square_to_the_steps_beside_it() {
    let rect = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0));
    for points in ["corner", "smooth"] {
        // With 5 points a side, the corners' ridges point outward and inward in turn.
        let out = run("distort.zigZag", json!({"ridges": 4, "points": points, "size": 2}), &rect);
        let sp = &out.subpaths[0];
        assert_eq!(sp.anchors.len(), 20, "{points}");
        let unit = 1.0 / 5f64.sqrt();
        let mut before = 0.0;
        for (side, corner) in rect.subpaths[0].anchors.iter().enumerate() {
            let a = &sp.anchors[side * 5];
            let out_x = if corner.p.x > 50.0 { 1.0 } else { -1.0 };
            let out_y = if corner.p.y > 25.0 { 1.0 } else { -1.0 };
            let off = a.p - corner.p;
            // The steps are 20 pt along the long sides and 10 pt along the short ones.
            assert!(close(off.x.abs(), 2.0 * unit, 1e-3) && close(off.y.abs(), 4.0 * unit, 1e-3), "{points}: corner {side} moved by {off:?}");
            assert!(off.x * out_x * off.y * out_y > 0.0, "{points}: corner {side} moves straight out or in: {off:?}");
            let outward = off.x * out_x + off.y * out_y;
            assert!(side == 0 || outward * before < 0.0, "{points}: corner {side} moves the same way as the one before: {off:?}");
            before = outward;
            if points == "smooth" {
                // Its handles run along that line, half a step long each.
                let (h_in, h_out) = ((a.h_in - a.p).hypot(), (a.h_out - a.p).hypot());
                let (short, long) = (h_in.min(h_out), h_in.max(h_out));
                assert!(close(short, 5.0, 1e-3) && close(long, 10.0, 1e-3), "corner {side}: handles of {h_in} and {h_out}");
                assert!((a.h_out - a.p).dot(off).abs() < 1e-3 && (a.h_in - a.p).dot(off).abs() < 1e-3, "corner {side}: {a:?}");
            }
        }
    }
}

/// The ridge on a smooth point stands square to the path, not to the line between the points beside
/// it, where a straight side runs into a curve. A size of 0 then leaves the path as it is.
#[test]
fn zigzag_on_a_smooth_point_stands_square_to_the_path() {
    use craft_geom::Anchor;
    use craft_geom::kurbo::{ParamCurve, ParamCurveNearest};
    // 40 pt along the x axis, then a quarter of a circle of 20 pt that turns down the page.
    let (a, joint, b) = (Point::new(0.0, 0.0), Point::new(40.0, 0.0), Point::new(60.0, 20.0));
    let path = PathData::single(SubPath::new(
        vec![
            Anchor::with_handles(a, a, a),
            Anchor::with_handles(joint, joint, Point::new(51.046, 0.0)),
            Anchor::with_handles(b, Point::new(60.0, 8.954), b),
        ],
        false,
    ));
    for points in ["corner", "smooth"] {
        let out = run("distort.zigZag", json!({"ridges": 4, "points": points, "size": 6}), &path);
        assert_eq!(out.anchor_count(), 11, "{points}");
        let off = out.subpaths[0].anchors[5].p - joint;
        assert!(close(off.x, 0.0, 2e-3) && close(off.y.abs(), 6.0, 1e-3), "{points}: moved by {off:?}");
    }
    let out = run("distort.zigZag", json!({"ridges": 4, "points": "smooth", "size": 0}), &path);
    let sp = &out.subpaths[0];
    assert_eq!(sp.segment_count(), 10);
    for i in 0..sp.segment_count() {
        let (piece, whole) = (sp.segment(i), path.subpaths[0].segment(i / 5));
        for k in 0..=10 {
            let q = piece.eval(k as f64 / 10.0);
            let off = whole.nearest(q, 1e-9).distance_sq.sqrt();
            assert!(off < 2e-3, "piece {i}: {q:?} lies {off} pt off the path");
        }
    }
}

/// Smooth ridges of no size leave a curve as it is: their handles are those of its pieces.
#[test]
fn zigzag_smooth_of_no_size_keeps_a_curve() {
    use craft_geom::kurbo::{ParamCurve, ParamCurveNearest};
    let oval = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 50.0));
    let out = run("distort.zigZag", json!({"ridges": 4, "points": "smooth", "size": 0}), &oval);
    let sp = &out.subpaths[0];
    assert_eq!(sp.anchors.len(), 20);
    for i in 0..sp.segment_count() {
        let (piece, whole) = (sp.segment(i), oval.subpaths[0].segment(i / 5));
        for k in 0..=10 {
            let q = piece.eval(k as f64 / 10.0);
            let off = whole.nearest(q, 1e-9).distance_sq.sqrt();
            assert!(off < 2e-3, "piece {i}: {q:?} lies {off} pt off the oval");
        }
    }
}

/// A curve that starts at a retracted or a very short handle still gets smooth ridges: the first one
/// has a handle a sixth of the step long.
#[test]
fn zigzag_smooth_gives_a_retracted_end_a_handle() {
    use craft_geom::kurbo::ParamCurveArclen;
    let (a, b) = (Point::new(0.0, 0.0), Point::new(90.0, 30.0));
    for start in [a, Point::new(0.0, 0.001)] {
        let curve = PathData::single(SubPath::new(
            vec![craft_geom::Anchor::with_handles(a, a, start), craft_geom::Anchor::with_handles(b, Point::new(60.0, 60.0), b)],
            false,
        ));
        let len = curve.subpaths[0].segment(0).arclen(1e-6);
        let out = run("distort.zigZag", json!({"ridges": 2, "points": "smooth", "size": 6}), &curve);
        let first = &out.subpaths[0].anchors[0];
        assert!(close((first.h_out - first.p).hypot(), len / 18.0, 1e-3), "{start:?}: {first:?}");
    }
}

/// A line whose anchors have handles along it, rounded as a file writes them, gets the same wave as
/// one without.
#[test]
fn zigzag_smooth_treats_a_line_with_handles_as_a_line() {
    let (a, b) = (Point::new(0.0, 0.0), Point::new(100.0, 37.0));
    let line = PathData::single(SubPath::polyline(&[a, b], false));
    let wave = |p: &PathData| run("distort.zigZag", json!({"ridges": 9, "points": "smooth", "size": 5}), p);
    let plain = wave(&line);
    assert_eq!(plain.anchor_count(), 11);
    for (out, back) in [
        (Point::new(33.3333, 12.3333), Point::new(66.6667, 24.6667)),
        (Point::new(33.333, 12.334), Point::new(66.667, 24.666)),
        (Point::new(33.33, 12.34), Point::new(66.67, 24.66)),
    ] {
        let anchors = vec![craft_geom::Anchor::with_handles(a, a, out), craft_geom::Anchor::with_handles(b, back, b)];
        let with_handles = wave(&PathData::single(SubPath::new(anchors, false)));
        for (p, q) in plain.subpaths[0].anchors.iter().zip(&with_handles.subpaths[0].anchors) {
            let off = [(p.p, q.p), (p.h_in, q.h_in), (p.h_out, q.h_out)].map(|(p, q)| (p - q).hypot());
            assert!(off.iter().all(|d| *d < 0.02), "{out:?}: {p:?} and {q:?}");
        }
    }
}

/// #1554 on curves: a circle's ridges sit at equal angles, at the radius plus and minus the size in
/// turn all the way round.
#[test]
fn zigzag_on_a_circle_is_regular() {
    let circle = shapes::ellipse(Rect::new(-50.0, -50.0, 50.0, 50.0));
    let out = run("distort.zigZag", json!({"ridges": 3, "points": "corner", "size": 10}), &circle);
    let pts: Vec<Point> = out.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(pts.len(), 16);
    let start = pts[0].y.atan2(pts[0].x);
    let mut radii = vec![];
    for (i, q) in pts.iter().enumerate() {
        let turn = (q.y.atan2(q.x) - start).to_degrees().abs() / 22.5;
        assert!(close(turn, turn.round(), 0.02), "point {i} at {turn} sixteenths");
        radii.push(q.to_vec2().hypot().round());
    }
    // test-lint: allow all-unguarded radii holds one for each of the 16 points asserted above
    assert!(radii.iter().all(|r| *r == 60.0 || *r == 40.0) && (0..16).all(|i| radii[i] != radii[(i + 1) % 16]), "{radii:?}");
}

/// #1554 on an uneven curve: the ridges divide its length, not its parameter, into equal parts.
#[test]
fn zigzag_spaces_ridges_by_length_on_an_uneven_curve() {
    use craft_geom::kurbo::{ParamCurve, ParamCurveArclen, ParamCurveNearest};
    let (a, b) = (Point::new(0.0, 0.0), Point::new(300.0, 0.0));
    let curve = PathData::single(SubPath::new(
        vec![craft_geom::Anchor::with_handles(a, a, Point::new(10.0, 40.0)), craft_geom::Anchor::with_handles(b, Point::new(100.0, 200.0), b)],
        false,
    ));
    let c = curve.subpaths[0].segment(0);
    let len = c.arclen(1e-6);
    let out = run("distort.zigZag", json!({"ridges": 3, "points": "corner", "size": 0}), &curve);
    let along: Vec<f64> = out.subpaths[0].anchors.iter().map(|q| c.subsegment(0.0..c.nearest(q.p, 1e-9).t).arclen(1e-6) / len).collect();
    assert_eq!(along.len(), 5);
    for (k, share) in along.iter().enumerate() {
        assert!(close(*share, k as f64 / 4.0, 1e-3), "{along:?}");
    }
}

/// Segments as long as Free Distort can make them are divided by their length too: kurbo's search
/// for the points never ends on them.
#[test]
fn zigzag_and_roughen_divide_a_far_segment_by_its_length() {
    use craft_geom::Anchor;
    let (a, b) = (Point::ZERO, Point::new(4e17, 0.0));
    let uneven = vec![Anchor::with_handles(a, a, Point::new(4e16, 0.0)), Anchor::with_handles(b, Point::new(8e16, 0.0), b)];
    // Roughen makes two pieces, as each may be 2.5e17 pt long.
    let zig_zag = json!({"ridges": 1, "points": "corner", "size": 0});
    let roughen = json!({"size": 0, "detail": 72.0 / 2.5e17});
    for ends in [uneven, vec![Anchor::corner(a), Anchor::corner(b)]] {
        let path = PathData::single(SubPath::new(ends, false));
        for (id, params) in [("distort.zigZag", &zig_zag), ("distort.roughen", &roughen)] {
            let out = run(id, params.clone(), &path);
            let xs: Vec<f64> = out.subpaths[0].anchors.iter().map(|q| q.p.x / 4e17).collect();
            assert!(matches!(xs[..], [x0, x1, x2] if x0 == 0.0 && close(x1, 0.5, 1e-9) && x2 == 1.0), "{id}: {xs:?}");
        }
    }
}

/// Twice the length of this segment is past the largest number, and Roughen still places its
/// second point two thirds of the way along.
#[test]
fn roughen_divides_a_segment_near_the_largest_length_evenly() {
    use craft_geom::Anchor;
    let ends = vec![Anchor::corner(Point::new(-5e307, 0.0)), Anchor::corner(Point::new(5e307, 0.0))];
    let path = PathData::single(SubPath::new(ends, false));
    // Three pieces, as each may be 4e307 pt long.
    let params = json!({"size": 0, "detail": 72.0 / 4e307});
    let out = crate::distort::roughen(&path, Rect::new(-5e307, 0.0, 5e307, 0.0), &params, 100);
    let xs: Vec<f64> = out.subpaths[0].anchors.iter().map(|q| q.p.x / 1e308).collect();
    let even = matches!(xs[..], [x0, x1, x2, x3] if x0 == -0.5 && close(x1, -1.0 / 6.0, 1e-9) && close(x2, 1.0 / 6.0, 1e-9) && x3 == 0.5);
    assert!(even, "{xs:?}");
}

/// The sums and squares of these coordinates pass the largest number, though every point, normal and
/// handle the effects make is within it. An ordinary line in the same path keeps its ridges too.
#[test]
fn zigzag_and_roughen_keep_real_points_on_very_far_segments() {
    use craft_geom::Anchor;
    let line = |a: f64, b: f64| SubPath::new(vec![Anchor::corner(Point::new(a, 0.0)), Anchor::corner(Point::new(b, 0.0))], false);
    let finite = |out: &PathData| out.subpaths[0].anchors.iter().all(|q| q.p.is_finite() && q.h_in.is_finite() && q.h_out.is_finite());
    // Twice 1.5e308 pt counts as the largest number, about 1.8e308, so Roughen makes fewer pieces.
    for (far, pieces) in [(1.5e200, 5), (1.5e308, 3)] {
        let path = PathData::new(vec![line(-far, far), line(0.0, 100.0)]);
        let bounds = Rect::new(-far, 0.0, far, 0.0);
        // Both effects find a length to 1e-4 pt, which is 1e-6 of the ordinary line.
        let at = |out: &PathData, sub: usize, size: f64, xs: &[f64]| {
            let anchors = &out.subpaths[sub].anchors;
            anchors.len() == xs.len() && anchors.iter().zip(xs).all(|(q, x)| close(q.p.x / size, *x, (2e-4 / size).max(1e-9)))
        };
        let share = |j: usize| j as f64 / pieces as f64;
        let detail = 72.0 / (far / 1.5 * 0.7);
        for points in ["corner", "smooth"] {
            let out = crate::distort::zig_zag(&path, bounds, &json!({"ridges": 3, "size": 10, "points": points}), 100);
            assert!(finite(&out) && at(&out, 0, far, &[-1.0, -0.5, 0.0, 0.5, 1.0]), "{far:e} {points}: {out:?}");
            assert!(at(&out, 1, 100.0, &[0.0, 0.25, 0.5, 0.75, 1.0]), "{far:e} {points}: {out:?}");
            for sub in &out.subpaths {
                let ys: Vec<f64> = sub.anchors.iter().map(|q| q.p.y).collect();
                assert_eq!(ys, [-10.0, 10.0, -10.0, 10.0, -10.0], "{far:e} {points}");
                let handles = sub.anchors[1].h_out != sub.anchors[1].p;
                assert_eq!(handles, points == "smooth", "{far:e} {points}: {sub:?}");
            }

            // Moved points sit at even parameters.
            let params = json!({"size": 10, "relative": false, "detail": detail, "points": points});
            let moved = crate::distort::roughen(&path, bounds, &params, 100);
            let xs: Vec<f64> = (0..=pieces).map(share).map(|t| 2.0 * (3.0 * t * t - 2.0 * t * t * t) - 1.0).collect();
            assert!(finite(&moved) && at(&moved, 0, far, &xs), "{far:e} {points}: {moved:?}");
            assert!(moved.subpaths[0].anchors.iter().any(|q| q.p.y != 0.0), "{far:e} {points}: {moved:?}");
            let relative = crate::distort::roughen(&path, bounds, &json!({"size": 1, "detail": detail, "points": points}), 100);
            assert!(finite(&relative), "{far:e} {points}: {relative:?}");
        }
        let split = crate::distort::roughen(&path, bounds, &json!({"size": 0, "detail": detail}), 100);
        let xs: Vec<f64> = (0..=pieces).map(share).map(|s| 2.0 * s - 1.0).collect();
        assert!(finite(&split) && at(&split, 0, far, &xs), "{far:e}: {split:?}");
    }
}

/// A short line far out has a normal and its ridges are spaced along it, so smooth ridges keep their
/// handles.
#[test]
fn zigzag_keeps_the_normals_and_handles_of_a_short_line_far_out() {
    use craft_geom::{Anchor, CubicBez, Vec2};
    for x in [2.0f64.powi(512), 1e200, 1.5e308] {
        let (a, b) = (Point::new(x, 0.0), Point::new(x, 100.0));
        for t in [0.0, 0.5, 1.0] {
            let n = crate::util::normal_at(&CubicBez::new(a, a, b, b), t);
            assert!((n - Vec2::new(1.0, 0.0)).hypot() < 1e-12, "{x:e} at {t}: {n:?}");
        }
        let path = PathData::single(SubPath::new(vec![Anchor::corner(a), Anchor::corner(b)], false));
        let out = crate::distort::zig_zag(&path, Rect::new(x, 0.0, x, 100.0), &json!({"ridges": 1, "size": 10, "points": "smooth"}), 100);
        let anchors = &out.subpaths[0].anchors;
        let ys: Vec<f64> = anchors.iter().map(|q| q.p.y).collect();
        assert!(matches!(ys[..], [y0, y1, y2] if y0 == 0.0 && close(y1, 50.0, 1e-3) && y2 == 100.0), "{x:e}: {ys:?}");
        // Half of the 50 pt to the next ridge, as on any straight segment.
        assert!(close(anchors[1].h_out.y - ys[1], 25.0, 1e-3), "{x:e}: {:?}", anchors[1]);
    }
}

#[test]
fn offset_path_grows_and_shrinks() {
    let grow = run("path.offsetPath", json!({"offset": 10, "joins": "miter"}), &square()).bounds().unwrap();
    assert!(close(grow.width(), 120.0, 0.1), "{grow:?}");
    let shrink = run("path.offsetPath", json!({"offset": -10}), &square()).bounds().unwrap();
    assert!(close(shrink.width(), 80.0, 0.1), "{shrink:?}");
}

#[test]
fn outline_stroke_uses_context_stroke() {
    let st = vectorcraft_doc::StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 10.0);
    let ctx = GeomContext { stroke: Some(&st), ..Default::default() };
    let out = apply_geometry_with(&[fx("path.outlineStroke", json!({}))], &square(), Rect::new(0.0, 0.0, 100.0, 100.0), &ctx);
    let b = out.bounds().unwrap();
    assert!(close(b.width(), 110.0, 0.1), "{b:?}");
    // An explicit width overrides the weight, as text too; without a stroke a plain 1 pt one is outlined.
    for width in [json!(4), json!("4 pt")] {
        let effects = [fx("path.outlineStroke", json!({"width": width}))];
        let out = apply_geometry_with(&effects, &square(), Rect::new(0.0, 0.0, 100.0, 100.0), &ctx);
        assert!(close(out.bounds().unwrap().width(), 104.0, 0.1), "{width}");
    }
    let out = run("path.outlineStroke", json!({}), &square());
    assert!(close(out.bounds().unwrap().width(), 101.0, 0.1));
}

#[test]
fn outline_object_is_a_geometry_effect_that_keeps_the_path() {
    let info = effect_info("path.outlineObject").unwrap();
    assert_eq!((info.label, info.menu, &info.defaults, info.raster), ("Outline Object", &["Effect", "Path"][..], &json!({}), false));
    assert!(is_geometry("path.outlineObject"));
    assert_eq!(run("path.outlineObject", json!({}), &square()), square());
    // The effects after it reshape the same geometry.
    let b = square().bounds().unwrap();
    let offset = fx("path.offsetPath", json!({"offset": 5}));
    assert_eq!(apply_geometry(&[fx("path.outlineObject", json!({})), offset.clone()], &square(), b), apply_geometry(&[offset], &square(), b));
}

/// A symbol instance given to Pathfinder and compound shapes as its art: the group takes the
/// instance's box angle and the art turns with it, turned with the instance or reset to 0.
#[test]
fn outline_object_turns_an_instances_art_with_its_box() {
    use std::sync::Arc;

    use vectorcraft_doc::orient::transformed_angle;
    use vectorcraft_doc::{Appearance, Document, NodeId, Symbol};
    let mut d = Document::new(500.0, 500.0);
    d.symbols.push(Symbol { dynamic: false, name: "s".into(), art: Arc::new(Node::path(NodeId(0), square(), Appearance::default())) });
    let xf = Affine::translate((200.0, 100.0)) * Affine::rotate(0.35);
    for box_angle in [transformed_angle(0.0, xf), 0.0] {
        let mut inst = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf });
        inst.bbox_angle = box_angle;
        let out = outline_object(Some(&d), &inst).unwrap();
        let mut angles = vec![];
        out.walk(&mut |c| angles.push(c.bbox_angle));
        assert!(angles.len() == 2 && angles.iter().all(|a| close(*a, box_angle, 1e-9)), "{box_angle}: {angles:?}");
    }
}

#[test]
fn convert_to_shape_sizes() {
    let r = run("convertToShape.rectangle", json!({"extraW": 20, "extraH": 10}), &square()).bounds().unwrap();
    assert!(close(r.width(), 120.0, 1e-9) && close(r.height(), 110.0, 1e-9));
    let e = run("convertToShape.ellipse", json!({"relative": false, "width": 40, "height": 20}), &square());
    let b = e.bounds().unwrap();
    assert!(close(b.width(), 40.0, 1e-6) && close(b.center().x, 50.0, 1e-9));
    assert_eq!(e.anchor_count(), 4);
}

#[test]
fn round_corners_replaces_corners() {
    let out = run("stylize.roundCorners", json!({"radius": 10}), &square());
    assert_eq!(out.anchor_count(), 8);
    // Area shrinks by 4 × (r² − πr²/4) ≈ 85.8 for r = 10.
    let area = out.to_bezpath().area().abs();
    assert!(close(area, 10000.0 - 85.84, 2.0), "{area}");
    // An ellipse has no sharp corners → unchanged.
    let el = shapes::ellipse(Rect::new(0.0, 0.0, 50.0, 30.0));
    assert_eq!(run("stylize.roundCorners", json!({}), &el), el);
}

/// A D: a straight back, a curved bowl, and two corners where the bowl meets the straight
/// sides (the anchors there carry the bowl's handles).
fn d_shape() -> PathData {
    use craft_geom::Anchor;
    let p = Point::new;
    PathData::new(vec![SubPath::new(
        vec![
            Anchor::corner(p(0.0, 0.0)),
            Anchor::with_handles(p(50.0, 0.0), p(50.0, 0.0), p(80.0, 20.0)),
            Anchor::with_handles(p(50.0, 100.0), p(80.0, 80.0), p(50.0, 100.0)),
            Anchor::corner(p(0.0, 100.0)),
        ],
        true,
    )])
}

#[test]
fn round_corners_also_rounds_where_a_curve_meets_a_line() {
    let d = d_shape();
    let out = run("stylize.roundCorners", json!({"radius": 8}), &d);
    // All four corners are cut, the two curve-line ones too: two anchors each.
    assert_eq!(out.anchor_count(), 8);
    assert!(all_finite(&out));
    // Every cut leaves both sides smoothly: no corner is left anywhere.
    assert!(craft_geom::corners::path_corners(&out).is_empty(), "{out:?}");
    let (before, after) = (d.to_bezpath().area().abs(), out.to_bezpath().area().abs());
    assert!(after < before && after > before - 4.0 * 8.0 * 8.0, "{before} -> {after}");
    // The cut at a curve-line corner meets the straight side 8 from the corner.
    let p = Point::new;
    assert!(out.subpaths[0].anchors.iter().any(|a| a.p.distance(p(42.0, 0.0)) < 1e-9), "{out:?}");
}

#[test]
fn round_corners_keeps_straight_corners_as_they_were() {
    // The D's straight corners are rounded as before, next to the new cuts: same anchors, same
    // quarter-circle handles, and the path still starts at its first corner's rounding.
    use craft_geom::Anchor;
    let p = Point::new;
    let k = 8.0 * shapes::KAPPA;
    let out = stylize::round_corners(&d_shape(), 8.0);
    let a = &out.subpaths[0].anchors;
    assert_eq!(a[0], Anchor::with_handles(p(0.0, 8.0), p(0.0, 8.0), p(0.0, 8.0 - k)));
    assert_eq!(a[1], Anchor::with_handles(p(8.0, 0.0), p(8.0 - k, 0.0), p(8.0, 0.0)));
    // A path of straight corners only is rounded exactly as before.
    assert_eq!(stylize::round_corners(&square(), 10.0).subpaths[0].anchors.len(), 8);
}

#[test]
fn round_corners_keeps_where_a_closed_path_starts() {
    // The D starting at a curve-line corner: the result starts where that corner's cut begins,
    // on the side coming from the previous corner, as a straight corner's rounding does.
    let mut d = d_shape();
    d.subpaths[0].anchors.rotate_left(1);
    let out = stylize::round_corners(&d, 8.0);
    let start = out.subpaths[0].anchors[0].p;
    assert!(start.distance(Point::new(42.0, 0.0)) < 1e-9, "{start:?}");
    // An infinite radius rounds as much as fits, curve-line corners too.
    assert_eq!(stylize::round_corners(&d, f64::INFINITY), stylize::round_corners(&d, 1e9));
}

#[test]
fn twist_turns_clockwise_for_positive_angles() {
    // A positive angle turns clockwise, a negative one counterclockwise
    // (https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/distort-and-transform-effects-in-illustrator.html).
    // The document's y runs down, so clockwise on the page takes a point right of the center down.
    let right = PathData::single(SubPath::polyline(&[Point::new(55.0, 50.0), Point::new(56.0, 50.0)], false));
    let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
    let turned = |angle: f64| apply_geometry(&[fx("distort.twist", json!({"angle": angle}))], &right, bounds).subpaths[0].anchors[0].p;
    assert!(turned(45.0).y > 50.5, "{:?}", turned(45.0));
    assert!(turned(-45.0).y < 49.5, "{:?}", turned(-45.0));
}

/// Twist turns a line into a smooth spiral: the points it adds join their pieces without a kink,
/// however far it turns (#7069).
#[test]
fn twist_joins_its_pieces_smoothly() {
    let line = PathData::single(SubPath::polyline(&[Point::new(40.0, 30.0), Point::new(60.0, 30.0)], false));
    let bounds = Rect::new(40.0, 30.0, 60.0, 30.0);
    for angle in [90.0, 400.0, -720.0] {
        let out = apply_geometry(&[fx("distort.twist", json!({"angle": angle}))], &line, bounds);
        let anchors = &out.subpaths[0].anchors;
        assert!(anchors.len() > 8, "{angle}°: {} anchors", anchors.len());
        for a in anchors.iter().skip(1).take(anchors.len() - 2) {
            let (into, out) = (a.p - a.h_in, a.h_out - a.p);
            if into.hypot() < 1e-9 || out.hypot() < 1e-9 {
                continue;
            }
            let kink = (into.x * out.y - into.y * out.x).atan2(into.dot(out)).to_degrees().abs();
            assert!(kink < 1.0, "{angle}°: a kink of {kink:.1}° at {:?}", a.p);
        }
    }
}

#[test]
fn twist_boundary_handles_follow_the_inward_tangent() {
    let line = PathData::single(SubPath::polyline(&[Point::new(40.0, 30.0), Point::new(60.0, 30.0)], false));
    let bounds = Rect::new(40.0, 30.0, 60.0, 30.0);
    for angle in [90.0_f64, 400.0, -720.0] {
        let out = apply_geometry(&[fx("distort.twist", json!({"angle": angle}))], &line, bounds);
        let anchors = &out.subpaths[0].anchors;
        let start = anchors.first().unwrap();
        let end = anchors.last().unwrap();
        assert_eq!(start.p, Point::new(40.0, 30.0));
        assert_eq!(end.p, Point::new(60.0, 30.0));
        for (actual, expected) in [
            (start.h_out - start.p, craft_geom::Vec2::new(1.0, -angle.to_radians())),
            (end.h_in - end.p, craft_geom::Vec2::new(-1.0, angle.to_radians())),
        ] {
            assert!(actual.hypot() > 1e-9);
            let error = (actual.x * expected.y - actual.y * expected.x).atan2(actual.dot(expected)).to_degrees().abs();
            assert!(error < 0.05, "{angle} degrees: boundary tangent differs by {error} degrees");
        }
    }
}

#[test]
fn twist_large_coordinate_joins_preserve_boundary_sides() {
    use craft_geom::Anchor;

    let center = 1e16;
    for offset in [32.0, 64.0] {
        let p = Point::new(center + offset, 0.0);
        let line = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(p.x - 18.0, 0.0)),
                Anchor::with_handles(p, Point::new(p.x - 6.0, 0.0), Point::new(p.x + 6.0, 0.0)),
                Anchor::corner(Point::new(p.x + 18.0, 0.0)),
            ],
            false,
        ));
        let out = crate::distort::twist(&line, Rect::new(center - 64.0, 0.0, center + 64.0, 0.0), 90.0, 3);
        let join = &out.subpaths[0].anchors[1];
        if offset == 64.0 {
            assert_eq!(join.h_out, Point::new(p.x + 6.0, 0.0));
            let actual = join.h_in - join.p;
            let expected = craft_geom::Vec2::new(-1.0, std::f64::consts::FRAC_PI_2);
            let error = actual.cross(expected).atan2(actual.dot(expected)).abs();
            assert!(error < 1e-9, "{actual:?}");
        } else {
            let incoming = join.p - join.h_in;
            let outgoing = join.h_out - join.p;
            assert!(incoming.cross(outgoing).abs() < 1e-9, "{incoming:?} {outgoing:?}");
            assert!(incoming.dot(outgoing) > 0.0);
        }
    }
}

#[test]
fn twist_fractional_boundary_handles_use_each_sides_derivative() {
    use craft_geom::Anchor;

    for (bounds, step) in [(Rect::new(40.1, 30.0, 60.3, 30.0), 1.0), (Rect::new(-60.3, 30.0, -40.1, 30.0), 1.0)] {
        for x in [bounds.x0, bounds.x1] {
            for angle in [90.0_f64, 400.0, -720.0] {
                let p = Point::new(x, 30.0);
                let line = PathData::single(SubPath::new(
                    vec![
                        Anchor::corner(Point::new(x - 3.0 * step, 30.0)),
                        Anchor::with_handles(p, Point::new(x - step, 30.0), Point::new(x + step, 30.0)),
                        Anchor::corner(Point::new(x + 3.0 * step, 30.0)),
                    ],
                    false,
                ));
                let out = crate::distort::twist(&line, bounds, angle, 3);
                assert!(
                    out.subpaths[0].anchors.iter().all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()),
                    "x={x} angle={angle}: {:?}",
                    out.subpaths[0].anchors
                );
                let join = &out.subpaths[0].anchors[1];
                assert!(join.p.distance(p) < 1e-10, "{:?}", join.p);
                let a = angle.to_radians();
                let expected = if x == bounds.x0 { [(-1.0, 0.0), (1.0, -a)] } else { [(-1.0, a), (1.0, 0.0)] };
                for (actual, (dx, dy)) in [join.h_in - join.p, join.h_out - join.p].into_iter().zip(expected) {
                    let expected = craft_geom::Vec2::new(dx, dy);
                    let error = actual.cross(expected).atan2(actual.dot(expected)).abs();
                    assert!(error < 1e-9, "x={x} angle={angle}: {actual:?}, join={join:?}, source={:?}", line.subpaths[0].anchors[1]);
                }
            }
        }
    }
    let bounds = Rect::new(1e16, 30.0, 1e16 + 18.0, 30.0);
    let center = bounds.center();
    let line = PathData::single(SubPath::polyline(&[Point::new(center.x - 4.0, center.y), center, Point::new(center.x + 4.0, center.y)], false));
    let out = crate::distort::twist(&line, bounds, 90.0, 3);
    assert_eq!(out.subpaths[0].anchors[1].p, center);
    let bounds = Rect::new(0.0, 30.0, 2e16, 30.0);
    let p = Point::new(bounds.x1 - 8.0, 30.0);
    let line = PathData::single(SubPath::new(
        vec![
            Anchor::corner(Point::new(p.x - 12.0, p.y)),
            Anchor::with_handles(p, Point::new(p.x - 4.0, p.y), Point::new(p.x + 4.0, p.y)),
            Anchor::corner(Point::new(p.x + 12.0, p.y)),
        ],
        false,
    ));
    let out = crate::distort::twist(&line, bounds, 90.0, 3);
    let join = &out.subpaths[0].anchors[1];
    assert!(join.p.y - p.y > 10.0, "{:?}", join.p);
    assert!(join.h_out.y - join.p.y < -4.0, "{join:?}");
}

#[test]
fn twist_fixes_the_outer_circle_and_rotates_inside() {
    let out = run("distort.twist", json!({"angle": 0}), &square());
    assert_eq!(out, square());
    let small = PathData::single(SubPath::polyline(&[Point::new(45.0, 50.0), Point::new(55.0, 50.0)], false));
    let out = apply_geometry(&[fx("distort.twist", json!({"angle": 90}))], &small, Rect::new(0.0, 0.0, 100.0, 100.0));
    let a = out.subpaths[0].anchors[0].p;
    assert!((a.y - 50.0).abs() > 1.0, "near-centre points rotate: {a:?}");
}

#[test]
fn scribble_does_not_cross_holes() {
    // #1648: a U (opening at the top, the notch x 30..70, y 0..60). Rows (y 2.5, 7.5, ...) through the prongs have
    // two spans; their zig-zags must stay apart instead of crossing the notch.
    let u = [(0.0, 0.0), (30.0, 0.0), (30.0, 60.0), (70.0, 60.0), (70.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
    let u = PathData::single(SubPath::polyline(&u.map(|(x, y)| Point::new(x, y)), true));
    let params = json!({"angle": 0, "variation": 0, "curviness": 0, "strokeWidth": 2, "spacing": 5});
    let out = run("stylize.scribble", params, &u).to_bezpath();
    for x in [40.0, 50.0, 60.0] {
        for y in [12.5, 32.5, 52.5] {
            assert_eq!(craft_geom::kurbo::Shape::winding(&out, Point::new(x, y)), 0, "scribble covers the notch at ({x}, {y})");
        }
    }
    // The bar below the notch is still hatched.
    assert_ne!(craft_geom::kurbo::Shape::winding(&out, Point::new(50.0, 82.5)), 0);
    // An arch (opening at the bottom, the notch x 30..70 from y 10): the third row (y 12.5) is the
    // first with two spans. The line of the bar goes on in one of them, and not across to the other.
    let arch = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (70.0, 100.0), (70.0, 10.0), (30.0, 10.0), (30.0, 100.0), (0.0, 100.0)];
    let arch = PathData::single(SubPath::polyline(&arch.map(|(x, y)| Point::new(x, y)), true));
    let params = json!({"angle": 0, "variation": 0, "curviness": 0, "strokeWidth": 2, "spacing": 5});
    let out = run("stylize.scribble", params, &arch).to_bezpath();
    assert_ne!(craft_geom::kurbo::Shape::winding(&out, Point::new(0.0, 10.0)), 0, "the bar's line goes on in the left side");
    for x in [15.0, 85.0] {
        assert_ne!(craft_geom::kurbo::Shape::winding(&out, Point::new(x, 12.5)), 0, "the side at x {x} is hatched");
    }
    for y in [12.5, 17.5, 52.5] {
        assert_eq!(craft_geom::kurbo::Shape::winding(&out, Point::new(50.0, y)), 0, "scribble covers the notch at y {y}");
    }
}

/// Scribble stops at the count that passes the steps left for 3D geometry, in the middle of a row
/// too: the spans after it look for no line to join.
#[test]
fn scribble_stops_at_the_steps_left() {
    const COLUMNS: u32 = 40;
    let column = |i: u32| {
        let x = f64::from(i) * 10.0;
        SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 5.0, 0.0), Point::new(x + 5.0, 100.0), Point::new(x, 100.0)], true)
    };
    let columns = PathData::new((0..COLUMNS).map(column).collect());
    let bounds = columns.bounds().unwrap();
    let params = json!({"angle": 0, "curviness": 0, "strokeWidth": 1, "spacing": 5});
    let within = |limit: u64| {
        let before = vectorcraft_three_d::geometry_work();
        let out = vectorcraft_three_d::within_geometry_work(limit, || crate::stylize::scribble(&columns, bounds, &params));
        (out.is_empty(), vectorcraft_three_d::geometry_work() - before)
    };
    assert!(!within(u64::MAX).0, "drawn without a limit");
    // The first row looks at every edge once, and its spans join nothing.
    let (nothing, row) = within(0);
    assert!(nothing && row >= u64::from(COLUMNS) * 4, "{row}");
    // The first span of the second row looks at the lines of the first row, then at every edge for
    // the nearest of them. Refused at either count, it is the last span that counts.
    let lines = u64::from(COLUMNS);
    assert_eq!(within(2 * row + lines - 1), (true, 2 * row + lines));
    assert_eq!(within(2 * row + lines), (true, 3 * row + lines));
    // That line fits, so the second span looks at no edge for the others: it looks at the lines again,
    // and then at every edge for the line of its own column.
    assert_eq!(within(3 * row + lines), (true, 3 * row + 2 * lines));
    assert_eq!(within(3 * row + 2 * lines), (true, 4 * row + 2 * lines));
}

/// A span joins the nearest line whose join stays inside the shape, the earlier of two at the same
/// distance, and the lines farther away than that one are not tested.
#[test]
fn scribble_joins_the_nearest_line_that_fits() {
    use std::cell::RefCell;
    let lines = [(9.0, 0), (4.0, 3), (1.0, 2), (4.0, 1), (6.0, 4)];
    let join = |blocked: &[usize]| {
        let tested = RefCell::new(vec![]);
        let pick = crate::stylize::nearest_join(&mut lines.to_vec(), 7, |k| {
            tested.borrow_mut().push(k);
            blocked.contains(&k)
        });
        (pick, tested.into_inner())
    };
    assert_eq!(join(&[]), (Ok(Some(2)), vec![2]));
    assert_eq!(join(&[2]), (Ok(Some(1)), vec![2, 1]));
    assert_eq!(join(&[2, 1, 3]), (Ok(Some(4)), vec![2, 1, 3, 4]));
    assert_eq!(join(&[0, 1, 2, 3, 4]), (Ok(None), vec![2, 1, 3, 4, 0]));
    // Each test counts every edge: with room for two, the third is refused.
    assert_eq!(vectorcraft_three_d::within_geometry_work(14, || join(&[2, 1])), (Err(()), vec![2, 1]));
}

#[test]
fn scribble_join_coverage_survives_either_fill_rule() {
    let params = json!({
        "angle": 0, "spacing": 20, "strokeWidth": 10, "curviness": 0,
        "overlapVariation": 0, "spacingVariation": 0, "curvinessVariation": 0
    });
    let out = run("stylize.scribble", params, &square()).to_bezpath();
    // Inner corners overlap their adjacent bands, but inherited EvenOdd fill must still paint them.
    for p in [(99.0, 11.0), (1.0, 31.0), (50.0, 10.0), (100.0, 20.0)] {
        let winding = out.winding(Point::from(p));
        assert_ne!(winding, 0, "bare corner or band at {p:?}");
        assert_ne!(winding % 2, 0, "EvenOdd hole at {p:?}");
    }
    for p in [(50.0, 20.0), (110.0, 20.0), (50.0, -10.0)] {
        assert_eq!(out.winding(Point::from(p)), 0, "paint outside bands at {p:?}");
    }
}

#[test]
fn scribble_keeps_its_outline_when_normalization_exceeds_the_budget() {
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0));
    let params = json!({
        "angle": 0, "spacing": 0.1, "strokeWidth": 1000, "curviness": 0,
        "overlapVariation": 0, "spacingVariation": 0, "curvinessVariation": 0
    });
    let out = run("stylize.scribble", params, &path);
    assert!(!out.is_empty(), "normalization must not discard a dense scribble");
    assert!(all_finite(&out));
    let outline = out.to_bezpath();
    for p in [(100.0, 100.0), (-200.0, 100.0), (400.0, 100.0)] {
        assert_ne!(outline.winding(Point::from(p)), 0, "missing wide stroke at {p:?}");
    }
    assert_eq!(outline.winding(Point::new(-600.0, 100.0)), 0);
}

/// Measuring an object and then painting it cleans up the outline of its scribble, or of its outlined
/// stroke, once.
#[test]
fn an_effect_cleans_up_the_same_outline_once() {
    use vectorcraft_doc::stroke_geometry::regions_made;
    for (id, params) in [("stylize.scribble", json!({"seed": 7103})), ("path.outlineStroke", json!({"width": 7.103}))] {
        let before = regions_made();
        let measured = run(id, params.clone(), &square());
        assert_eq!(regions_made() - before, 1, "{id}");
        assert_eq!(run(id, params, &square()), measured, "{id}");
        assert_eq!(regions_made() - before, 1, "{id} again");
    }
}

#[test]
fn scribble_produces_filled_outline_inside_bounds() {
    let out = run("stylize.scribble", json!({}), &square());
    assert!(!out.is_empty());
    let b = out.bounds().unwrap();
    assert!(b.x0 > -10.0 && b.x1 < 110.0 && b.y0 > -10.0 && b.y1 < 110.0, "{b:?}");
    assert_eq!(out, run("stylize.scribble", json!({}), &square()));
}

/// A positive angle turns the lines counterclockwise from level: they rise to the right at 30, the
/// default, and fall at -30.
#[test]
fn scribble_lines_turn_counterclockwise() {
    // One straight line across the square.
    let one = json!({"spacing": 200, "strokeWidth": 1, "curviness": 0, "overlapVariation": 0, "spacingVariation": 0});
    for (angle, rises) in [(Some(30.0), true), (None, true), (Some(-30.0), false)] {
        let mut params = one.clone();
        if let Some(angle) = angle {
            params["angle"] = json!(angle);
        }
        let line = run("stylize.scribble", params, &square());
        let points: Vec<Point> = line.subpaths.iter().flat_map(|sp| &sp.anchors).map(|a| a.p).collect();
        let left = points.iter().copied().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
        let right = points.iter().copied().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
        assert!(right.x - left.x > 50.0, "{angle:?}: {left:?} to {right:?}");
        // The page is y down.
        assert_eq!(right.y < left.y, rises, "{angle:?}: {left:?} to {right:?}");
    }
}

#[test]
fn scribble_variations_are_separate() {
    // At 0° the lines run along x: the Path Overlap variation moves their ends in x only, the
    // Spacing variation moves them in y only, and the Curviness variation curves some of the turns.
    let base =
        json!({"angle": 0, "curviness": 0, "strokeWidth": 0.5, "spacing": 10, "overlapVariation": 0, "spacingVariation": 0, "curvinessVariation": 0});
    let with = |key: &str, v: f64| {
        let mut p = base.clone();
        p[key] = json!(v);
        run("stylize.scribble", p, &square())
    };
    let plain = run("stylize.scribble", base.clone(), &square());
    let b = plain.bounds().unwrap();
    let moved = |a: f64, b: f64| (a - b).abs() > 0.5;
    let along = with("overlapVariation", 4.0).bounds().unwrap();
    assert!(close(along.y0, b.y0, 0.06) && close(along.y1, b.y1, 0.06), "{along:?} {b:?}");
    assert!(moved(along.x0, b.x0) || moved(along.x1, b.x1), "{along:?} {b:?}");
    let across = with("spacingVariation", 4.0).bounds().unwrap();
    assert!(close(across.x0, b.x0, 0.06) && close(across.x1, b.x1, 0.06), "{across:?} {b:?}");
    assert!(moved(across.y0, b.y0) || moved(across.y1, b.y1), "{across:?} {b:?}");
    assert_ne!(with("curvinessVariation", 50.0), plain);
    // On a curviness of its own, the variation changes how much each turn curves.
    let mut p = base.clone();
    p["curviness"] = json!(20);
    let even = run("stylize.scribble", p.clone(), &square());
    p["curvinessVariation"] = json!(20);
    assert_ne!(run("stylize.scribble", p, &square()), even);
}

#[test]
fn scribble_reads_its_earlier_single_variation() {
    // Before the separate variations, one `variation` moved the ends both along and across.
    let old = run("stylize.scribble", json!({"variation": 3}), &square());
    assert_eq!(old, run("stylize.scribble", json!({"overlapVariation": 3, "spacingVariation": 3}), &square()));
    assert_eq!(upgrade_params("stylize.scribble", &json!({"variation": 3})), json!({"overlapVariation": 3, "spacingVariation": 3}));
    // A current key given with it wins.
    assert_eq!(
        upgrade_params("stylize.scribble", &json!({"variation": 3, "spacingVariation": 1})),
        json!({"overlapVariation": 3, "spacingVariation": 1})
    );
    assert!(default_params("stylize.scribble").unwrap().get("variation").is_none());
}

#[test]
fn scribble_settings_presets_are_distinct_and_recognized() {
    let presets = crate::scribble_settings();
    assert_eq!(presets.len(), 11);
    assert_eq!(presets[0].id, "default");
    assert_eq!(crate::scribble_setting_id(&presets[0].params), Some("default"));
    assert_eq!(crate::scribble_setting_id(&presets[9].params), Some("tight"));
    let custom = json!({"angle": 30.0, "overlap": 0.0, "overlapVariation": 0.5, "strokeWidth": 3.0, "curviness": 5.0, "curvinessVariation": 0.0, "spacing": 4.0, "spacingVariation": 0.5});
    assert_eq!(crate::scribble_setting_id(&custom), None);
}

#[test]
fn scribble_angle_is_stored_above_minus_180_and_up_to_180() {
    for (given, stored) in [(270.0, -90.0), (-180.0, 180.0), (180.0, 180.0), (540.0, 180.0), (-270.0, 90.0), (-200.0, 160.0)] {
        assert_eq!(new_effect("stylize.scribble", &json!({"angle": given})).unwrap().params["angle"].as_f64(), Some(stored), "{given}");
    }
    assert_eq!(upgrade_params("stylize.scribble", &json!({"angle": "270 deg"})), json!({"angle": -90.0}));
    // An angle in range is kept as given; other effects' angles are not changed.
    assert_eq!(upgrade_params("stylize.scribble", &json!({"angle": 45})), json!({"angle": 45}));
    assert_eq!(upgrade_params("distort.twist", &json!({"angle": 270})), json!({"angle": 270}));
}

/// The earlier perspective and light of a 3D effect are upgraded from text as from numbers: a light 60°
/// up in front of the eye, and the perspective of full strength.
#[test]
fn earlier_3d_values_stored_as_text_are_upgraded_as_numbers() {
    for params in [
        json!({"lightAzimuth": 0, "lightElevation": 60, "perspective": 100}),
        json!({"lightAzimuth": "0", "lightElevation": "60 deg", "perspective": "100 %"}),
    ] {
        let p = upgrade_params(crate::REVOLVE, &params);
        let read = |key: &str| p[key].as_f64().unwrap();
        assert!(close(read("lightRotation"), 90.0, 1e-9) && close(read("lightHeight"), 30.0, 1e-9), "{p}");
        assert!(close(read("perspectiveAngle"), 51.3178, 1e-3), "{p}");
    }
}

/// Text that an effect reads as a number becomes that number, and a number that it reads as a switch the
/// switch. A value that the effect draws with its default for stays as it is.
#[test]
fn drawn_params_hold_the_numbers_and_switches_that_the_effect_draws_with() {
    for (id, key, stored, drawn) in [
        ("blur.gaussian", "radius", json!("8 pt"), json!(8.0)),
        ("blur.gaussian", "radius", json!(8), json!(8)),
        ("blur.gaussian", "radius", json!("wide"), json!("wide")),
        ("blur.gaussian", "linear", json!(1), json!(true)),
        ("path.outlineStroke", "width", json!("30 pt"), json!(30.0)),
        ("path.outlineStroke", "onArt", json!(0), json!(false)),
        ("distort.transform", "objects", json!(0), json!(false)),
        ("pathfinder.divide", "removeUnpainted", json!(1), json!(true)),
        ("pathfinder.subtract", "afterPaint", json!(0), json!(false)),
        ("pathfinder.divide", "precision", json!("5 pt"), json!("5 pt")),
        (crate::EXTRUDE, "depth", json!("30 pt"), json!(30.0)),
        (crate::EXTRUDE, "environmentRotation", json!("90"), json!("90")),
    ] {
        assert_eq!(drawn_params(id, &json!({ key: stored }))[key], drawn, "{id} {key}: {stored}");
    }
}

/// A Warp or Twist with `strokeBounds` bends the path in the box of what its strokes paint, and one on
/// a fill in the box of the outline.
#[test]
fn a_warp_or_twist_can_measure_the_path_with_its_strokes() {
    use vectorcraft_doc::{Appearance, color::Paint};
    let black = || Paint::solid(vectorcraft_doc::color::Color::BLACK);
    let appearance = Appearance::basic(black(), black(), 20.0);
    let own = Rect::new(0.0, 0.0, 100.0, 100.0);
    let fill = appearance.items.iter().position(|i| i.is_fill());
    for id in ["warp.arc", "distort.twist"] {
        let plain = fx(id, json!({"angle": 40, "bend": 50, "version": 1}));
        let mut stroked = plain.clone();
        stroked.params[crate::STROKE_BOUNDS] = json!(true);
        let on = |e: &Effect, item| {
            let ctx = GeomContext { appearance: Some(&appearance), item, ..GeomContext::default() };
            apply_geometry_with(std::slice::from_ref(e), &square(), own, &ctx)
        };
        let grown = apply_geometry(std::slice::from_ref(&plain), &square(), own.inflate(10.0, 10.0));
        let alike = |a: &PathData, b: &PathData| {
            let points = |p: &PathData| p.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)).collect::<Vec<_>>();
            let (a, b) = (points(a), points(b));
            a.len() == b.len() && a.iter().zip(&b).all(|(p, q)| p.distance(*q) < 1e-6)
        };
        assert!(alike(&on(&stroked, None), &grown), "{id}");
        assert!(!alike(&on(&plain, None), &grown), "{id}: without the parameter");
        assert!(alike(&on(&stroked, fill), &on(&plain, None)), "{id}: on the fill");
        // A stroke that doesn't show adds nothing.
        let mut unseen = appearance.clone();
        for item in &mut unseen.items {
            if let vectorcraft_doc::AppearanceItem::Stroke(s) = item {
                s.opacity = 0.0;
            }
        }
        let ctx = GeomContext { appearance: Some(&unseen), ..GeomContext::default() };
        assert!(alike(&apply_geometry_with(std::slice::from_ref(&stroked), &square(), own, &ctx), &on(&plain, None)), "{id}: unseen");
        // In a group with an effect of its own, the path takes its effect as it does alone.
        let member =
            vectorcraft_doc::Node::path(vectorcraft_doc::NodeId(2), square(), Appearance { effects: vec![stroked.clone()], ..appearance.clone() });
        let mut group = vectorcraft_doc::Node::group(vectorcraft_doc::NodeId(1), vec![std::sync::Arc::new(member)]);
        group.appearance.effects = vec![fx("distort.transform", json!({"moveH": 5}))];
        let (got, want) = (evaluate_container(None, &group).unwrap().geometric_bounds().unwrap(), grown.bounds().unwrap());
        assert!(
            close(got.x0, want.x0 + 5.0, 0.01) && close(got.width(), want.width(), 0.01) && close(got.height(), want.height(), 0.01),
            "{id}: {got:?} {want:?}"
        );
    }
}

/// A Warp or Twist with `strokeBounds` on a group measures the members without their strokes, also in a
/// blend step, where the group and its members all have the id 0. A path with the id 0 is still measured
/// with its strokes, after a Transform effect copied it as well.
#[test]
fn a_stroke_measured_effect_on_a_group_with_the_id_0_leaves_its_members_strokes_out() {
    use vectorcraft_doc::{NodeId, color::Color, color::Paint};
    let black = || Paint::solid(Color::BLACK);
    let path = |id: u64, x: f64| {
        let at = shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0));
        Node::path(NodeId(id), at, vectorcraft_doc::Appearance::basic(black(), black(), 20.0))
    };
    for id in ["warp.arc", "distort.twist"] {
        let effect = |measured: bool| fx(id, json!({"angle": 40, "bend": 50, "version": 1, "strokeBounds": measured}));
        let of_group = |ids: [u64; 3], measured: bool| {
            let members = [path(ids[1], 0.0), path(ids[2], 150.0)].map(std::sync::Arc::new).to_vec();
            let mut group = Node::group(NodeId(ids[0]), members);
            group.appearance.effects = vec![effect(measured)];
            evaluate_container(None, &group).unwrap().geometric_bounds().unwrap()
        };
        let plain = of_group([1, 2, 3], false);
        assert_eq!([of_group([1, 2, 3], true), of_group([0, 0, 0], true)], [plain, plain], "{id}: a group");

        // Divide keeps the ids of the members, and each copying Transform effect after a raster effect
        // puts the copies of the last one in a group. The group's own stroke is measured in all of them.
        // Without such copies it is painted after the effect.
        let copies = || fx("distort.transform", json!({"moveV": 300, "copies": 1}));
        let shadow = || fx("stylize.dropShadow", json!({}));
        let own_stroke = || vec![vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(black(), 20.0))];
        let cases = [
            ("Divide", vec![], vec![fx("pathfinder.divide", json!({}))], false),
            ("copies of the members", vec![], vec![shadow(), copies()], false),
            ("an own stroke", own_stroke(), vec![], false),
            ("copies of an own stroke", own_stroke(), vec![shadow(), copies(), copies()], true),
        ];
        for (what, items, before, strokes_count) in cases {
            let of = |ids: [u64; 3], measured: bool| {
                let members = [path(ids[1], 0.0), path(ids[2], 150.0)].map(std::sync::Arc::new).to_vec();
                let mut group = Node::group(NodeId(ids[0]), members);
                group.appearance.items.clone_from(&items);
                group.appearance.effects.clone_from(&before);
                group.appearance.effects.push(effect(measured));
                evaluate_container(None, &group).unwrap().geometric_bounds().unwrap()
            };
            let with_ids = of([1, 2, 3], true);
            assert_eq!(of([0, 0, 0], true), with_ids, "{id}: {what}");
            assert_eq!(of([1, 2, 3], false) != with_ids, strokes_count, "{id}: {what}, without the strokes");
        }

        let of_path = |own: u64, measured: bool| {
            let mut n = path(own, 0.0);
            n.appearance.effects = vec![fx("distort.transform", json!({"moveH": 150, "copies": 1})), effect(measured)];
            crate::reshape::applied_own_effects(None, &n).unwrap().geometric_bounds().unwrap()
        };
        let with_strokes = of_path(2, true);
        assert_eq!(of_path(0, true), with_strokes, "{id}: a path");
        assert_ne!(of_path(2, false), with_strokes, "{id}: a path without its strokes");
    }
}

/// In the copies of a group with a stroke of its own, a Warp with `strokeBounds` measures that stroke and
/// not those of a member that effects of its own made a group of: a path, or a group with a stroke of
/// its own. The same holds when all of them have the id 0.
#[test]
fn a_stroke_measured_effect_on_copies_leaves_out_members_with_effects_of_their_own() {
    use vectorcraft_doc::{AppearanceItem, NodeId, StrokeLayer, color::Color, color::Paint};
    let stroke = |width: f64| AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), width));
    let grown = || fx("path.offsetPath", json!({"offset": 5}));
    let path = |id: u64, width: f64| {
        let paint = vectorcraft_doc::Appearance { items: vec![stroke(width)], ..Default::default() };
        let mut path = Node::path(NodeId(id), square(), paint);
        path.appearance.effects = vec![grown()];
        path
    };
    let nested = |[id, inside]: [u64; 2], width: f64| {
        let mut group = Node::group(NodeId(id), vec![std::sync::Arc::new(path(inside, width))]);
        group.appearance.items = vec![stroke(width)];
        group.appearance.effects = vec![grown()];
        group
    };
    let bent = |id: u64, member: Node, own: f64| {
        let mut group = Node::group(NodeId(id), vec![std::sync::Arc::new(member)]);
        group.appearance.items = vec![stroke(own)];
        group.appearance.effects = vec![
            fx("stylize.dropShadow", json!({})),
            fx("distort.transform", json!({"moveV": 300, "copies": 1})),
            fx("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": true})),
        ];
        evaluate_container(None, &group).unwrap().geometric_bounds().unwrap()
    };

    let thin = bent(1, path(2, 1.0), 2.0);
    assert_eq!([bent(1, path(2, 40.0), 2.0), bent(0, path(0, 40.0), 2.0)], [thin, thin], "a path");
    assert_ne!(bent(0, path(0, 40.0), 20.0), thin, "the group's own stroke");

    let thin = bent(1, nested([2, 3], 1.0), 2.0);
    assert_eq!([bent(1, nested([2, 3], 40.0), 2.0), bent(0, nested([0, 0], 40.0), 2.0)], [thin, thin], "a group");
}

#[test]
fn a_stroke_measured_warp_bends_a_linked_opacity_mask_with_its_path() {
    use vectorcraft_doc::{
        Appearance, NodeId, OpacityMask,
        color::{Color, Paint},
    };

    let path = square();
    let black = Paint::solid(Color::BLACK);
    let mut source = Node::path(NodeId(1), path.clone(), Appearance::basic(black.clone(), black, 20.0));
    let mask = Node::path(NodeId(2), path.clone(), Appearance::default_art());
    source.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    let warp = fx("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": true}));

    let bent = crate::reshape::reshape_path_alone(source, &[warp], crate::Budget::EFFECTS, None).unwrap();
    let outline = bent.path_data().unwrap();
    let mask = &bent.extras().mask.as_ref().unwrap().art;
    assert_ne!(outline, &path);
    assert_eq!(outline, mask.path_data().unwrap());
}

#[test]
fn effects_chain_in_order_and_skip_hidden_and_raster() {
    let chain = [fx("distort.transform", json!({"moveH": 10})), fx("distort.transform", json!({"scaleH": 200}))];
    let b = apply_geometry(&chain, &square(), Rect::new(0.0, 0.0, 100.0, 100.0)).bounds().unwrap();
    // Move first (10..110), then scale around the new centre (60): -40..160.
    assert!(close(b.x0, -40.0, 1e-9) && close(b.x1, 160.0, 1e-9), "{b:?}");
    let mut hidden = fx("distort.twist", json!({"angle": 90}));
    hidden.visible = false;
    let raster = fx("stylize.dropShadow", json!({}));
    assert_eq!(apply_geometry(&[hidden, raster.clone()], &square(), Rect::new(0.0, 0.0, 100.0, 100.0)), square());
    assert!(!has_geometry(&[raster]));
}

#[test]
fn raster_effects_parse_and_outset() {
    let list = [
        fx("stylize.dropShadow", json!({"x": 10, "y": -4, "blur": 6, "color": "#ff0000", "opacity": 50})),
        fx("stylize.outerGlow", json!({})),
        fx("stylize.innerGlow", json!({"source": "center"})),
        fx("stylize.feather", json!({})),
        fx("blur.gaussian", json!({"radius": 2})),
        fx("distort.twist", json!({})),
    ];
    let r = raster_effects(&list);
    assert_eq!(r.len(), 5);
    match &r[0] {
        RasterFx::DropShadow { mode, opacity, dx, dy, blur, color, darkness } => {
            assert_eq!(*mode, vectorcraft_doc::color::BlendMode::Multiply);
            assert!(close(*opacity as f64, 0.5, 1e-6));
            assert_eq!((*dx, *dy, *blur), (10.0, -4.0, 6.0));
            assert_eq!(color.to_rgb(), [1.0, 0.0, 0.0]);
            assert_eq!(*darkness, None);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(r[2], RasterFx::InnerGlow { center: true, .. }));
    // The glow goes round the shadow, and the blur spreads both.
    assert!(close(outset(&list, craft_geom::Rect::ZERO, 1), (10.0 + 9.0) + 7.5 + 3.0, 1e-9));
    assert_eq!(outset(&[], craft_geom::Rect::ZERO, 1), 0.0);
}

/// A shadow at zero opacity counts toward the largest reach, and later effects use the earlier paint.
#[test]
fn zero_opacity_shadows_do_not_extend_later_effects() {
    let shadow = fx("stylize.dropShadow", json!({"x": 1000, "y": 0, "blur": 0, "opacity": 0}));
    let blur = fx("blur.gaussian", json!({"radius": 2}));
    let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
    let single = outset(std::slice::from_ref(&shadow), bounds, 1);
    assert!(single > outset(std::slice::from_ref(&blur), bounds, 1));
    assert_eq!(outset(&[shadow.clone(), shadow, blur], bounds, 1), single);
}

#[test]
fn drop_shadow_darkness_replaces_its_color_when_chosen() {
    let darkness = |params: Value| match raster_effects(&[fx("stylize.dropShadow", params)]).as_slice() {
        [RasterFx::DropShadow { darkness, .. }] => *darkness,
        other => panic!("{other:?}"),
    };
    assert_eq!(darkness(json!({"shade": "darkness", "darkness": 60})), Some(0.6));
    assert_eq!(darkness(json!({"shade": "darkness"})), Some(1.0));
    assert_eq!(darkness(json!({"shade": "darkness", "darkness": 250})), Some(1.0));
    // Color is the default: a Darkness value alone leaves the shadow its color.
    assert_eq!(darkness(json!({"darkness": 60})), None);
    assert_eq!(darkness(json!({})), None);
}

#[test]
fn rasterize_compose_leaves_the_raster_alone_when_the_sizes_do_not_fit() {
    let r = match raster_effects(&[fx(RASTERIZE, json!({}))]).as_slice() {
        [RasterFx::Rasterize(r)] => *r,
        other => panic!("{other:?}"),
    };
    let space = PixelSpace {
        to_doc: Affine::IDENTITY,
        px: 1.0,
        center: Point::new(1.0, 1.0),
        size: craft_geom::Vec2::new(2.0, 2.0),
        painted: None,
        channels: pixel::Channels::Rgb,
        line: 1.0,
        extent: std::f64::consts::SQRT_2,
    };
    let compose = |len: usize, w: usize, h: usize, image: &[u8], cols: usize, rows: usize, rect: Rect| {
        let mut data = vec![7; len];
        r.compose(&mut data, w, h, &space, image, cols, rows, rect);
        data
    };
    // A 2 × 2 red image over a 2 × 2 raster of one-point pixels: each pixel takes the image's color.
    let red = [255, 0, 0, 255].repeat(4);
    let mut long = red.clone();
    long.extend([255, 0]);
    let (img, long, area) = (red.as_slice(), long.as_slice(), Rect::new(0.0, 0.0, 2.0, 2.0));
    assert_eq!(compose(16, 2, 2, img, 2, 2, area), red);
    let cases = [
        ("w × h is not the raster's pixel count", 16, 1, 2, img, 2, 2, area),
        ("the raster's length is not a multiple of 4", 18, 2, 2, img, 2, 2, area),
        ("cols × rows is not the image's pixel count", 16, 2, 2, img, 1, 2, area),
        ("the image's length is not a multiple of 4", 16, 2, 2, long, 2, 2, area),
        ("the image has no width", 16, 2, 2, img, 2, 2, Rect::new(0.0, 0.0, 0.0, 2.0)),
        ("the image has no height", 16, 2, 2, img, 2, 2, Rect::new(0.0, 0.0, 2.0, 0.0)),
        ("the image has a negative width", 16, 2, 2, img, 2, 2, Rect::new(2.0, 0.0, 0.0, 2.0)),
        ("the image has a NaN width", 16, 2, 2, img, 2, 2, Rect::new(0.0, 0.0, f64::NAN, 2.0)),
        ("the image has a NaN height", 16, 2, 2, img, 2, 2, Rect::new(0.0, 0.0, 2.0, f64::NAN)),
    ];
    let failures: Vec<_> = cases
        .iter()
        .filter(|&&(_, len, w, h, image, cols, rows, rect)| compose(len, w, h, image, cols, rows, rect) != vec![7; len])
        .map(|c| c.0)
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
}

/// A turned raster pixel takes about one point an image pixel of the image it is given, whatever
/// resolution the effect has: a 2 × 2 image over one point, drawn into one 72 ppi raster pixel
/// turned a quarter, reads all four image pixels.
#[test]
fn rasterize_compose_samples_the_grid_it_is_given() {
    let r = match raster_effects(&[fx(RASTERIZE, json!({"useDocumentResolution": false, "resolution": 72}))]).as_slice() {
        [RasterFx::Rasterize(r)] => *r,
        other => panic!("{other:?}"),
    };
    let turn = Affine::translate((0.5, 0.5)) * Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::translate((-0.5, -0.5));
    let space = PixelSpace {
        to_doc: turn,
        px: 1.0,
        center: Point::new(0.5, 0.5),
        size: craft_geom::Vec2::new(1.0, 1.0),
        painted: None,
        channels: pixel::Channels::Rgb,
        line: 1.0,
        extent: std::f64::consts::FRAC_1_SQRT_2,
    };
    // Opaque white with the bottom-right pixel clear.
    let image = [[255; 4], [255; 4], [255; 4], [0; 4]].concat();
    let mut data = vec![0; 4];
    r.compose(&mut data, 1, 1, &space, &image, 2, 2, Rect::new(0.0, 0.0, 1.0, 1.0));
    assert_eq!(data, [191; 4], "three of the four image pixels are opaque white");
    // A part outside the image, or rows past the last one a usize counts, leave the raster alone.
    let rect = Rect::new(0.0, 0.0, 1.0, 1.0);
    for (name, first_row, at, whole) in
        [("columns", 0, (1, 0), (rect, 2, 2)), ("rows", 0, (0, 1), (rect, 2, 2)), ("last row", usize::MAX, (0, 0), (rect, 2, 2))]
    {
        let mut data = vec![7; 8];
        r.compose_part(&mut data, 1, 2, first_row, &space, &image, (2, 2), at, whole);
        assert_eq!(data, [7; 8], "{name}");
    }
}

/// A part whose columns or rows lie where an `f64` no longer tells one from the next is still read
/// a column and a row at a time: one raster pixel over four image pixels takes their average.
#[test]
fn rasterize_compose_reads_a_part_far_from_the_corner() {
    const FAR: usize = 1 << 53;
    let r = match raster_effects(&[fx(RASTERIZE, json!({}))]).as_slice() {
        [RasterFx::Rasterize(r)] => *r,
        other => panic!("{other:?}"),
    };
    let (far, long) = (FAR as f64, (FAR + 4) as f64);
    let image = [[0; 4], [80; 4], [160; 4], [240; 4]].concat();
    for (name, to_doc, size, at, whole) in [
        ("columns", Affine::new([4.0, 0.0, 0.0, 1.0, far, 0.0]), (4, 1), (FAR, 0), (Rect::new(0.0, 0.0, long, 1.0), FAR + 4, 1)),
        ("rows", Affine::new([1.0, 0.0, 0.0, 4.0, 0.0, far]), (1, 4), (0, FAR), (Rect::new(0.0, 0.0, 1.0, long), 1, FAR + 4)),
    ] {
        let space = PixelSpace {
            to_doc,
            px: 1.0,
            center: Point::new(0.5, 0.5),
            size: craft_geom::Vec2::new(1.0, 1.0),
            painted: None,
            channels: pixel::Channels::Rgb,
            line: 1.0,
            extent: std::f64::consts::FRAC_1_SQRT_2,
        };
        let mut data = vec![7; 4];
        r.compose_part(&mut data, 1, 1, 0, &space, &image, size, at, whole);
        assert_eq!(data, [120; 4], "{name}");
    }
}

/// Bitmap on a transparent background, made from the art drawn at the view's zoom: each image pixel
/// is black or clear where it is at least a raster pixel wide, and a wider raster pixel shows the
/// black that covers it.
#[test]
fn rasterize_bitmap_on_nothing_is_black_and_clear_at_any_zoom() {
    const K: [u8; 4] = [0, 0, 0, 255];
    const W: [u8; 4] = [255; 4];
    const O: [u8; 4] = [0; 4];
    // `art` has rows of `w` raster pixels `px` points wide. The view transform is `to_doc`.
    let apply = |params: Value, art: &[[u8; 4]], w: usize, px: f64, to_doc: Affine, bounds: Rect, source_anti_alias: bool| {
        let mut p = json!({"useDocumentResolution": false, "resolution": 72, "colorModel": "bitmap"});
        p.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
        let r = match raster_effects(&[fx(RASTERIZE, p)]).as_slice() {
            [RasterFx::Rasterize(r)] => *r,
            other => panic!("{other:?}"),
        };
        let space = PixelSpace {
            to_doc,
            px,
            center: bounds.center(),
            size: bounds.size().to_vec2(),
            painted: None,
            channels: pixel::Channels::Rgb,
            line: 1.0,
            extent: std::f64::consts::SQRT_2,
        };
        let mut data = art.concat();
        r.apply(&mut data, w, art.len() / w, &space, bounds, source_anti_alias);
        data.as_chunks::<4>().0.to_vec()
    };
    // Two by two raster pixels to an image pixel: white, black, half black and a quarter black.
    let art = [W, W, K, K, W, W, K, K, K, K, K, O, O, O, O, O];
    let area = Rect::new(0.0, 0.0, 2.0, 2.0);
    let zoomed = apply(json!({}), &art, 4, 0.5, Affine::scale(0.5), area, true);
    assert_eq!(zoomed, [O, O, K, K, O, O, K, K, K, K, O, O, K, K, O, O], "200%");
    // Without anti-aliasing, the raster pixel at the image pixel's center.
    let hard = apply(json!({"antiAlias": "none"}), &art, 4, 0.5, Affine::scale(0.5), area, false);
    assert_eq!(hard, [O, O, K, K, O, O, K, K, O, O, O, O, O, O, O, O], "200%, hard edges");
    // A view turned a quarter of a circle: raster rows are image columns, from the right.
    let turned = Affine::new([0.0, 0.5, -0.5, 0.0, 2.0, 0.0]);
    let quarter = apply(json!({}), &art, 4, 0.5, turned, area, true);
    assert!(quarter.iter().all(|p| [K, O].contains(p)), "{quarter:?}");
    assert!(quarter.iter().filter(|p| **p == K).count() == 8, "{quarter:?}");
    // At 100%, a black pixel with at least 50% alpha becomes opaque.
    let half = [0, 0, 0, 128];
    let quarter_black = [0, 0, 0, 64];
    let row = [W, K, half, quarter_black];
    let wide = Rect::new(0.0, 0.0, 4.0, 1.0);
    assert_eq!(apply(json!({}), &row, 4, 1.0, Affine::IDENTITY, wide, true), [O, K, K, O], "100%");
    // At 50%, a raster pixel is two image pixels wide: black keeps its coverage and white goes.
    let small = Rect::new(0.0, 0.0, 8.0, 2.0);
    let white_half = [128; 4];
    let row = [W, K, quarter_black, white_half];
    assert_eq!(apply(json!({}), &row, 4, 2.0, Affine::scale(2.0), small, true), [O, K, quarter_black, O], "50%");
    // The image covers a quarter of the last raster pixel, as black does.
    let edge = Rect::new(0.25, 0.0, 2.25, 1.0);
    let row = [[0, 0, 0, 191], K, quarter_black, O];
    assert_eq!(apply(json!({}), &row, 4, 1.0, Affine::IDENTITY, edge, true), row, "the image's edges");
    // Image-edge coverage follows the cutoff for translucent black art.
    let faint = [[0, 0, 0, 48], quarter_black, [0, 0, 0, 16], O];
    assert_eq!(apply(json!({}), &faint, 4, 1.0, Affine::IDENTITY, edge, true), [O; 4], "the image's edges, 25% black");
    let dark = [[0, 0, 0, 143], [0, 0, 0, 191], [0, 0, 0, 48], O];
    assert_eq!(apply(json!({}), &dark, 4, 1.0, Affine::IDENTITY, edge, true), row, "the image's edges, 75% black");
    // A two-unit image pixel starts at x = 0.25; partial raster edges weight the cutoff.
    let strip_area = Rect::new(0.25, 0.0, 2.25, 2.0);
    for (end, alpha, expected) in [(1.20, 51, [O; 6]), (1.45, 115, [[0, 0, 0, 191], K, quarter_black, [0, 0, 0, 191], K, quarter_black])] {
        let strip = [[0, 0, 0, 191], [0, 0, 0, alpha], O].repeat(2);
        let got = apply(json!({"resolution": 36, "antiAlias": "art"}), &strip, 3, 1.0, Affine::IDENTITY, strip_area, true);
        assert_eq!(got, expected, "black strip from x = 0.25 to {end}");
    }
    // Hard-edged art holds its own opacity before the cutoff, then takes the image's share.
    let faint = [[0, 0, 0, 102], O, O, O];
    assert_eq!(apply(json!({"antiAlias": "none"}), &faint, 4, 1.0, Affine::IDENTITY, edge, false), [O; 4], "the image's edges, hard 40% black");
    assert_eq!(
        apply(json!({"antiAlias": "none"}), &[K, O, O, O], 4, 1.0, Affine::IDENTITY, edge, false),
        [[0, 0, 0, 191], O, O, O],
        "the image's edges, hard opaque black"
    );
    // Hard-edged 40% black stays clear with smooth effect edges and 60% image overlap.
    let overlap = Rect::new(0.4, 0.0, 1.4, 1.0);
    for resolution in [72, 36] {
        assert_eq!(
            apply(json!({"antiAlias": "art", "resolution": resolution}), &[[0, 0, 0, 102]], 1, 1.0, Affine::IDENTITY, overlap, false),
            [O],
            "smooth effect edges, hard 40% black, {resolution} ppi"
        );
    }
    // An image pixel slightly wider than a raster pixel keeps black at a partially covered corner.
    // Anti-aliased art includes the image's share of each raster pixel; hard-edged art holds its own
    // opacity.
    let corner = Rect::new(0.48, 0.48, 1.48, 1.48);
    let shares = |a: [u8; 4]| a.map(|a| [0, 0, 0, a]);
    for (anti_alias, drawn) in [("art", shares([69, 64, 64, 59])), ("none", [K, K, K, K])] {
        let params = json!({"resolution": 72.0 / 1.01, "antiAlias": anti_alias});
        let got = apply(params, &drawn, 2, 1.0, Affine::IDENTITY, corner, anti_alias != "none");
        assert_eq!(got[0], [0, 0, 0, 69], "the image's corner, {anti_alias}");
    }
    // On white, the image is black and white.
    let white = apply(json!({"background": "white"}), &art, 4, 0.5, Affine::scale(0.5), area, true);
    assert_eq!(white, [W, W, K, K, W, W, K, K, K, K, W, W, K, K, W, W], "white, 200%");
}

#[test]
fn blend_mode_names() {
    use vectorcraft_doc::color::BlendMode;
    assert_eq!(raster::blend_mode("Color-Burn"), BlendMode::ColorBurn);
    assert_eq!(raster::blend_mode("screen"), BlendMode::Screen);
    assert_eq!(raster::blend_mode("???"), BlendMode::Normal);
}

#[test]
fn free_distort_identity_and_corner_move() {
    let id = run("distort.freeDistort", json!({}), &square()).bounds().unwrap();
    assert!(close(id.x0, 0.0, 1e-9) && close(id.x1, 100.0, 1e-9));
    let out = run("distort.freeDistort", json!({"corners": [[0, 0], [1.5, 0], [1, 1], [0, 1]]}), &square());
    let b = out.bounds().unwrap();
    assert!(close(b.x1, 150.0, 1e-6), "{b:?}");
}

/// Free Distort with map `version` 1 moves each anchor and each handle to its place on the bilinear
/// map of the corners and adds no anchor, on straight sides and curves, in every subpath; without a
/// version the whole outline follows the map, in pieces.
#[test]
fn free_distort_moves_each_point_by_itself_with_map_version_1() {
    let mut path = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 50.0));
    path.subpaths.push(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 50.0), Point::new(0.0, 50.0)], true));
    let corners = json!([[0.1, 0.0], [1.0, -0.2], [1.4, 1.0], [0.0, 1.2]]);
    let map = |q: Point| {
        let (u, v) = (q.x / 100.0, q.y / 50.0);
        let at = |tl: f64, tr: f64, br: f64, bl: f64| (1.0 - v) * ((1.0 - u) * tl + u * tr) + v * ((1.0 - u) * bl + u * br);
        Point::new(100.0 * at(0.1, 1.0, 1.4, 0.0), 50.0 * at(0.0, -0.2, 1.0, 1.2))
    };
    let out = run("distort.freeDistort", json!({"corners": corners, "version": 1}), &path);
    assert_eq!(out.subpaths.len(), 2);
    for (got, from) in out.subpaths.iter().zip(&path.subpaths) {
        assert_eq!((got.anchors.len(), got.closed), (from.anchors.len(), from.closed));
        for (g, f) in got.anchors.iter().zip(&from.anchors) {
            for (g, f) in [(g.p, f.p), (g.h_in, f.h_in), (g.h_out, f.h_out)] {
                assert!(g.distance(map(f)) < 1e-9, "{f:?}: {g:?}, not {:?}", map(f));
            }
        }
    }
    // The triangle's long side stays a line.
    assert!(out.subpaths[1].segment_is_line(0));
    for version in [json!(null), json!(0)] {
        let bent = run("distort.freeDistort", json!({"corners": corners, "version": version}), &path);
        assert!(bent.anchor_count() > path.anchor_count(), "version {version}");
    }
}

/// A new Free Distort names no map unless one is given, and a map given as a whole float is stored
/// as the integer.
#[test]
fn a_new_free_distort_keeps_the_map_it_is_given() {
    let version = |p: Value| new_effect("distort.freeDistort", &p).unwrap().params.get("version").cloned();
    assert_eq!(version(json!({})), None);
    assert_eq!(version(json!({"version": 1.0})), Some(json!(1)));
}

#[test]
fn bad_params_fall_back_to_defaults() {
    let out = run("distort.roughen", json!({"size": "abc", "detail": null, "points": 7}), &square());
    assert_eq!(out, run("distort.roughen", json!({}), &square()));
    let out = run("path.offsetPath", json!({"offset": "12 pt"}), &square());
    assert!(close(out.bounds().unwrap().width(), 124.0, 0.1));
}

#[test]
fn a_repeat_of_a_symbol_whose_art_is_a_repeat_shares_the_instance_budget() {
    use std::sync::Arc;
    use vectorcraft_doc::{Document, NodeId, RepeatKind, RepeatSpec, Symbol};
    let unit = || {
        Arc::new(Node::path(
            NodeId(0),
            PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(1.0, 1.0)], true)),
            Appearance::default(),
        ))
    };
    let grid = |source: Arc<Node>, n: u32| {
        let mut g = RepeatSpec::grid(vec![source], 0.0, 0.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut g.kind {
            *rows = n;
            *cols = n;
        }
        g
    };
    let repeat = |r: RepeatSpec| Arc::new(Node::new(NodeId(0), NodeKind::Repeat(r)));
    let instance = |name: &str| Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY }));
    let mut d = Document::new(100.0, 100.0);
    // A 500 × 500 grid as a symbol's art, directly and inside a group; a symbol holding itself.
    d.symbols.push(Symbol { dynamic: false, name: "Grid".into(), art: repeat(grid(unit(), 500)) });
    d.symbols.push(Symbol { dynamic: false, name: "Grouped".into(), art: Arc::new(Node::group(NodeId(0), vec![repeat(grid(unit(), 500))])) });
    d.symbols.push(Symbol { dynamic: false, name: "Loop".into(), art: Arc::new(Node::group(NodeId(0), vec![unit(), instance("Loop")])) });
    d.symbols.push(Symbol { dynamic: false, name: "Small".into(), art: repeat(grid(unit(), 3)) });
    // A 3 × 3 grid of an instance of each: each copy draws 250,000 instances, so one copy fits.
    for name in ["Grid", "Grouped"] {
        let outer = Node::new(NodeId(0), NodeKind::Repeat(grid(instance(name), 3)));
        let kept = expand_live(Some(&d), &outer).len();
        assert!(kept <= 1, "{name}: {kept} copies of 250,000 instances");
    }
    // A symbol holding itself counts no Repeats, and small nests keep every instance.
    let looped = Node::new(NodeId(0), NodeKind::Repeat(grid(instance("Loop"), 3)));
    assert_eq!(expand_live(Some(&d), &looped).len(), 9);
    let small = Node::new(NodeId(0), NodeKind::Repeat(RepeatSpec::mirror(vec![instance("Small")], 90.0, 5.0)));
    assert_eq!(expand_live(Some(&d), &small).len(), 2);
}

#[test]
fn a_distance_parameters_range_comes_from_its_documentation() {
    assert_eq!(length_range("stylize.glowingEdges", "edgeWidth"), Some(1.0..=14.0));
    // The width of a painted stroke is a distance too.
    assert_eq!(length_range("artistic.coloredPencil", "pencilWidth"), Some(1.0..=24.0));
    assert_eq!(length_range("artistic.paintDaubs", "brushSize"), Some(1.0..=50.0));
    assert_eq!(length_range("artistic.paletteKnife", "strokeSize"), Some(1.0..=50.0));
    // A distance documented without a range, and unknown effects and parameters, have none.
    assert_eq!(length_range("path.offsetPath", "offset"), None);
    assert_eq!(length_range("stylize.glowingEdges", "edgeBrightness"), None);
    assert_eq!(length_range("no.such", "edgeWidth"), None);
}

/// A number documented with a range and no unit has that range, and Radial Blur draws an amount past an end as that end.
#[test]
fn a_number_parameters_range_comes_from_its_documentation() {
    assert_eq!(number_range("blur.radial", "amount"), Some(1.0..=100.0));
    for (past, end) in [(0.0, 1.0), (250.0, 100.0)] {
        let drawn = |amount: f64| crate::pixel::parse("blur.radial", &json!({"amount": amount}));
        assert_eq!(drawn(past), drawn(end), "{past}");
    }
    // Distances, raster pixels, numbers without a range, and unknown effects and parameters have none.
    assert_eq!(number_range("stylize.glowingEdges", "edgeWidth"), None);
    assert_eq!(number_range("pixelate.colorHalftone", "maxRadius"), None);
    assert_eq!(number_range("blur.gaussian", "radius"), None);
    assert_eq!(number_range("blur.radial", "method"), None);
    assert_eq!(number_range("no.such", "amount"), None);
}

/// Smart Blur's Threshold is documented in levels, and the effect draws one past an end as that end.
#[test]
fn a_level_parameters_range_comes_from_its_documentation() {
    assert_eq!(level_range("blur.smart", "threshold"), Some(0.1..=100.0));
    for (past, end) in [(0.0, 0.1), (250.0, 100.0)] {
        let drawn = |threshold: f64| crate::pixel::parse("blur.smart", &json!({"threshold": threshold}));
        assert_eq!(drawn(past), drawn(end), "{past}");
    }
    // Distances, plain numbers, and unknown effects and parameters have none.
    assert_eq!(level_range("blur.smart", "radius"), None);
    assert_eq!(level_range("blur.radial", "amount"), None);
    assert_eq!(level_range("blur.smart", "amount"), None);
    assert_eq!(level_range("no.such", "threshold"), None);
}

/// The effects that draw a texture surface have the range they keep its scaling and relief within.
#[test]
fn a_texture_surfaces_scaling_and_relief_have_a_range() {
    for id in ["artistic.roughPastels", "artistic.underpainting", "sketch.conteCrayon", "texture.texturizer"] {
        assert_eq!(texture_surface_range(id, "scaling"), Some(50.0..=200.0), "{id}");
        assert_eq!(texture_surface_range(id, "relief"), Some(0.0..=50.0), "{id}");
        // The effect draws a number past an end as that end.
        for (key, past, end) in [("scaling", 20.0, 50.0), ("scaling", 300.0, 200.0), ("relief", -5.0, 0.0), ("relief", 80.0, 50.0)] {
            assert_eq!(crate::pixel::parse(id, &json!({key: past})), crate::pixel::parse(id, &json!({key: end})), "{id}: {key} {past}");
        }
    }
    assert_eq!(texture_surface_range("distort.glass", "scaling"), Some(50.0..=200.0));
    assert_eq!(texture_surface_range("distort.glass", "relief"), None, "Glass has no relief");
    // Other parameters, a relief without a texture and unknown effects have none.
    assert_eq!(texture_surface_range("distort.glass", "distortion"), None);
    assert_eq!(texture_surface_range("sketch.notePaper", "relief"), None);
    assert_eq!(texture_surface_range("texture.patchwork", "relief"), None);
    assert_eq!(texture_surface_range("no.such", "scaling"), None);
}

#[test]
fn color_halftones_radius_is_in_raster_pixels_not_a_distance() {
    // Pixels of the Document Raster Effects resolution, as public documentation gives it (#3260):
    // no unit setting changes it, so it isn't a distance in points.
    assert_eq!(raster_px_range("pixelate.colorHalftone", "maxRadius"), Some(4.0..=127.0));
    assert!(!is_length("pixelate.colorHalftone", "maxRadius", false));
    assert_eq!(length_range("pixelate.colorHalftone", "maxRadius"), None);
    assert_eq!(raster_px_range("pixelate.colorHalftone", "channel1"), None);
    assert_eq!(raster_px_range("stylize.glowingEdges", "edgeWidth"), None);
    // The effect applies the range's floor to a radius below it.
    assert_eq!(
        crate::pixel::parse("pixelate.colorHalftone", &json!({"maxRadius": 1})),
        crate::pixel::parse("pixelate.colorHalftone", &json!({"maxRadius": 4}))
    );
    // Scale Strokes & Effects scales it with the object, as it does distances.
    let mut e = crate::new_effect("pixelate.colorHalftone", &json!({"maxRadius": 10})).unwrap();
    crate::scale_effect(&mut e, 2.0);
    assert_eq!((e.params["maxRadius"].as_f64(), e.params["channel1"].as_f64()), (Some(20.0), Some(108.0)));
}

#[test]
fn a_pathfinder_effects_precision_is_a_distance_that_scales_with_the_object() {
    for (id, _, _) in PATHFINDER_EFFECTS {
        assert!(is_length(id, "precision", false), "{id}");
        assert_eq!(length_range(id, "precision"), Some(PATHFINDER_EFFECT_PRECISION), "{id}");
        assert!(!is_length(id, "removeRedundantPoints", false) && !is_length(id, "removeUnpainted", false), "{id}");
        // Scale Strokes & Effects scales the tolerance with the geometry it is refit to.
        let mut e = crate::new_effect(id, &json!({"precision": 0.5, "removeUnpainted": true})).unwrap();
        crate::scale_effect(&mut e, 4.0);
        assert_eq!(e.params["precision"].as_f64(), Some(2.0), "{id}");
        assert_eq!(e.params["removeUnpainted"], json!(true), "{id}");
        // An effect saved without the options scales the precision it evaluates with.
        let mut e = crate::new_effect(id, &json!({})).unwrap();
        crate::scale_effect(&mut e, 3.0);
        let scaled = e.params["precision"].as_f64().unwrap_or(f64::NAN);
        assert!((scaled - PathfinderEffectOptions::default().precision * 3.0).abs() < 1e-12, "{id}: {scaled}");
        // A scale past the range and its inverse restore the precision, as with other distances.
        let mut e = crate::new_effect(id, &json!({"precision": 8.0})).unwrap();
        crate::scale_effect(&mut e, 2.0);
        crate::scale_effect(&mut e, 0.5);
        assert_eq!(e.params["precision"].as_f64(), Some(8.0), "{id}");
    }
}

#[test]
fn a_pathfinder_effects_stored_precision_that_is_not_a_number_is_the_default() {
    let d = PathfinderEffectOptions::default().precision;
    for v in [json!(true), json!(false), json!("1abc"), json!("5 pt"), json!(null), json!([2.0])] {
        assert_eq!(PathfinderEffectOptions::from_params(&json!({ "precision": v })).precision, d, "{v}");
    }
    // A number out of range takes its nearest bound.
    assert_eq!(PathfinderEffectOptions::from_params(&json!({"precision": 50.0})).precision, *PATHFINDER_EFFECT_PRECISION.end());
    assert_eq!(PathfinderEffectOptions::from_params(&json!({"precision": 0})).precision, *PATHFINDER_EFFECT_PRECISION.start());
    // Scale Strokes & Effects scales the precision such an effect evaluates with.
    for (id, _, _) in PATHFINDER_EFFECTS {
        for v in [json!(true), json!("1abc")] {
            let mut e = crate::new_effect(id, &json!({ "precision": v })).unwrap();
            crate::scale_effect(&mut e, 3.0);
            let scaled = e.params["precision"].as_f64().unwrap_or(f64::NAN);
            assert!((scaled - d * 3.0).abs() < 1e-12, "{id} {v}: {scaled}");
        }
    }
}

#[test]
fn projecting_a_linked_mask_charges_its_repeat_copies_once() {
    use std::sync::Arc;

    use vectorcraft_doc::NodeId;

    let tile = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default());
    let kind = vectorcraft_doc::RepeatKind::Grid {
        h_spacing: 2.0,
        v_spacing: 2.0,
        rows: 10,
        cols: 10,
        grid_type: vectorcraft_doc::TileType::Grid,
        flip_rows: false,
        flip_cols: false,
    };
    let repeat = Node::new(NodeId(2), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind, source: vec![Arc::new(tile)] }));
    let mut masked = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(repeat, true)));
    let mut art = Node::group(NodeId(4), vec![Arc::new(masked)]);
    // The Repeat hook reserves two nodes for each of the 100 copies: 200 of the 250 allowed.
    let left = std::cell::Cell::new(250_usize);
    let charged = std::cell::Cell::new(0_usize);
    let reserve = |nodes: usize| {
        charged.set(charged.get() + nodes);
        left.get().checked_sub(nodes).is_some_and(|rest| {
            left.set(rest);
            true
        })
    };
    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
    assert!(project_leaves_reserving(&mut art, &h, None, &reserve), "charged {}", charged.get());
    assert_eq!(charged.get(), 200);
    let mask = art.children().and_then(|c| c.first()).and_then(|m| m.extras().mask.as_ref());
    assert!(mask.is_some_and(|m| !matches!(m.art.kind, NodeKind::Repeat(_))), "the mask's Repeat is expanded");
}

fn mask_clip_blend() -> Node {
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeId};

    let key = |id, x| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()));
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(8), ..Default::default() });
    Node::new(NodeId(3), NodeKind::Blend { children: vec![key(1, 0.0), key(2, 20.0)], spec })
}

fn linked_mask_with_clip(clip: Node) -> Node {
    use std::sync::Arc;
    use vectorcraft_doc::{NodeId, OpacityMask};

    let mut masked = Node::path(NodeId(201), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art());
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(clipfx::clip_group(100, clip), true)));
    Node::group(NodeId(202), vec![Arc::new(masked)])
}

#[test]
fn a_projection_carries_a_gradient_placed_past_its_horizon_with_its_path() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, Paint};
    // The horizon is at x = 100, and the map is (x, y) / (1 - x / 100).
    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.01, 0.0, 1.0]]);
    let mut paint = GradientPaint::new(Gradient::new(GradientKind::Radial, vec![]));
    paint.geom = Some(GradientGeom { start: Point::new(150.0, 10.0), end: Point::new(160.0, 10.0), aspect: 1.0, focal: None });
    let look = Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
    let mut n = Node::path(vectorcraft_doc::NodeId(1), shapes::rectangle(Rect::new(40.0, 0.0, 60.0, 20.0)), look);
    project_leaves(&mut n, &h, None);
    let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("a gradient") };
    // At the center (50, 10) the map gives (100, 20), and x grows by 4 and y by 0.4 for each point to
    // the right.
    let start = g.geom.expect("placed").start;
    assert!(start.distance(Point::new(500.0, 60.0)) < 1e-9, "{start:?}");
}

fn assert_projected_mask_clip_region(plain: Node, effected: Node) {
    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
    let region = |art: &Node| {
        let mask = art.children().unwrap()[0].extras().mask.as_ref().unwrap();
        crate::clip_outline(&mask.art.children().unwrap()[0]).expect("a clipping region").0
    };
    let mut ordinary = linked_mask_with_clip(effected);
    let mut reserved = ordinary.clone();
    let mut plain = linked_mask_with_clip(plain);
    project_leaves(&mut ordinary, &h, None);
    project_leaves(&mut plain, &h, None);
    assert!(project_leaves_reserving(&mut reserved, &h, None, &|_| true));
    let (expected, actual, plain) = (region(&ordinary), region(&reserved), region(&plain));
    let (p, q) = (expected.bounding_box(), actual.bounding_box());
    for edge in [p.x0 - q.x0, p.y0 - q.y0, p.x1 - q.x1, p.y1 - q.y1] {
        assert!(edge.abs() < 1e-3, "{p:?} and {q:?}");
    }
    assert!((actual.area().abs() - expected.area().abs()).abs() < 0.1);
    assert!((expected.area().abs() - plain.area().abs()).abs() > 0.1, "Offset Path changes the clipping region");
}

#[test]
fn projecting_a_linked_mask_keeps_live_clipping_effects() {
    use std::sync::Arc;
    use vectorcraft_doc::{NodeId, RepeatKind, RepeatSpec};

    let tile = Arc::new(Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let mut repeat = RepeatSpec::grid(vec![tile], 20.0, 20.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
    (*rows, *cols) = (2, 2);
    for plain in [mask_clip_blend(), Node::new(NodeId(5), NodeKind::Repeat(repeat))] {
        let mut effected = plain.clone();
        effected.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
        assert_projected_mask_clip_region(plain, effected);
    }
}

#[test]
fn projecting_a_linked_mask_charges_its_blend_clipping_region_once() {
    let mut blend = mask_clip_blend();
    blend.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
    let art = linked_mask_with_clip(blend);
    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
    for budget in [10_usize, 11] {
        let mut projected = art.clone();
        let remaining = std::cell::Cell::new(budget);
        let reserve = |nodes| {
            let Some(left) = remaining.get().checked_sub(nodes) else { return false };
            remaining.set(left);
            true
        };
        assert_eq!(project_leaves_reserving(&mut projected, &h, None, &reserve), budget == 11);
        assert_eq!(remaining.get(), 0);
    }
}

/// The blend steps that only make a clipping region do not pay for the outlines of the type beside
/// them, in a Repeat with an effect of its own: each step adds to what the mask is charged.
#[test]
fn projecting_a_linked_mask_charges_a_clipping_region_apart_from_outlined_type() {
    use std::sync::Arc;
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, NodeId, OpacityMask, RepeatKind, RepeatSpec, TextObject};

    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
    let charged = |steps: u32, grouped: bool| {
        let mut clip = mask_clip_blend();
        let NodeKind::Blend { spec, .. } = &mut clip.kind else { panic!("a blend") };
        spec.spacing = vectorcraft_doc::BlendSpacing::Steps(steps);
        clip.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
        let mut source = clipfx::clip_group(100, clip);
        // Each outlines to a group of three paths, one per run: far more objects than the region has steps.
        let letters = (0..40).map(|i| {
            let mut text = TextObject::point(Point::new(0.0, 10.0), "A", CharStyle::default());
            for red in [0.5, 1.0] {
                let mut run = text.runs[0].clone();
                run.style.fill = Paint::solid(Color::rgb(red, 0.0, 0.0));
                text.runs.push(run);
            }
            Arc::new(Node::new(NodeId(300 + i), NodeKind::Text(Box::new(text))))
        });
        source.children_mut().unwrap().extend(letters);
        let mut repeat = RepeatSpec::grid(vec![Arc::new(source)], 20.0, 20.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 1);
        let mut mask = Node::new(NodeId(400), NodeKind::Repeat(repeat));
        mask.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1})));
        if grouped {
            mask = Node::group(NodeId(401), vec![Arc::new(mask)]);
        }
        let mut masked = Node::path(NodeId(201), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art());
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        let mut art = Node::group(NodeId(202), vec![Arc::new(masked)]);
        let total = std::cell::Cell::new(0_usize);
        let reserve = |nodes: usize| {
            total.set(total.get() + nodes);
            true
        };
        assert!(project_leaves_reserving(&mut art, &h, None, &reserve), "in a group: {grouped}");
        total.get()
    };
    for grouped in [false, true] {
        let (few, many) = (charged(2, grouped), charged(8, grouped));
        assert!(many >= few + 6, "in a group: {grouped}, {few} with 2 steps and {many} with 8");
    }
}

/// Print artwork draws a symbol instance left in it on the plane with its linked mask, and the effects of
/// a gradient mesh run before the plane.
#[test]
fn projecting_print_artwork_takes_an_instances_mask_and_a_meshs_effects_along() {
    use std::sync::Arc;

    use vectorcraft_doc::NodeId;

    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]);
    let mut dot = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
    let shown = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
    dot.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shown, true)));
    let square = shapes::rectangle(Rect::new(40.0, 0.0, 60.0, 20.0));
    let mesh = vectorcraft_doc::GradientMesh::for_path_with(&square, 1, 1, &|_| (vectorcraft_doc::color::Color::BLACK, 1.0)).unwrap();
    let mut mesh = Node::new(NodeId(3), NodeKind::Mesh(mesh));
    mesh.appearance.effects.push(crate::new_effect("distort.transform", &json!({"moveH": 50})).unwrap());
    let mut art = Node::group(NodeId(4), vec![Arc::new(dot), Arc::new(mesh)]);
    assert!(project_leaves_reserving(&mut art, &h, None, &|_| true));

    let right = |n: &Node| n.geometric_bounds().unwrap().x1;
    let [dot, mesh] = art.children().unwrap().as_slice() else { panic!("two objects") };
    assert!(dot.projection().is_some());
    let mask = right(&dot.extras().mask.as_ref().unwrap().art);
    assert!((mask - 20.0 / 1.1).abs() < 0.05, "the mask: {mask}");
    // The effect moves the right side to 110 first.
    assert!((right(mesh) - 110.0 / 1.55).abs() < 0.05, "the mesh: {}", right(mesh));
}

/// A Repeat with an effect of its own in a linked mask is charged as one without, and generating
/// it stops at the first refusal, as the mask's art itself and in a group in it.
#[test]
fn projecting_a_linked_mask_charges_a_repeat_with_effects_while_it_is_made() {
    use std::sync::Arc;

    use vectorcraft_doc::NodeId;

    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
    // The calls that charge objects, as (count, accepted), when `allowed` objects fit.
    let charges = |effects: bool, grouped: bool, allowed: usize| {
        let tile = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default());
        let kind = vectorcraft_doc::RepeatKind::Grid {
            h_spacing: 2.0,
            v_spacing: 2.0,
            rows: 10,
            cols: 10,
            grid_type: vectorcraft_doc::TileType::Grid,
            flip_rows: false,
            flip_cols: false,
        };
        let mut mask = Node::new(NodeId(2), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind, source: vec![Arc::new(tile)] }));
        if effects {
            mask.appearance.effects.push(fx("path.offsetPath", json!({ "offset": 0.25 })));
        }
        if grouped {
            mask = Node::group(NodeId(5), vec![Arc::new(mask)]);
        }
        let mut masked = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        let mut art = Node::group(NodeId(4), vec![Arc::new(masked)]);
        let (left, calls) = (std::cell::Cell::new(allowed), std::cell::RefCell::new(vec![]));
        let reserve = |nodes: usize| {
            let rest = left.get().checked_sub(nodes);
            if nodes > 0 {
                calls.borrow_mut().push((nodes, rest.is_some()));
            }
            left.set(rest.unwrap_or(left.get()));
            rest.is_some()
        };
        let complete = project_leaves_reserving(&mut art, &h, None, &reserve);
        (complete, calls.into_inner())
    };
    for grouped in [false, true] {
        let (complete, plain) = charges(false, grouped, 250);
        assert!(complete, "in a group: {grouped}");
        let total: usize = plain.iter().map(|(nodes, _)| nodes).sum();
        assert_eq!(charges(true, grouped, 250), (true, plain), "in a group: {grouped}");
        // One object too few: the call that refuses is the one the Repeat makes, not a charge for
        // all of its finished art.
        let short = charges(false, grouped, total - 1);
        assert!(!short.0, "in a group: {grouped}");
        assert_eq!(charges(true, grouped, total - 1), short, "in a group: {grouped}");
        assert_eq!(short.1.iter().filter(|(_, accepted)| !accepted).count(), 1, "in a group: {grouped}");
    }
}
