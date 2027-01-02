use super::*;
use crate::{Appearance, Node, Selection};
use craft_geom::shapes;
use std::sync::Arc;
use vectorcraft_color::{Color, Paint};

#[test]
fn hits_topmost() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let a = d.alloc_id();
    d.insert(Some(l), 9, Node::path(a, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art())).unwrap();
    let b = d.alloc_id();
    d.insert(Some(l), 9, Node::path(b, shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)), Appearance::default_art())).unwrap();
    let h = hit_test(&d, Point::new(30.0, 30.0), HitOptions::default()).unwrap();
    assert_eq!(h.leaf, b);
    assert_eq!(h.kind, HitKind::Fill);
    let h = hit_test(&d, Point::new(10.0, 10.0), HitOptions::default()).unwrap();
    assert_eq!(h.leaf, a);
    assert!(hit_test(&d, Point::new(150.0, 150.0), HitOptions::default()).is_none());
    // Outline mode: interior misses.
    assert!(hit_test(&d, Point::new(10.0, 10.0), HitOptions { outline: true, ..Default::default() }).is_none());
    assert!(hit_test(&d, Point::new(0.5, 10.0), HitOptions { outline: true, ..Default::default() }).is_some());
}

#[test]
fn unfilled_interior_misses() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let a = d.alloc_id();
    d.insert(
        Some(l),
        9,
        Node::path(a, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0)),
    )
    .unwrap();
    assert!(hit_test(&d, Point::new(25.0, 25.0), HitOptions::default()).is_none());
    assert!(hit_test(&d, Point::new(50.5, 25.0), HitOptions::default()).is_some());
}

/// The selection tools' options with unfilled closed paths hit inside.
const INTERIORS: HitOptions = HitOptions { unfilled_interiors: true, ..SELECTING };

/// A path of `points` with a black stroke and no fill, inserted at the top of the first layer.
fn stroked(d: &mut Document, points: &[(f64, f64)], closed: bool) -> NodeId {
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let pts: Vec<Point> = points.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, closed));
    d.insert(Some(l), 99, Node::path(id, path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0))).unwrap();
    id
}

const FRAME: [(f64, f64); 4] = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];

/// Transform Each needs two whole objects with no selected anchors or ruler guides.
#[test]
fn transform_each_key_needs_two_whole_objects() {
    let mut d = Document::new(200.0, 200.0);
    let other = stroked(&mut d, &FRAME, true);
    let key = d.alloc_id();
    let child = d.alloc_id();
    let layer = d.layers[0].id;
    let path = Node::path(child, shapes::rectangle(Rect::new(120.0, 120.0, 160.0, 160.0)), Appearance::default_art());
    d.insert(Some(layer), 0, Node::group(key, vec![Arc::new(path)])).unwrap();
    let guide = d.add_ruler_guide(&crate::Guide::new(false, 110.0));

    let mut selection = Selection { objects: vec![key, other], key: Some(key), ..Selection::default() };
    assert_eq!(transform_each_key(&d, &selection), Some(key));
    selection.anchors.insert(other, [(0, 0)].into());
    assert_eq!(transform_each_key(&d, &selection), None, "direct-selected anchor");
    selection.anchors.clear();
    selection.toggle_guide(guide);
    assert_eq!(transform_each_key(&d, &selection), None, "selected ruler guide");
    selection.toggle_guide(guide);
    selection.objects = vec![key];
    assert_eq!(transform_each_key(&d, &selection), None, "one object");
    selection.objects.push(child);
    assert_eq!(transform_each_key(&d, &selection), None, "one object and its child");
}

#[test]
fn an_unfilled_closed_path_is_hit_inside_unless_by_path_only_or_in_outline() {
    let mut d = Document::new(200.0, 200.0);
    let frame = stroked(&mut d, &FRAME, true);
    let at = |opt: HitOptions| hit_test(&d, Point::new(50.0, 50.0), opt).map(|h| h.leaf);
    assert_eq!(at(INTERIORS), Some(frame));
    assert_eq!(at(SELECTING), None, "without the option, the interior misses");
    assert_eq!(at(HitOptions { path_only: true, ..INTERIORS }), None, "Object Selection by Path Only");
    assert_eq!(at(HitOptions { outline: true, ..INTERIORS }), None, "Outline view");
    assert_eq!(objects_at(&d, Point::new(50.0, 50.0), INTERIORS, None), vec![frame]);
    assert!(objects_at(&d, Point::new(150.0, 50.0), INTERIORS, None).is_empty(), "outside it");
}

#[test]
fn an_open_path_is_not_hit_inside() {
    let mut d = Document::new(200.0, 200.0);
    stroked(&mut d, &FRAME, false);
    assert_eq!(hit_test(&d, Point::new(50.0, 50.0), INTERIORS), None);
}

/// What a click paints over comes first: an object drawn inside an unfilled frame above it is hit
/// where it paints, and the frame elsewhere inside; Select Behind lists the frame after it.
#[test]
fn art_inside_an_unfilled_frame_above_it_is_hit_before_the_frame() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let dot = d.alloc_id();
    d.insert(Some(l), 0, Node::path(dot, shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), Appearance::default_art())).unwrap();
    let frame = stroked(&mut d, &FRAME, true);
    let at = |d: &Document, x: f64| hit_test(d, Point::new(x, 50.0), INTERIORS).map(|h| h.leaf);
    assert_eq!(at(&d, 50.0), Some(dot));
    assert_eq!(at(&d, 20.0), Some(frame));
    assert_eq!(objects_at(&d, Point::new(50.0, 50.0), INTERIORS, None), vec![dot, frame]);
    // The topmost of two unfilled frames is hit inside both.
    let inner = stroked(&mut d, &[(10.0, 10.0), (90.0, 10.0), (90.0, 90.0), (10.0, 90.0)], true);
    assert_eq!(at(&d, 20.0), Some(inner));
    assert_eq!(at(&d, 5.0), Some(frame));
}

#[test]
fn an_unfilled_compound_path_is_hit_inside_its_members_but_not_its_holes() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let look = || Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let ring = |id, r: Rect| Arc::new(Node::path(id, shapes::rectangle(r), look()));
    let (id, outer, hole) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let members = vec![ring(outer, Rect::new(0.0, 0.0, 100.0, 100.0)), ring(hole, Rect::new(30.0, 30.0, 70.0, 70.0))];
    let mut compound = Node::new(id, NodeKind::Compound { children: members, rule: FillRule::EvenOdd });
    compound.appearance = look().into();
    d.insert(Some(l), 0, compound).unwrap();
    let at = |x: f64| hit_test(&d, Point::new(x, 50.0), INTERIORS).map(|h| h.leaf);
    assert_eq!(at(15.0), Some(id));
    assert_eq!(at(50.0), None, "in the hole");
}

#[test]
fn guides_and_clipping_paths_are_not_hit_inside() {
    let mut d = Document::new(200.0, 200.0);
    let guide = stroked(&mut d, &FRAME, true);
    if let Some(NodeKind::Path { guide: g, .. }) = d.node_mut(guide).map(|n| &mut n.kind) {
        *g = true;
    }
    assert_eq!(hit_test(&d, Point::new(50.0, 50.0), INTERIORS), None, "a guide");
    // A clip group whose art covers only part of its unfilled clipping path.
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let (g, clip, art) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let mut mask = Node::path(clip, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut mask.kind {
        *clipping = true;
    }
    let picture = Node::path(art, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::default_art());
    d.insert(Some(l), 0, Node::new(g, NodeKind::Group { children: vec![Arc::new(mask), Arc::new(picture)], clip: true })).unwrap();
    let at = |x: f64| hit_test(&d, Point::new(x, 50.0), INTERIORS).map(|h| h.leaf);
    assert_eq!(at(25.0), Some(art));
    assert_eq!(at(75.0), None, "inside the mask where no art paints");
    assert!(objects_at(&d, Point::new(75.0, 50.0), INTERIORS, None).is_empty());
}

/// A repeat's copies of an unfilled frame are hit inside, and the copies of a clip group's unfilled
/// compound clipping path are not.
#[test]
fn a_repeat_is_hit_inside_its_unfilled_copies_but_not_inside_their_masks() {
    let look = || Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let kind = crate::pattern::RepeatKind::Grid {
        h_spacing: 20.0,
        v_spacing: 20.0,
        rows: 1,
        cols: 2,
        grid_type: crate::pattern::TileType::Grid,
        flip_rows: false,
        flip_cols: false,
    };
    let repeat = |d: &mut Document, source: Node| {
        let r = d.alloc_id();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, Node::new(r, NodeKind::Repeat(crate::pattern::RepeatSpec { kind: kind.clone(), source: vec![Arc::new(source)] })))
            .unwrap();
        r
    };
    // Copies at 0..40 and 60..100.
    let mut d = Document::new(300.0, 200.0);
    let frame = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look());
    let r = repeat(&mut d, frame);
    assert_eq!(hit_test(&d, Point::new(80.0, 20.0), INTERIORS).map(|h| h.leaf), Some(r));
    assert_eq!(hit_test(&d, Point::new(50.0, 20.0), INTERIORS), None, "between the copies");
    let mut d = Document::new(300.0, 200.0);
    let ring = |id, r: Rect| Arc::new(Node::path(id, shapes::rectangle(r), look()));
    let members = vec![ring(d.alloc_id(), Rect::new(0.0, 0.0, 40.0, 40.0)), ring(d.alloc_id(), Rect::new(5.0, 5.0, 35.0, 35.0))];
    let mut mask = Node::new(d.alloc_id(), NodeKind::Compound { children: members, rule: FillRule::NonZero });
    mask.appearance = look().into();
    let picture = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 40.0)), Appearance::default_art());
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(picture)]);
    clip.set_clips(true);
    let r = repeat(&mut d, clip);
    assert_eq!(hit_test(&d, Point::new(65.0, 20.0), INTERIORS).map(|h| h.leaf), Some(r), "on the clipped art");
    assert_eq!(hit_test(&d, Point::new(80.0, 20.0), INTERIORS), None, "inside the mask where no art paints");
}

/// Direct Selection in a dynamic symbol's art picks parts as a click on the document does: what
/// paints first, then an unfilled frame inside; an unfilled compound clipping path by its outline.
#[test]
fn symbol_art_parts_are_picked_inside_unfilled_frames_after_what_paints() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let look = || Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let dot = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), Appearance::default_art());
    let frame = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look());
    let ring = |id, r: Rect| Arc::new(Node::path(id, shapes::rectangle(r), look()));
    let (mask_id, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let members = vec![ring(a, Rect::new(150.0, 0.0, 250.0, 100.0)), ring(b, Rect::new(160.0, 10.0, 240.0, 90.0))];
    let mut mask = Node::new(mask_id, NodeKind::Compound { children: members, rule: FillRule::NonZero });
    mask.appearance = look().into();
    let picture = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(150.0, 0.0, 180.0, 100.0)), Appearance::default_art());
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(picture)]);
    clip.set_clips(true);
    let root = Node::group(d.alloc_id(), vec![Arc::new(dot), Arc::new(frame), Arc::new(clip)]);
    d.symbols.push(crate::Symbol { dynamic: true, name: "Framed".into(), art: Arc::new(root) });
    let inst = d.alloc_id();
    d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Framed".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    let n = d.node(inst).unwrap();
    let at = |x: f64| symbol_part_at(&d, n, Point::new(x, 50.0), INTERIORS);
    assert_eq!(at(50.0), Some(vec![0]), "the dot under the frame");
    assert_eq!(at(20.0), Some(vec![1]), "inside the frame");
    assert_eq!(at(220.0), None, "inside the clipping path where no art paints");
}

/// An open path with a black stroke and no fill, from (`o`, 0) to (100, `o`) to (100, 100): its box
/// holds (50, 50), and it is drawn nowhere near that point.
fn open_corner(d: &mut Document, o: f64) -> Node {
    let pts = [Point::new(o, 0.0), Point::new(100.0, o), Point::new(100.0, 100.0)];
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, false));
    Node::path(d.alloc_id(), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0))
}

/// How many leaves [`hit_leaf`] tested while `f` ran, with its result.
fn leaves_tested<R>(f: impl FnOnce() -> R) -> (R, usize) {
    LEAVES_TESTED.with(|c| c.set(0));
    let r = f();
    (r, LEAVES_TESTED.with(std::cell::Cell::get))
}

/// A selection click that hits nothing, where no unfilled closed path holds the point, walks the
/// document once: looking inside unfilled closed paths tests no more leaves than a click without
/// it. An unfilled closed path that holds the point is still hit inside.
#[test]
fn a_selection_click_that_hits_nothing_walks_the_document_once() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    for i in 0..10 {
        let corner = open_corner(&mut d, f64::from(i));
        d.insert(Some(l), 99, corner).unwrap();
    }
    let p = Point::new(50.0, 50.0);
    let (hit, without) = leaves_tested(|| hit_test(&d, p, SELECTING));
    assert_eq!(hit, None);
    assert_eq!(without, 10);
    let (hit, with) = leaves_tested(|| hit_test(&d, p, INTERIORS));
    assert_eq!(hit, None);
    assert_eq!(with, without, "hit_test");
    let (tops, with) = leaves_tested(|| objects_at(&d, p, INTERIORS, None));
    assert!(tops.is_empty());
    assert_eq!(with, without, "objects_at");
    // An unfilled frame below them that holds the point: the second walk finds it.
    let frame = d.alloc_id();
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    d.insert(Some(l), 0, Node::path(frame, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look)).unwrap();
    assert_eq!(hit_test(&d, p, INTERIORS).map(|h| h.leaf), Some(frame));
    assert_eq!(objects_at(&d, p, INTERIORS, None), vec![frame]);
}

/// Asked for in two steps, the hit without and then with unfilled interiors is the one a hit test gives, and both
/// together test no more leaves than one hit test with them: over nothing, inside an unfilled path and over a stroke.
#[test]
fn a_hit_test_in_two_steps_tests_the_leaves_of_one() {
    let mut d = Document::new(300.0, 300.0);
    for i in 0..10 {
        let corner = open_corner(&mut d, f64::from(i));
        d.insert(Some(d.layers[0].id), 99, corner).unwrap();
    }
    let frame = d.alloc_id();
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, Node::path(frame, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), look)).unwrap();
    for (p, interior) in [(Point::new(250.0, 250.0), false), (Point::new(50.0, 50.0), true), (Point::new(200.0, 150.0), false)] {
        let (both, at_once) = leaves_tested(|| hit_test(&d, p, INTERIORS));
        let ((first, rest), in_steps) = leaves_tested(|| {
            let (hit, passed) = hit_test_noting_unfilled_interiors(&d, p, SELECTING);
            assert_eq!(passed, interior, "{p:?}");
            (hit, passed.then(|| hit_test_in_unfilled_interiors(&d, p, SELECTING)).flatten())
        });
        assert_eq!(first, hit_test(&d, p, SELECTING), "{p:?}");
        assert_eq!(first.or(rest), both, "{p:?}");
        assert_eq!(in_steps, at_once, "{p:?}");
    }
    // By path only and in Outline view no hit test looks inside, so there is no second step.
    for opt in [HitOptions { path_only: true, ..INTERIORS }, HitOptions { outline: true, ..INTERIORS }] {
        assert_eq!(hit_test_noting_unfilled_interiors(&d, Point::new(50.0, 50.0), opt), (None, false));
    }
}

/// A hit test that does not look inside unfilled closed paths measures none of their interiors.
#[test]
fn a_hit_test_without_unfilled_interiors_measures_no_interior() {
    let mut d = Document::new(200.0, 200.0);
    stroked(&mut d, &FRAME, true);
    let p = Point::new(50.0, 50.0);
    let probed = |f: &dyn Fn()| {
        INTERIORS_PROBED.with(|c| c.set(0));
        f();
        INTERIORS_PROBED.with(std::cell::Cell::get)
    };
    assert_eq!(probed(&|| assert_eq!(hit_test(&d, p, SELECTING), None)), 0, "hit_test");
    assert_eq!(probed(&|| assert!(objects_at(&d, p, SELECTING, None).is_empty())), 0, "objects_at");
    assert_eq!(probed(&|| assert_eq!(hit_test(&d, p, HitOptions { path_only: true, ..INTERIORS }), None)), 0, "by path only");
    assert_eq!(probed(&|| assert!(hit_test(&d, p, INTERIORS).is_some())), 1, "looking inside");
}

/// Direct Selection on a dynamic symbol's instance that picks no part of its art, where no
/// unfilled closed path of the art holds the point, walks the art once.
#[test]
fn a_symbol_part_pick_that_hits_nothing_walks_the_art_once() {
    let mut d = Document::new(200.0, 200.0);
    let corners: Vec<Arc<Node>> = (0..10).map(|i| Arc::new(open_corner(&mut d, f64::from(i)))).collect();
    let root = Node::group(d.alloc_id(), corners);
    d.symbols.push(crate::Symbol { dynamic: true, name: "Corners".into(), art: Arc::new(root) });
    let l = d.layers[0].id;
    let inst = d.alloc_id();
    d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Corners".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    let n = d.node(inst).unwrap();
    let p = Point::new(50.0, 50.0);
    let (part, without) = leaves_tested(|| symbol_part_at(&d, n, p, SELECTING));
    assert_eq!(part, None);
    assert!(without >= 10, "{without} leaves tested");
    let (part, with) = leaves_tested(|| symbol_part_at(&d, n, p, INTERIORS));
    assert_eq!(part, None);
    assert_eq!(with, without);
}

#[test]
fn long_plain_stroke_hits_its_middle_and_curved_end() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&(0..=4097).map(|i| Point::new(i as f64 * 10.0, 0.0)).collect::<Vec<_>>(), false);
    sp.anchors[4096].h_out = Point::new(40960.0, 100.0);
    sp.anchors[4097].h_in = Point::new(40970.0, 100.0);
    sp.anchors.push(craft_geom::Anchor::corner(Point::new(40970.0, 100.0)));
    sp.anchors.push(craft_geom::Anchor::corner(Point::new(0.0, 100.0)));
    let path = craft_geom::PathData::single(sp);
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    d.insert(Some(l), 0, Node::path(id, path, look)).unwrap();
    let outline = HitOptions { outline: true, ..Default::default() };
    for point in [Point::new(20485.0, 0.0), Point::new(40965.0, 75.0)] {
        assert_eq!(hit_test(&d, point, HitOptions::default()).map(|h| h.kind), Some(HitKind::Stroke));
        assert_eq!(hit_test(&d, point, outline).map(|h| h.kind), Some(HitKind::Outline));
    }
    assert!(hit_test(&d, Point::new(20485.0, 50.0), HitOptions::default()).is_none());
}

#[test]
fn coincident_anchors_remain_hittable_as_an_outline() {
    let mut d = Document::new(200.0, 200.0);
    let id = d.alloc_id();
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(50.0, 50.0); 2], false));
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    d.insert(d.layers.first().map(|l| l.id), 0, Node::path(id, path, look)).unwrap();
    let at = Point::new(50.0, 50.0);
    assert_eq!(hit_test(&d, at, HitOptions::default()).map(|h| h.kind), Some(HitKind::Outline));
    assert_eq!(hit_test(&d, at, HitOptions { outline: true, ..Default::default() }).map(|h| h.kind), Some(HitKind::Outline));
}

/// #1103: a marquee drawn over a background picks what is on it, not the background, whose
/// outline it doesn't touch.
#[test]
fn a_marquee_inside_a_background_leaves_the_background() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let (back, small) = (d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 0, Node::path(back, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art())).unwrap();
    d.insert(Some(l), 1, Node::path(small, shapes::rectangle(Rect::new(50.0, 50.0, 60.0, 60.0)), Appearance::default_art())).unwrap();
    assert_eq!(marquee(&d, Rect::new(40.0, 40.0, 70.0, 70.0), None, false), vec![small]);
    // Reaching the background's edge takes it too.
    assert_eq!(marquee(&d, Rect::new(-5.0, 40.0, 70.0, 70.0), None, false), vec![back, small]);
}

#[test]
fn group_top_object() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let a = d.alloc_id();
    let g = d.alloc_id();
    let p = Node::path(a, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
    d.insert(Some(l), 0, Node::group(g, vec![Arc::new(p)])).unwrap();
    let h = hit_test(&d, Point::new(10.0, 10.0), HitOptions::default()).unwrap();
    assert_eq!(h.leaf, a);
    assert_eq!(h.top_object(None), g);
    assert_eq!(h.top_object(Some(g)), a);
    assert_eq!(marquee(&d, Rect::new(-5.0, -5.0, 5.0, 5.0), None, false), vec![g]);
    assert_eq!(marquee(&d, Rect::new(-5.0, -5.0, 5.0, 5.0), None, true), vec![a]);
    assert!(marquee(&d, Rect::new(100.0, 100.0, 105.0, 105.0), None, false).is_empty());
}

/// The art of a 200 pt wide rectangle clipped to its left half (0..100 × 0..100): the mask and
/// the art, in that order.
fn half_clipped(d: &mut Document) -> (Node, Node) {
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Appearance::default_art());
    (mask, art)
}

/// A stand-in for the engine's [`ClipRegion`]: with an effect named `test.move` in the clipping
/// path, its first shape moved 100 pt right; with one named `test.empty`, no region left to clip
/// by; with one named `test.refused`, none because its art is past the generation budget; without
/// any of these, no geometry effect.
fn moved_clip_region(clip: &Node) -> Option<Option<(BezPath, FillRule)>> {
    let (mut moves, mut empty, mut refused) = (false, false, false);
    clip.walk(&mut |n| {
        moves |= n.appearance.effects.iter().any(|e| e.visible && e.id == "test.move");
        empty |= n.appearance.effects.iter().any(|e| e.visible && e.id == "test.empty");
        refused |= n.appearance.effects.iter().any(|e| e.visible && e.id == "test.refused");
    });
    if refused {
        crate::live::with_generation_budget(0, || crate::live::charge_generated(1));
    }
    if empty || refused {
        return Some(None);
    }
    if !moves {
        return None;
    }
    Some(clip_regions(clip).into_iter().next().map(|(mut bp, rule)| {
        bp.apply_affine(craft_geom::Affine::translate((100.0, 0.0)));
        (bp, rule)
    }))
}

/// A visible effect named `test.move`, which [`moved_clip_region`] reads as moving the region.
fn test_move() -> crate::Effect {
    crate::Effect { id: "test.move".into(), params: serde_json::json!({}), visible: true }
}

#[test]
fn blend_anchor_clipping_follows_live_regions_and_scoped_layer_preview() {
    set_clip_region(moved_clip_region);
    let mut d = Document::new(300.0, 200.0);
    let layer = d.layers[0].id;
    let (mut mask, art) = half_clipped(&mut d);
    mask.appearance.effects.push(test_move());
    let (group, mask_id, art_id) = (d.alloc_id(), mask.id, art.id);
    let mut clip = Node::group(group, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    d.insert(Some(layer), 0, clip).unwrap();
    let plain = Point::new(50.0, 50.0);
    let moved = Point::new(150.0, 50.0);
    let allowed = |d: &Document, p, opt| ancestor_clips_contain(d, art_id, p, opt);
    assert!(allowed(&d, moved, HitOptions::default()));
    assert!(!allowed(&d, plain, HitOptions::default()));
    let outline = HitOptions { outline: true, ..Default::default() };
    assert!(allowed(&d, plain, outline));
    assert!(allowed(&d, moved, outline));
    assert!(ancestor_clips_contain(&d, mask_id, plain, HitOptions::default()), "a clipping path is exempt from its own region");
    if let NodeKind::Layer { preview, .. } = &mut d.node_mut(layer).unwrap().kind {
        *preview = false;
    }
    assert!(allowed(&d, plain, HitOptions::default()));
    assert!(allowed(&d, moved, HitOptions::default()));
    for opt in [
        HitOptions { ignore_layer_preview: true, ..Default::default() },
        HitOptions { scope: Some(group), ..Default::default() },
        HitOptions { scope: Some(layer), ..Default::default() },
    ] {
        assert!(allowed(&d, moved, opt));
        assert!(!allowed(&d, plain, opt));
    }
    d.node_mut(mask_id).unwrap().appearance.effects[0].id = "test.empty".into();
    let scoped = HitOptions { scope: Some(group), ..Default::default() };
    assert!(!allowed(&d, moved, scoped));
    assert!(!allowed(&d, plain, scoped), "an effect returning no region exposes no anchors");
}

/// Masks prepared with a [`TypeRegion`] use it for a mask of type and for a group that holds type, and
/// keep it for the next query. A mask without type, and art tested by plain shapes, do not use it.
#[test]
fn masks_by_type_outlines_use_the_given_region_only_for_type() {
    fn right_half(_: &Node) -> Option<(BezPath, FillRule)> {
        Some((shapes::rectangle(Rect::new(100.0, 0.0, 200.0, 100.0)).to_bezpath(), FillRule::NonZero))
    }
    let (left, right) = (Point::new(50.0, 50.0), Point::new(150.0, 50.0));
    let evaluated = || CLIPS_EVALUATED.with(std::cell::Cell::get);
    for (type_mask, in_group) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut d = Document::new(300.0, 200.0);
        let layer = d.layers[0].id;
        let (mut mask, art) = half_clipped(&mut d);
        if type_mask {
            let type_object = crate::TextObject::point(Point::new(0.0, 80.0), "O", Default::default());
            mask = Node::new(mask.id, NodeKind::Text(Box::new(type_object)));
        }
        if in_group {
            mask = Node::group(d.alloc_id(), vec![Arc::new(mask)]);
        }
        let id = art.id;
        let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
        clip.set_clips(true);
        d.insert(Some(layer), 0, clip).unwrap();
        let shows = |opt| {
            let masks = AncestorClips::by_type_outlines(&d, id, opt, right_half);
            [left, right].map(|p| masks.contains(p))
        };
        let before = evaluated();
        assert_eq!(shows(HitOptions::default()), [!type_mask, type_mask], "in a group: {in_group}");
        assert_eq!(shows(HitOptions::default()), [!type_mask, type_mask], "in a group: {in_group}");
        assert_eq!(evaluated() - before, usize::from(type_mask), "in a group: {in_group}");
        assert_eq!(shows(HitOptions { outline: true, ..Default::default() }), [true, true], "Outline view has no masks");
        // A template layer keeps its masks in Outline view and draws them as in Preview.
        if let NodeKind::Layer { template, .. } = &mut d.node_mut(layer).unwrap().kind {
            *template = true;
        }
        let masks = AncestorClips::by_type_outlines(&d, id, HitOptions { outline: true, ..Default::default() }, right_half);
        assert_eq!([left, right].map(|p| masks.contains(p)), [!type_mask, type_mask], "in a group: {in_group}");
    }
}

/// The start anchors in a clip group follow the region given for the type that clips it, in Preview and
/// where the group is placed.
#[test]
fn placed_start_points_use_the_region_given_for_type() {
    /// From 100 to 200 pt right of where the type starts.
    fn beside(clip: &Node) -> Option<(BezPath, FillRule)> {
        let b = clip.geometric_bounds()?;
        Some((shapes::rectangle(Rect::new(b.x0 + 100.0, b.y0 - 100.0, b.x0 + 200.0, b.y1)).to_bezpath(), FillRule::NonZero))
    }
    let d = Document::new(300.0, 200.0);
    let mask = Node::new(NodeId(1), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(0.0, 80.0), "O", Default::default()))));
    let (left, right) = (Point::new(50.0, 20.0), Point::new(150.0, 20.0));
    let art = Node::path(NodeId(2), shapes::line(left, right), Appearance::default_art());
    let mut key = Node::group(NodeId(3), vec![Arc::new(mask), Arc::new(art)]);
    key.set_clips(true);
    for placement in [craft_geom::Affine::IDENTITY, craft_geom::Affine::translate((500.0, 0.0))] {
        let picks = |outline, types: Option<TypeSource>| {
            crate::blend::placed_start_points(&key, HitOptions { outline, ..Default::default() }, types, placement, |_| true)
        };
        assert_eq!(picks(false, Some((&d, beside))), [(1, right)], "{placement:?}");
        assert_eq!(picks(false, None), [], "the frame holds neither point");
        assert_eq!(picks(true, Some((&d, beside))), [], "Outline view keeps the frame");
    }
}

/// The kept region of a type mask follows the document bounds of its inline graphic, given for the query
/// and registered for clicks.
#[test]
fn a_type_mask_region_follows_its_inline_graphic_bounds() {
    /// The bounds of the inline graphic that type starts with, or the frame of other type.
    fn inline_region(mask: &Node) -> Option<(BezPath, FillRule)> {
        let inline = match &mask.kind {
            NodeKind::Text(t) => t.runs.first().and_then(|r| r.inline.as_ref()),
            _ => None,
        };
        let bounds = inline.map_or_else(|| mask.geometric_bounds(), |i| i.bounds)?;
        Some((shapes::rectangle(bounds).to_bezpath(), FillRule::NonZero))
    }

    set_type_region(inline_region);
    let mut d = Document::new(300.0, 200.0);
    let (symbol, art) = half_clipped(&mut d);
    group_symbol(&mut d, "Square", vec![Arc::new(symbol)]);
    let mut t = crate::TextObject::point(Point::ZERO, "", Default::default());
    t.runs = vec![crate::TextRun::inline(crate::InlineArt::new("Square"), Default::default())];
    let mask = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let id = art.id;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    d.insert(Some(d.layers[0].id), 0, clip).unwrap();

    let p = d.inline_art_bounds("Square").unwrap().center();
    let shows = |d: &Document| {
        let opt = HitOptions::default();
        [AncestorClips::by_type_outlines(d, id, opt, inline_region).contains(p), ancestor_clips_contain(d, id, p, opt)]
    };
    assert_eq!(shows(&d), [true, true]);
    d.symbols.clear();
    assert_eq!(shows(&d), [false, false]);
}

/// A clipping path that is a blend, itself or in a group, takes its region from the registered
/// [`ClipRegion`] when a key of the blend has an effect.
#[test]
fn effects_in_a_live_clipping_path_reshape_the_region_hits_use() {
    set_clip_region(moved_clip_region);
    for (in_group, effect) in [(false, true), (true, true), (false, false)] {
        let mut d = Document::new(300.0, 200.0);
        let layer = d.layers[0].id;
        let (mut mask, art) = half_clipped(&mut d);
        let art_id = art.id;
        if effect {
            mask.appearance.effects.push(test_move());
        }
        let other = Node { id: d.alloc_id(), ..mask.clone() };
        let blend = NodeKind::Blend { children: vec![Arc::new(mask), Arc::new(other)], spec: Default::default() };
        let mut clip = Node::new(d.alloc_id(), blend);
        if in_group {
            clip = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
        }
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
        group.set_clips(true);
        d.insert(Some(layer), 0, group).unwrap();
        let allowed = |x| ancestor_clips_contain(&d, art_id, Point::new(x, 50.0), HitOptions::default());
        assert_eq!((allowed(50.0), allowed(150.0)), (!effect, effect), "in a group: {in_group}, effect: {effect}");
    }
}

#[test]
fn blend_live_masks_evaluate_after_key_placement() {
    use craft_geom::{Affine, SubPath};
    set_clip_region(moved_clip_region);
    let mut mask = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    mask.appearance.effects.push(test_move());
    let displayed = Point::new(50.0, -50.0);
    let plain = Point::new(50.0, 50.0);
    let art = Node::path(NodeId(2), PathData::single(SubPath::polyline(&[displayed, plain], false)), Appearance::default_art());
    let placement = Affine::rotate(std::f64::consts::FRAC_PI_2);
    let mut key = Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
    let picks = |key: &Node, outline| crate::blend::placed_start_points(key, HitOptions { outline, ..Default::default() }, None, placement, |_| true);
    assert!(picks(&key, false).contains(&(4, displayed)), "the displayed live region contains the anchor");
    assert!(!picks(&key, false).contains(&(5, plain)), "moving before rotation would admit this anchor");
    assert!(picks(&key, true).contains(&(5, plain)), "outline uses the placed plain mask");
    assert!(!picks(&key, true).contains(&(4, displayed)));
    if let NodeKind::Group { children, .. } = &mut key.kind {
        Arc::make_mut(&mut children[0]).appearance.effects[0].id = "test.empty".into();
    }
    assert!(!picks(&key, false).iter().any(|(i, _)| *i >= 4), "an empty live region hides all art anchors");
    assert!(picks(&key, true).contains(&(5, plain)), "outline still uses plain geometry after effect failure");
}

#[test]
fn grouped_mask_anchor_visibility_requires_every_member() {
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let mut leaf = |bounds| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::default_art()));
    let members = vec![leaf(Rect::new(0.0, 0.0, 100.0, 100.0)), leaf(Rect::new(50.0, 0.0, 150.0, 100.0))];
    let mut mask = Node::group(d.alloc_id(), members);
    mask.extras_mut().clip_intersect = true;
    let points = [
        Point::new(25.0, 50.0),
        Point::new(125.0, 50.0),
        Point::new(0.0, 50.0),
        Point::new(75.0, 50.0),
        Point::new(50.0, 50.0),
        Point::new(100.0, 100.0),
    ];
    let art = Node::path(d.alloc_id(), PathData::single(craft_geom::SubPath::polyline(&points, true)), Appearance::default_art());
    let art_id = art.id;
    let group_id = d.alloc_id();
    let mut group = Node::group(group_id, vec![Arc::new(mask), Arc::new(art)]);
    group.set_clips(true);
    d.insert(Some(layer), 0, group).unwrap();
    for outline in [false, true] {
        let opt = HitOptions { outline, ..Default::default() };
        let clips = AncestorClips::new(&d, art_id, opt);
        let picks = crate::blend::placed_start_points(d.node(group_id).unwrap(), opt, None, craft_geom::Affine::IDENTITY, |_| true);
        let mask = &d.node(group_id).unwrap().children().unwrap()[0];
        let geometric = PreparedClip::new(mask, outline);
        let art_offset = 8;
        for (i, p) in points.into_iter().enumerate() {
            let visible = i >= 3;
            assert_eq!(geometric.contains_inclusive(p), visible, "plain geometry anchor {i}, outline={outline}");
            assert_eq!(clips.contains_inclusive(p), visible || outline, "ancestor anchor {i}, outline={outline}");
            assert_eq!(picks.contains(&(art_offset + i, p)), visible, "internal anchor {i}, outline={outline}");
        }
        assert_eq!(clips.contains(points[0]), outline, "one member alone is insufficient in Preview, outline={outline}");
        assert!(clips.contains(points[3]), "the overlap interior is contained, outline={outline}");
        let mut empty = Node::group(NodeId(0), vec![]);
        empty.extras_mut().clip_intersect = true;
        let empty = PreparedClip::new(&empty, outline);
        assert!(!empty.contains(points[3]));
        assert!(!empty.contains_inclusive(points[3]), "a mask with no parts exposes no anchors");
    }
}

#[test]
fn source_anchor_visibility_reuses_mask_preparation_and_limits_repeated_checks() {
    let mut doc = Document::new(200.0, 200.0);
    let inside = Point::new(50.0, 50.0);
    let boundary = Point::new(100.0, 50.0);
    let outside = Point::new(101.0, 50.0);
    let mask = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let owner = doc.alloc_id();
    let path = PathData::single(craft_geom::SubPath::polyline(&[inside, boundary, outside], false));
    let art = Node::path(owner, path, Appearance::default_art());
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    group.set_clips(true);
    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();

    let (prepared_before, checked_before) = CLIP_WORK.with(std::cell::Cell::get);
    let mut hover = SourceAnchorVisibility::new(&doc, SELECTING, 128);
    assert!(hover.shows(owner, inside));
    assert!(hover.shows(owner, boundary));
    assert!(!hover.shows(owner, outside));
    let (prepared_after, checked_after) = CLIP_WORK.with(std::cell::Cell::get);
    assert_eq!(prepared_after - prepared_before, 1, "the three candidates share a prepared clip");
    assert_eq!(checked_after - checked_before, 3);

    let mut limited = SourceAnchorVisibility::new(&doc, SELECTING, 1);
    assert!(limited.shows(owner, inside));
    assert!(!limited.shows(owner, boundary), "one complex check can consume the remaining budget");
}

#[test]
fn blend_clip_boundaries_respect_curves_holes_and_canceled_contours() {
    let leaf = |path| Arc::new(Node::path(NodeId(0), path, Appearance::default_art()));
    let outer = leaf(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)));
    let inner = leaf(shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)));
    let donut = Node::new(NodeId(0), NodeKind::Compound { children: vec![outer.clone(), inner], rule: FillRule::EvenOdd });
    let canceled = Node::new(NodeId(0), NodeKind::Compound { children: vec![outer.clone(), outer], rule: FillRule::EvenOdd });
    let curve = leaf(shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)));
    let mut open = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    open.subpaths[0].closed = false;
    let open = leaf(open);
    let degenerate = leaf(PathData::single(craft_geom::SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], false)));
    for outline in [false, true] {
        let donut = PreparedClip::new(&donut, outline);
        assert!(donut.contains_inclusive(Point::new(25.0, 50.0)), "a hole edge borders visible fill");
        assert!(!donut.contains_inclusive(Point::new(25.5, 50.0)), "the nearby hole interior stays hidden");
        assert!(!PreparedClip::new(&canceled, outline).contains_inclusive(Point::new(100.0, 50.0)), "canceled contours have no visible boundary");
        assert!(!PreparedClip::new(&degenerate, outline).contains_inclusive(Point::new(50.0, 0.0)), "a line has no clipping area");
        assert!(PreparedClip::new(&open, outline).contains_inclusive(Point::new(0.0, 50.0)), "fill implicitly closes an open subpath");
        let curve = PreparedClip::new(&curve, outline);
        assert!(curve.contains_inclusive(Point::new(50.0, 100.0)), "curved fill boundaries are included");
        assert!(!curve.contains_inclusive(Point::new(50.0, 100.000001)), "numerical contact does not become picking tolerance");
    }
}

/// Clicks inside a clip group whose clipping path has a live effect fall in the region the
/// registered [`ClipRegion`] gives it. The pointer moving over it evaluates the region once, and
/// again after the clipping path changes; a clipping path without effects is not evaluated.
#[test]
fn clicks_in_a_clip_group_evaluate_its_clipping_paths_region_once_until_it_changes() {
    set_clip_region(moved_clip_region);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mut mask, art) = half_clipped(&mut d);
    mask.appearance.effects.push(crate::Effect { id: "test.move".into(), params: serde_json::json!({}), visible: true });
    let (g, mask_id, art_id) = (d.alloc_id(), mask.id, art.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    let evaluated = || CLIPS_EVALUATED.with(std::cell::Cell::get);
    let before = evaluated();
    let leaf = |d: &Document, x: f64| hit_test(d, Point::new(x, 50.0), HitOptions::default()).map(|h| h.leaf);
    for x in [148.0, 150.0, 152.0] {
        assert_eq!(leaf(&d, x), Some(art_id), "in the moved region");
    }
    assert_eq!(leaf(&d, 50.0), None, "the clipping path's own place");
    assert_eq!(evaluated(), before + 1);
    // Outline mode draws no effects: the art's edge shows within the clipping path's own shape.
    let outline = HitOptions { outline: true, ..HitOptions::default() };
    assert_eq!(hit_test(&d, Point::new(50.0, 0.5), outline).map(|h| h.leaf), Some(art_id), "outline mode");
    // So with a marquee across the art's left edge: in the view, only in Outline view. The
    // clipping path's own left edge lies there too, and counts in both.
    let edge = Rect::new(-5.0, 40.0, 5.0, 60.0);
    assert_eq!(marquee_in_view(&d, edge, None, true, false, false), [mask_id]);
    assert_eq!(marquee_in_view(&d, edge, None, true, true, false), [mask_id, art_id]);
    // `marquee_in` measures by the plain shapes, as its callers clip by them.
    assert!(marquee_in(d.node(g).unwrap(), edge).is_some());
    // Hidden, the effect no longer moves the region.
    d.node_mut(mask_id).unwrap().appearance.effects[0].visible = false;
    assert_eq!(leaf(&d, 50.0), Some(art_id));
    assert_eq!(leaf(&d, 150.0), None);
    assert_eq!(evaluated(), before + 1);
    // Shown again and widened, the region is evaluated again.
    let mask = d.node_mut(mask_id).unwrap();
    mask.appearance.effects[0].visible = true;
    if let NodeKind::Path { path, .. } = &mut mask.kind {
        *path = shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 100.0));
    }
    assert_eq!(leaf(&d, 180.0), Some(art_id));
    assert_eq!(leaf(&d, 195.0), None);
    assert_eq!(evaluated(), before + 2);
}

/// A marquee around a clipping path that an effect moved into the middle of large art touches the
/// clipping path on the edge of its moved region, in a clip group and in a clipping layer.
#[test]
fn a_marquee_touches_a_moved_clipping_path_on_its_region() {
    set_clip_region(moved_clip_region);
    let parts = |d: &mut Document| {
        let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::default());
        mask.appearance.effects.push(crate::Effect { id: "test.move".into(), params: serde_json::json!({}), visible: true });
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)), Appearance::default_art());
        (mask, art)
    };
    // Around the moved region (120..160) and the clipping path's own place, inside the art.
    let around = Rect::new(10.0, 10.0, 170.0, 70.0);
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let (mask, art) = parts(&mut d);
    let (g, mask_id) = (d.alloc_id(), mask.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert_eq!(marquee(&d, around, None, false), [g]);
    assert_eq!(marquee(&d, around, None, true), [mask_id]);
    // Only over the clipping path's own place, the marquee misses the region but touches the
    // clipping path's anchors, which a click on its outline also finds.
    let own = Rect::new(10.0, 10.0, 70.0, 70.0);
    assert_eq!(marquee(&d, own, None, false), [g]);
    assert_eq!(marquee(&d, own, None, true), [mask_id]);
    // Away from both, nothing.
    assert!(marquee(&d, Rect::new(70.0, 10.0, 110.0, 70.0), None, true).is_empty());

    let mut d = Document::new(400.0, 400.0);
    let top = d.layers[0].id;
    let (mask, art) = parts(&mut d);
    let mask_id = mask.id;
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    if let NodeKind::Layer { children, clip, .. } = &mut sublayer.kind {
        (*children, *clip) = (vec![Arc::new(mask), Arc::new(art)], true);
    }
    d.insert(Some(top), 0, sublayer).unwrap();
    assert_eq!(marquee(&d, around, None, false), [mask_id]);
}

/// A clipping layer whose Preview is off draws its art in outline: clicks, the objects at a point
/// and marquees count its clipping path by its plain shape, without the effect that moves it.
#[test]
fn a_clipping_layer_with_preview_off_counts_its_plain_clipping_path() {
    set_clip_region(moved_clip_region);
    let mut d = Document::new(300.0, 200.0);
    let top = d.layers[0].id;
    let (mut mask, art) = half_clipped(&mut d);
    mask.appearance.effects.push(crate::Effect { id: "test.move".into(), params: serde_json::json!({}), visible: true });
    let art_id = art.id;
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    if let NodeKind::Layer { children, clip, preview, .. } = &mut sublayer.kind {
        (*children, *clip, *preview) = (vec![Arc::new(mask), Arc::new(art)], true, false);
    }
    d.insert(Some(top), 0, sublayer).unwrap();
    // The art's top edge, within the clipping path's own shape.
    let p = Point::new(50.0, 0.5);
    assert_eq!(hit_test(&d, p, HitOptions::default()).map(|h| h.leaf), Some(art_id));
    assert_eq!(objects_at(&d, p, HitOptions::default(), None).first(), Some(&art_id));
    assert!(marquee(&d, Rect::new(45.0, -5.0, 55.0, 5.0), None, true).contains(&art_id));
}

#[test]
fn nested_clip_groups_keep_their_overlap_in_plain_clip_boxes_and_areas() {
    let path = |id, x| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::default_art()));
    let clip_group = |x| {
        let mut overlap = Node::group(NodeId(3), vec![path(1, 0.0), path(2, x)]);
        overlap.extras_mut().clip_intersect = true;
        // This effect keeps the box on the plain geometry fallback even when another test registers a region.
        overlap.appearance.effects.push(crate::Effect { id: "test.plain".into(), params: serde_json::json!({}), visible: true });
        Arc::new(Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(overlap), path(4, 0.0)], clip: true }))
    };
    let apart = clip_group(30.0);
    let separated = Node::group(NodeId(6), vec![apart.clone()]);
    let overlapping = Node::group(NodeId(7), vec![clip_group(10.0)]);
    assert_eq!(separated.clip_box(None), None);
    assert_eq!(overlapping.clip_box(None), Some(Rect::new(10.0, 0.0, 20.0, 20.0)));

    let covers = |n: &Node, x| n.clip_area(None).holds(&|shapes| shapes.iter().any(|(shape, _)| shape.contains(Point::new(x, 10.0))));
    assert_eq!([10.0, 40.0].map(|x| covers(&separated, x)), [false, false]);
    assert_eq!([5.0, 15.0, 25.0].map(|x| covers(&overlapping, x)), [false, true, false]);

    let mut layer = Node::layer(NodeId(8), "Mask", crate::LayerColor::Preset(1));
    let NodeKind::Layer { children, clip, .. } = &mut layer.kind else { panic!("expected a layer") };
    *children = vec![apart, path(9, 60.0)];
    *clip = true;
    assert_eq!([10.0, 70.0].map(|x| covers(&layer, x)), [false, true]);
}

/// A group of `count` groups that each clip to where two squares overlap, one every 40 units: the
/// squares lie from 0 to 20 and from 10 to 30, so the overlap lies from 10 to 20.
fn row_of_overlaps(count: u64) -> Node {
    let square = |id, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::default()));
    let overlap = |i: u64| {
        let x = 40.0 * i as f64;
        let mut group = Node::group(NodeId(100 + 3 * i), vec![square(101 + 3 * i, x), square(102 + 3 * i, x + 10.0)]);
        group.extras_mut().clip_intersect = true;
        Arc::new(group)
    };
    Node::group(NodeId(99), (0..count).map(overlap).collect())
}

/// The plain area of a clipping path keeps each of its overlaps, however many groups with an overlap lie
/// beside each other: for points, for the pieces of a line and for a marquee.
#[test]
fn every_overlap_in_a_clipping_path_counts_by_itself_in_outline() {
    let d = Document::new(100.0, 100.0);
    let mask = row_of_overlaps(12);
    let prepared = PreparedClip::new(&mask, true);
    for i in 0..12 {
        let x = 40.0 * f64::from(i);
        let at = [5.0, 15.0, 25.0, 35.0].map(|dx| Point::new(x + dx, 10.0));
        assert_eq!(at.map(|p| prepared.contains(p)), [false, true, false, false], "overlap {i}");
        assert_eq!(at.map(|p| prepared.contains_inclusive(p)), [false, true, false, false], "overlap {i}");
        let touches = |from: f64, to: f64| {
            let probe = Probe::Rect(Rect::new(x + from, 5.0, x + to, 15.0));
            // A path across the whole mask, as the art it clips.
            let art = shapes::rectangle(Rect::new(-10.0, 8.0, 500.0, 12.0));
            probe_in_clip(&d.symbol_boxes(), &mask, &probe, true).is_some_and(|p| p.touches_outline_path(&art))
        };
        assert_eq!([touches(2.0, 8.0), touches(8.0, 12.0), touches(22.0, 28.0)], [false, true, false], "marquee over overlap {i}");
    }
    let across = PathSeg::Line(Line::new(Point::new(0.0, 10.0), Point::new(480.0, 10.0)));
    let clips = AncestorClips(vec![prepared]);
    let pieces: Vec<_> = clips.clip_segment(across).iter().map(|s| (s.start().x.round(), s.end().x.round())).collect();
    let expected: Vec<_> = (0..12).map(|i| 40.0 * f64::from(i)).map(|x| (x + 10.0, x + 20.0)).collect();
    assert_eq!(pieces, expected);
    let filled: Vec<_> = clips.filled_ranges(&across).into_iter().map(|(from, to)| ((from * 480.0).round(), (to * 480.0).round())).collect();
    assert_eq!(filled, expected);
    assert_eq!([Rect::new(2.0, 5.0, 28.0, 15.0), Rect::new(32.0, 5.0, 38.0, 15.0)].map(|r| clips.may_show(r)), [true, false]);
}

/// A drag path keeps the pieces inside a union of overlaps in the order of the path, and a place where
/// two members only touch is a point.
#[test]
fn a_drag_path_keeps_the_pieces_in_nested_overlaps() {
    let square = |id, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::default()));
    let mut touching = Node::group(NodeId(5), vec![square(1, 200.0), square(2, 220.0)]);
    touching.extras_mut().clip_intersect = true;
    let mask = Node::group(NodeId(6), vec![Arc::new(row_of_overlaps(2)), square(3, 100.0), Arc::new(touching)]);
    let probe = Probe::from_path(&[Point::new(0.0, 10.0), Point::new(300.0, 10.0)]).unwrap();
    let d = Document::new(100.0, 100.0);
    let Some(Probe::Path { segs, .. }) = probe_in_clip(&d.symbol_boxes(), &mask, &probe, true) else { panic!("the path meets the mask") };
    let pieces: Vec<_> = segs.iter().map(|(a, b)| (a.x.round(), b.x.round())).collect();
    assert_eq!(pieces, [(10.0, 20.0), (50.0, 60.0), (100.0, 120.0), (220.0, 220.0)]);
}

/// Members of an overlap with a gap between them share nothing, also on a drag path so long that the gap
/// is a tiny part of it. Members that touch share the point there.
#[test]
fn a_long_drag_path_shows_nothing_in_a_gap_between_members() {
    let d = Document::new(100.0, 100.0);
    let square = |id, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::default()));
    let shows = |reach: f64, gap: f64| {
        let mut members = Node::group(NodeId(3), vec![square(1, 0.0), square(2, 20.0 + gap)]);
        members.extras_mut().clip_intersect = true;
        let probe = Probe::from_path(&[Point::new(-reach, 10.0), Point::new(reach, 10.0)]).unwrap();
        probe_in_clip(&d.symbol_boxes(), &members, &probe, true).is_some()
    };
    for (reach, gap) in [(1_000_000.0, 0.0005), (512.0, 5e-7), (100_000_000.0, 0.00005)] {
        assert!(!shows(reach, gap), "a gap of {gap} on a path that reaches {reach}");
        assert!(shows(reach, 0.0), "no gap on a path that reaches {reach}");
    }
}

/// The kept region and box of a clipping path whose art is past the generation budget count as a
/// refusal each time they are given, without evaluating the art again; those of a region that is
/// empty do not.
#[test]
fn a_kept_region_that_was_refused_counts_as_a_refusal() {
    set_clip_region(moved_clip_region);
    let refusals = crate::live::generation_refusals;
    let evaluated = || CLIPS_EVALUATED.with(std::cell::Cell::get);
    for (effect, refused) in [("test.refused", 1), ("test.empty", 0)] {
        let mut d = Document::new(300.0, 200.0);
        let (mut mask, _) = half_clipped(&mut d);
        mask.appearance.effects.push(crate::Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
        let first = evaluated();
        for ask in 0..3 {
            let before = refusals();
            assert_eq!(reshaped_clip_box(&mask), None);
            assert_eq!(refusals() - before, refused, "the box, {effect}, {ask}");
            let before = refusals();
            assert!(clip_region(&mask).is_some_and(|r| r.is_none()));
            assert_eq!(refusals() - before, refused, "the region, {effect}, {ask}");
        }
        assert_eq!(evaluated(), first + 1, "{effect}");
    }
}

/// The region and box of a clipping path that were refused inside another evaluation, whose budget
/// can be spent on other art, are kept only until it ends, also when a placement limit runs inside it.
#[test]
fn a_region_refused_inside_another_evaluation_is_evaluated_again() {
    set_clip_region(moved_clip_region);
    let evaluated = || CLIPS_EVALUATED.with(std::cell::Cell::get);
    let mut d = Document::new(300.0, 200.0);
    let (mut mask, _) = half_clipped(&mut d);
    mask.appearance.effects.push(crate::Effect { id: "test.refused".into(), params: serde_json::json!({}), visible: true });
    let first = evaluated();
    for evaluation in 1..3 {
        crate::live::with_generation_budget(0, || {
            for _ in 0..3 {
                assert_eq!(reshaped_clip_box(&mask), None);
                assert!(clip_region(&mask).is_some_and(|r| r.is_none()));
                assert!(crate::live::with_placement_work(&mut 1, || ((), 0)).is_some());
            }
        });
        assert_eq!(evaluated(), first + evaluation, "once in evaluation {evaluation}");
    }
    assert_eq!(reshaped_clip_box(&mask), None);
    assert_eq!(evaluated(), first + 3, "the region refused inside another evaluation was kept");
    crate::live::with_generation_budget(0, || assert!(clip_region(&mask).is_some_and(|r| r.is_none())));
    assert_eq!(evaluated(), first + 3, "the region refused on its own is kept");
}

/// A region refused inside another evaluation is evaluated again once the budget of that evaluation
/// gets back what was taken from it, as the art may fit then.
#[test]
fn a_refused_region_is_evaluated_again_once_the_budget_is_restored() {
    use crate::live::{generation_left, restore_generation, undoing_failed_work, with_generation_budget};

    set_clip_region(moved_clip_region);
    let evaluated = || CLIPS_EVALUATED.with(std::cell::Cell::get);
    let mut d = Document::new(300.0, 200.0);
    let (mut mask, _) = half_clipped(&mut d);
    mask.appearance.effects.push(crate::Effect { id: "test.refused".into(), params: serde_json::json!({}), visible: true });
    let first = evaluated();
    with_generation_budget(0, || {
        let asked = || {
            assert!(clip_region(&mask).is_some_and(|r| r.is_none()));
            evaluated() - first
        };
        assert_eq!((asked(), asked()), (1, 1), "kept while the budget runs");
        restore_generation(generation_left());
        assert_eq!((asked(), asked()), (2, 2), "after the generated objects were given back");
        assert_eq!(undoing_failed_work(|| Err::<(), ()>(())), Err(()));
        assert_eq!((asked(), asked()), (3, 3), "after a failed attempt was undone");
        assert_eq!(undoing_failed_work(|| Ok::<(), ()>(())), Ok(()));
        assert_eq!(asked(), 3, "an attempt that worked gives nothing back");
    });
}

/// The region of a clipping path with live effects, which is kept, has all the copies of a Repeat
/// where the room for copies is limited, and takes none of that room.
#[test]
fn a_clipping_paths_region_is_whole_without_room_for_copies() {
    set_clip_region(moved_clip_region);
    let source = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    let mut clip = Node::new(NodeId(2), NodeKind::Repeat(crate::RepeatSpec::grid(vec![Arc::new(source)], 5.0, 5.0)));
    clip.appearance.effects.push(test_move());
    let (region, made) = crate::live::with_copy_room(0, || clip_region(&clip));
    assert!(region.is_some_and(|r| r.is_some()));
    assert_eq!(made, crate::live::CopiesMade::default());
}

/// The pointer moving over empty canvas past more clip groups with live effects than the regions
/// kept measures each group's box once: the boxes are kept for every clip group.
#[test]
fn hovers_past_many_clip_groups_evaluate_each_clipping_path_once() {
    set_clip_region(moved_clip_region);
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    for i in 0..(2 * CLIPS_KEPT) {
        let x = 20.0 * i as f64;
        let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default());
        mask.appearance.effects.push(crate::Effect { id: "test.move".into(), params: serde_json::json!({}), visible: true });
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 10.0)), Appearance::default_art());
        let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
        clip.set_clips(true);
        d.insert(Some(l), 0, clip).unwrap();
    }
    let evaluated = || CLIPS_EVALUATED.with(std::cell::Cell::get);
    let empty = Point::new(500.0, 500.0);
    assert!(hit_test(&d, empty, HitOptions::default()).is_none());
    let first = evaluated();
    for _ in 0..3 {
        assert!(hit_test(&d, empty, HitOptions::default()).is_none());
    }
    assert_eq!(evaluated(), first);
}

/// With more clip groups with live effects than the boxes kept, a new box replaces only as many
/// others as it needs room for: the next hover finds most of the boxes and evaluates few regions.
#[test]
fn hovers_past_more_clip_groups_than_the_boxes_kept_evaluate_few_again() {
    set_clip_region(moved_clip_region);
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    let groups = CLIP_BOXES_KEPT + 64;
    let mut members = Vec::with_capacity(groups);
    for i in 0..groups {
        let x = (i % 100) as f64 * 5.0;
        let y = (i / 100) as f64 * 5.0;
        let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 2.0, y + 2.0)), Appearance::default());
        mask.appearance.effects.push(test_move());
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 4.0, y + 2.0)), Appearance::default_art());
        let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
        clip.set_clips(true);
        members.push(Arc::new(clip));
    }
    if let Some(children) = d.node_mut(l).and_then(|n| n.children_mut()) {
        *children = members;
    }
    let evaluated = || CLIPS_EVALUATED.with(std::cell::Cell::get);
    let empty = Point::new(900.0, 900.0);
    assert!(hit_test(&d, empty, HitOptions::default()).is_none());
    let first = evaluated();
    assert!(hit_test(&d, empty, HitOptions::default()).is_none());
    let again = evaluated() - first;
    assert!(again < groups / 8, "{again} of {groups} regions evaluated again");
}

/// A stand-in for the engine's [`DrawnArt`]: an object with a visible effect named `test.shift`
/// draws 100 pt to the right of its own place, and one with a visible effect named `test.copy`
/// draws at its own place and 100 pt to the right. The effects are applied innermost first, and
/// the art keeps the ids of the objects it is drawn from. An instance of a symbol whose art has a
/// visible effect draws as a 50 pt square from (100, 0), white with a black 1 pt stroke. A clip
/// group with a visible effect named `test.mask_only` draws as a group of its clipping path alone,
/// as the engine's art for a clip group whose clipping path's strokes have geometry effects is.
/// A group with a visible effect named `test.pixels` whose first member is an image draws, with that
/// image's id, a 50 pt square at (as many points as the image's file has bytes, 0).
/// A clipping layer with a visible `pathfinder.divide` draws its members without clipping them, and
/// one with a visible `pathfinder.subtract` only its clipping path, before its other effects. The
/// layer's own fills and strokes then paint the clipping path's shape, 100 pt to its right with
/// `test.shift` on one of them and 50 pt with `test.nudge`. The `test.diamond` effect turns and
/// scales the fill or stroke about its center, and `test.inset` makes a shape 100 pt wide 5 pt
/// smaller on each side. With both `test.shift` and `test.copy` an
/// object draws 100 pt and 200 pt to the right. A blend with one of the first two draws as the group
/// of its keys and steps. Without any of these, no geometry effect changes what an object draws.
fn shifted_art(s: &SymbolBoxes<'_>, n: &Node) -> Option<Node> {
    if n.appearance.effects.iter().any(|e| e.visible && e.id == "test.pixels")
        && let Some(member) = n.children().and_then(|c| c.first())
        && let NodeKind::Image(im) = &member.kind
    {
        let x = s.document().images.get(&im.key).map_or(0.0, |file| file.bytes.len() as f64);
        return Some(Node::path(member.id, shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), Appearance::default_art()));
    }
    if n.clips()
        && n.appearance.effects.iter().any(|e| e.visible && e.id == "test.mask_only")
        && let Some(mask) = n.children().and_then(|c| c.first())
    {
        return Some(Node::group(n.id, vec![mask.clone()]));
    }
    fn draw(s: &SymbolBoxes<'_>, n: &Node, found: &mut bool) -> Node {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && s.has_effects(symbol)
        {
            *found = true;
            return Node::path(n.id, shapes::rectangle(Rect::new(100.0, 0.0, 150.0, 50.0)), Appearance::default_art());
        }
        let mut m = n.clone();
        if let Some(children) = m.children_mut() {
            for c in children.iter_mut() {
                *c = Arc::new(draw(s, c, found));
            }
        }
        let has = |id: &str| n.appearance.effects.iter().any(|e| e.visible && e.id == id);
        let (shift, copy) = (has("test.shift"), has("test.copy"));
        m.appearance.effects.retain(|e| e.id != "test.shift" && e.id != "test.copy");
        *found |= shift || copy;
        if (shift || copy) && matches!(m.kind, NodeKind::Blend { .. }) {
            m = Node::group(n.id, crate::live::expand_live(&m).into_iter().map(Arc::new).collect());
        }
        let (divide, subtract) = (has("pathfinder.divide"), has("pathfinder.subtract"));
        if m.is_layer() && m.clips() && (divide || subtract) {
            *found = true;
            m.set_clips(false);
            let mut paint = m.children().and_then(|c| c.first()).filter(|_| n.appearance.paints_members()).map(|c| Node::clone(c));
            if let Some(paint) = &mut paint {
                (paint.id, paint.appearance) = (n.id, n.appearance.clone());
                let transform = n.appearance.items.iter().flat_map(|i| i.effects()).find_map(|e| match e.id.as_str() {
                    "test.shift" => Some(Affine::translate((100.0, 0.0))),
                    "test.nudge" => Some(Affine::translate((50.0, 0.0))),
                    "test.diamond" => paint.geometric_bounds().map(|b| {
                        let center = b.center().to_vec2();
                        let diamond = Affine::rotate(std::f64::consts::FRAC_PI_4) * Affine::scale(std::f64::consts::FRAC_1_SQRT_2);
                        Affine::translate(center) * diamond * Affine::translate(-center)
                    }),
                    "test.inset" => paint.geometric_bounds().map(|b| {
                        let center = b.center().to_vec2();
                        Affine::translate(center) * Affine::scale(0.9) * Affine::translate(-center)
                    }),
                    _ => None,
                });
                if let Some(xf) = transform {
                    *paint = moved(paint, xf);
                }
            }
            if let Some(children) = m.children_mut() {
                children.truncate(if subtract { 1 } else { children.len() });
                children.splice(0..0, paint.map(Arc::new));
            }
        }
        let shifted = |m: &Node| moved(m, craft_geom::Affine::translate((100.0, 0.0)));
        if shift {
            m = shifted(&m);
        }
        if copy { Node::group(n.id, vec![Arc::new(shifted(&m)), Arc::new(m)]) } else { m }
    }
    let mut found = false;
    let art = draw(s, n, &mut found);
    found.then_some(art)
}

/// A visible effect named `id`.
fn effect(id: &str) -> crate::Effect {
    crate::Effect { id: id.into(), params: serde_json::json!({}), visible: true }
}

/// A 50 pt square at `x`, `y`, white with a black 1 pt stroke.
fn square(d: &mut Document, x: f64, y: f64) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 50.0, y + 50.0)), Appearance::default_art())
}

/// The leaf and the kind a click at (`x`, `y`) hits.
fn hit_at(d: &Document, x: f64, y: f64, opt: HitOptions) -> Option<(NodeId, HitKind)> {
    hit_test(d, Point::new(x, y), opt).map(|h| (h.leaf, h.kind))
}

/// A path that a geometry effect moves is clicked where it is drawn, and not at its own place,
/// which it no longer paints; with Object Selection by Path Only on its drawn outline, not its
/// fill. Outline view draws no effects: there its own outline is clicked. Hidden, the effect no
/// longer moves what clicks hit.
#[test]
fn a_click_hits_a_paths_shifted_art_not_its_source() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let mut p = square(&mut d, 0.0, 0.0);
    p.appearance.effects.push(effect("test.shift"));
    let a = p.id;
    d.insert(Some(l), 0, p).unwrap();
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 125.0, 25.0, opt), Some((a, HitKind::Fill)), "where it is drawn");
    assert_eq!(hit_at(&d, 25.0, 25.0, opt), None, "its own place");
    assert_eq!(objects_at(&d, Point::new(125.0, 25.0), opt, None), [a]);
    assert!(objects_at(&d, Point::new(25.0, 25.0), opt, None).is_empty());
    let path_only = HitOptions { path_only: true, ..opt };
    assert_eq!(hit_at(&d, 125.0, 25.0, path_only), None, "path only: the drawn fill");
    assert_eq!(hit_at(&d, 100.0, 25.0, path_only), Some((a, HitKind::Stroke)), "path only: the drawn outline");
    let outline = HitOptions { outline: true, ..opt };
    assert_eq!(hit_at(&d, 0.5, 25.0, outline), Some((a, HitKind::Outline)), "outline: its own outline");
    assert_eq!(hit_at(&d, 100.5, 25.0, outline), None, "outline: no drawn art");
    d.node_mut(a).unwrap().appearance.effects[0].visible = false;
    assert_eq!(hit_at(&d, 25.0, 25.0, opt), Some((a, HitKind::Fill)), "hidden effect: its own place");
    assert_eq!(hit_at(&d, 125.0, 25.0, opt), None, "hidden effect: nothing drawn there");
}

/// A geometry effect that copies a path is clicked on the copy and on the path, the topmost of the
/// stack first. The pointer moving over it evaluates its art once until it changes, and a path
/// without effects is not evaluated.
#[test]
fn a_click_hits_a_paths_copy_and_evaluates_its_art_once_until_it_changes() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let below = square(&mut d, 100.0, 0.0);
    let mut p = square(&mut d, 0.0, 0.0);
    p.appearance.effects.push(effect("test.copy"));
    let (a, b) = (p.id, below.id);
    d.insert(Some(l), 0, below).unwrap();
    d.insert(Some(l), 1, p).unwrap();
    let evaluated = || DRAWN_EVALUATED.with(std::cell::Cell::get);
    let before = evaluated();
    let opt = HitOptions::default();
    for _ in 0..3 {
        assert_eq!(hit_at(&d, 25.0, 25.0, opt).map(|h| h.0), Some(a), "the path");
        assert_eq!(hit_at(&d, 125.0, 25.0, opt).map(|h| h.0), Some(a), "its copy, over the square below");
    }
    assert_eq!(objects_at(&d, Point::new(125.0, 25.0), opt, None), [a, b]);
    assert_eq!(evaluated(), before + 1, "evaluated once");
    if let Some(NodeKind::Path { path, .. }) = d.node_mut(a).map(|n| &mut n.kind) {
        *path = shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 50.0));
    }
    assert_eq!(hit_at(&d, 140.0, 25.0, opt).map(|h| h.0), Some(b), "narrowed, the copy leaves the square below");
    assert_eq!(evaluated(), before + 2, "evaluated again after it changed");
    // The square below has no effects: it is never evaluated.
    assert_eq!(hit_at(&d, 145.0, 45.0, opt).map(|h| h.0), Some(b));
    assert_eq!(evaluated(), before + 2);
}

/// A group without effects or fills and strokes of its own is not evaluated as a whole: a click
/// on the art of a moved member in it evaluates that member only, and finds the group by it.
#[test]
fn a_click_in_a_plain_group_evaluates_only_its_member_with_effects() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let mut moved = square(&mut d, 0.0, 0.0);
    moved.appearance.effects.push(effect("test.shift"));
    let still = square(&mut d, 0.0, 100.0);
    let (a, g) = (moved.id, d.alloc_id());
    d.insert(Some(l), 0, Node::group(g, vec![Arc::new(moved), Arc::new(still)])).unwrap();
    let evaluated = || DRAWN_EVALUATED.with(std::cell::Cell::get);
    let before = evaluated();
    let opt = HitOptions::default();
    for _ in 0..3 {
        assert_eq!(hit_at(&d, 125.0, 25.0, opt), Some((a, HitKind::Fill)));
        assert_eq!(objects_at(&d, Point::new(125.0, 25.0), opt, None), [g]);
    }
    assert_eq!(evaluated(), before + 1, "only the member with effects, once");
}

/// A document with a pattern and a group of 20 squares that a geometry effect of the group moves
/// 100 pt to the right, and the group's id.
fn shifted_group() -> (Document, NodeId) {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let tile = square(&mut d, 0.0, 0.0);
    d.patterns.push(crate::PatternDef::new("Squares", vec![Arc::new(tile)]));
    let members = (0..20).map(|_| Arc::new(square(&mut d, 0.0, 0.0))).collect();
    let g = d.alloc_id();
    let mut group = Node::group(g, members);
    group.appearance.effects.push(effect("test.shift"));
    d.insert(Some(l), 0, group).unwrap();
    (d, g)
}

/// Over an unchanged document, a hover finds the kept art of a group with effects without reading
/// the group's members or the art of the document's patterns: at most the group itself is compared
/// with its kept copy, when it is culled and when its art is tested.
#[test]
fn a_second_hover_compares_no_member_of_a_group_with_effects() {
    let (d, _) = shifted_group();
    let opt = HitOptions::default();
    let evaluated = || DRAWN_EVALUATED.with(std::cell::Cell::get);
    let compared = || crate::node::NODES_COMPARED.with(std::cell::Cell::get);
    assert_eq!(hit_at(&d, 125.0, 25.0, opt).map(|h| h.1), Some(HitKind::Fill));
    let before = (evaluated(), compared());
    assert_eq!(hit_at(&d, 126.0, 25.0, opt).map(|h| h.1), Some(HitKind::Fill));
    assert_eq!(evaluated(), before.0);
    let read = compared() - before.1;
    assert!(read <= 2, "{read} nodes compared");
}

/// The kept art of a group with effects is evaluated again when the group's effect, a member of it,
/// or a pattern or a swatch of the document changes, and is found again for copies that are equal.
#[test]
fn a_hover_evaluates_a_groups_art_again_only_after_a_change() {
    let (mut d, g) = shifted_group();
    let opt = HitOptions::default();
    let evaluated = || DRAWN_EVALUATED.with(std::cell::Cell::get);
    let hover = |d: &Document| {
        let before = evaluated();
        let hit = hit_at(d, 125.0, 25.0, opt).is_some();
        (hit, evaluated() - before)
    };
    assert_eq!(hover(&d), (true, 1), "the first hover");
    assert_eq!(hover(&d), (true, 0), "nothing changed");

    // Equal art, none of it shared with the kept copy.
    if let Some(members) = d.node_mut(g).and_then(Node::children_mut) {
        for m in members.iter_mut() {
            *m = Arc::new(Node::clone(m));
        }
    }
    let tile = Arc::new(Node::clone(&d.patterns[0].art[0]));
    d.patterns[0].art[0] = tile;
    d.swatches = d.swatches.to_vec().into();
    assert_eq!(hover(&d), (true, 0), "equal copies");

    Arc::make_mut(&mut d.patterns[0].art[0]).opacity = 0.5;
    assert_eq!(hover(&d), (true, 1), "a pattern's art");
    d.swatches.push(vectorcraft_color::Swatch { name: "Added".into(), paint: Paint::solid(Color::BLACK), global: false, spot: false });
    assert_eq!(hover(&d), (true, 1), "a swatch");
    if let Some(members) = d.node_mut(g).and_then(Node::children_mut) {
        Arc::make_mut(&mut members[19]).opacity = 0.5;
    }
    assert_eq!(hover(&d), (true, 1), "a member");
    d.node_mut(g).unwrap().appearance.effects.push(effect("test.other"));
    assert_eq!(hover(&d), (true, 1), "the group's effects");
    assert_eq!(hover(&d), (true, 0), "nothing changed since");
}

/// A path round the 50 pt square at `x`, `y`, white with a black 1 pt stroke and a visible effect named
/// `test.shift`, with `anchors` anchors, all but two of them along its top edge.
fn dense_square(d: &mut Document, x: f64, y: f64, anchors: u32) -> Node {
    let along = anchors - 2;
    let step = 50.0 / f64::from(along - 1);
    let mut points: Vec<Point> = (0..along).map(|i| Point::new(x + step * f64::from(i), y)).collect();
    points.extend([Point::new(x + 50.0, y + 50.0), Point::new(x, y + 50.0)]);
    let mut n = Node::path(d.alloc_id(), craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true)), Appearance::default_art());
    n.appearance.effects.push(effect("test.shift"));
    n
}

/// How many objects' drawn art was evaluated while `f` ran.
fn evaluated_by(f: impl FnOnce()) -> usize {
    let before = DRAWN_EVALUATED.with(std::cell::Cell::get);
    f();
    DRAWN_EVALUATED.with(std::cell::Cell::get) - before
}

/// Three objects of 130,000 anchors, the art of two of which is larger than [`LIVE_KEPT_SIZE`], each
/// moved 100 pt to the right by a geometry effect: a path in a layer that has the effect itself, drawn
/// from (100, 0), and in the layer above it two paths drawn from (100, 60) and (100, 120). The paths' ids.
fn three_large_objects() -> (Document, [NodeId; 3]) {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let mut a = dense_square(&mut d, 0.0, 0.0, 130_000);
    a.appearance.effects.clear();
    let (b, c) = (dense_square(&mut d, 0.0, 60.0, 130_000), dense_square(&mut d, 0.0, 120.0, 130_000));
    let ids = [a.id, b.id, c.id];
    d.insert(Some(l), 0, a).unwrap();
    d.node_mut(l).unwrap().appearance.effects.push(effect("test.shift"));
    let mut above = Node::layer(d.alloc_id(), "Above", crate::LayerColor::Preset(1));
    above.children_mut().unwrap().extend([Arc::new(b), Arc::new(c)]);
    d.layers.push(Arc::new(above));
    (d, ids)
}

/// Art that is too large to be kept together is evaluated once for the pointer moves beside it, and at
/// the objects' own places, which draw nothing: the box of art that was let go is enough to pass over it.
#[test]
fn moves_beside_large_objects_evaluate_each_of_them_once() {
    let (d, _) = three_large_objects();
    let opt = HitOptions::default();
    let beside = evaluated_by(|| {
        for i in 0..10 {
            assert_eq!(hit_at(&d, 250.0 + f64::from(i), 190.0, opt), None);
        }
    });
    assert_eq!(beside, 3);
    let own_places = evaluated_by(|| {
        for y in [25.0, 85.0, 145.0] {
            assert_eq!(hit_at(&d, 25.0, y, opt), None, "at {y}");
        }
    });
    assert_eq!(own_places, 0);
}

/// While the pointer moves over one large object, the art of the others is not evaluated again.
#[test]
fn moves_over_a_large_object_evaluate_no_other() {
    let (d, ids) = three_large_objects();
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 250.0, 190.0, opt), None);
    for (id, y) in ids.into_iter().zip([25.0, 85.0, 145.0]) {
        let first = evaluated_by(|| assert_eq!(hit_at(&d, 125.0, y, opt), Some((id, HitKind::Fill))));
        assert!(first <= 1, "only the object under the pointer: {first}");
        let next = evaluated_by(|| {
            for x in [126.0, 127.0, 128.0] {
                assert_eq!(hit_at(&d, x, y, opt), Some((id, HitKind::Fill)), "at {x}");
            }
        });
        assert_eq!(next, 0, "its art is kept while the pointer is over it");
    }
}

/// A marquee beside large objects evaluates none of them again, and finds each where it is drawn.
#[test]
fn a_marquee_beside_large_objects_evaluates_each_of_them_once() {
    let (d, ids) = three_large_objects();
    let beside = evaluated_by(|| {
        for i in 0..3 {
            assert!(marquee(&d, Rect::new(200.0, 180.0, 210.0 + f64::from(i), 190.0), None, false).is_empty());
        }
    });
    assert_eq!(beside, 3);
    for (id, y) in ids.into_iter().zip([0.0, 60.0, 120.0]) {
        assert_eq!(marquee(&d, Rect::new(145.0, y + 20.0, 155.0, y + 30.0), None, true), [id], "across its drawn edge");
        assert!(marquee(&d, Rect::new(45.0, y + 20.0, 55.0, y + 30.0), None, true).is_empty(), "across its own edge");
    }
}

/// The kept box of art that was let go is of no use once the object has changed: a click finds each
/// object where the changed one is drawn.
#[test]
fn an_edited_large_object_is_hit_where_it_is_drawn_now() {
    let (mut d, ids) = three_large_objects();
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 250.0, 190.0, opt), None);
    for (id, y) in ids.into_iter().zip([0.0, 60.0, 120.0]) {
        assert_eq!(hit_at(&d, 205.0, y + 25.0, opt), None, "past its art");
        d.node_mut(id).unwrap().transform(craft_geom::Affine::translate((80.0, 0.0)), false);
        assert_eq!(hit_at(&d, 205.0, y + 25.0, opt), Some((id, HitKind::Fill)), "where it is drawn now");
        assert_eq!(hit_at(&d, 125.0, y + 25.0, opt), None, "where it was drawn before");
    }
}

/// The art of an object that alone is larger than [`LIVE_KEPT_SIZE`] is kept while the pointer moves
/// over it, also next to another object with effects.
#[test]
fn moves_over_an_object_larger_than_the_kept_size_evaluate_it_once() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let large = dense_square(&mut d, 0.0, 0.0, 260_000);
    let mut small = square(&mut d, 0.0, 100.0);
    small.appearance.effects.push(effect("test.shift"));
    let id = large.id;
    d.insert(Some(l), 0, large).unwrap();
    d.insert(Some(l), 1, small).unwrap();
    let moves = evaluated_by(|| {
        for x in [125.0, 126.0, 127.0] {
            assert_eq!(hit_at(&d, x, 25.0, HitOptions::default()), Some((id, HitKind::Fill)), "at {x}");
        }
    });
    assert_eq!(moves, 2, "each object once");
}

/// A symbol instance that clips a group paints nothing, and a marquee collects it where the effect of
/// the group round it draws it, also once the art of that group is kept.
#[test]
fn a_marquee_finds_an_instance_that_clips_in_kept_drawn_art() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(400.0, 200.0);
    let l = d.layers[0].id;
    let dot = Arc::new(square(&mut d, 0.0, 0.0));
    group_symbol(&mut d, "Dot", vec![dot]);
    let mut clip = Node::clone(&instance_of(&mut d, "Dot"));
    clip.transform(craft_geom::Affine::translate((200.0, 0.0)), false);
    let id = clip.id;
    let clipped = square(&mut d, 200.0, 0.0);
    let mut inner = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
    if let NodeKind::Group { clip, .. } = &mut inner.kind {
        *clip = true;
    }
    let beside = square(&mut d, 0.0, 0.0);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(beside), Arc::new(inner)]);
    group.appearance.effects.push(effect("test.shift"));
    d.insert(Some(l), 0, group).unwrap();
    for pass in ["evaluated", "kept"] {
        let found = marquee(&d, Rect::new(310.0, 10.0, 320.0, 20.0), None, true);
        assert!(found.contains(&id), "{pass}: {found:?}");
    }
}

/// More objects with effects than boxes are kept ([`DRAWN_KEPT`]) are hit where they are drawn, and no
/// more boxes than that are kept.
#[test]
fn more_objects_than_boxes_kept_are_hit_where_they_are_drawn() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let corner = |i: usize| (60.0 * (i % 64) as f64, 60.0 * (i / 64) as f64);
    let members: Vec<Arc<Node>> = (0..=DRAWN_KEPT)
        .map(|i| {
            let (x, y) = corner(i);
            let mut n = square(&mut d, x, y);
            n.appearance.effects.push(effect("test.shift"));
            Arc::new(n)
        })
        .collect();
    let ids: Vec<NodeId> = members.iter().map(|n| n.id).collect();
    let group = Node::group(d.alloc_id(), members);
    d.insert(Some(l), 0, group).unwrap();
    for i in [0, 1, DRAWN_KEPT] {
        let (x, y) = corner(i);
        assert_eq!(hit_at(&d, x + 125.0, y + 25.0, HitOptions::default()).map(|h| h.0), Some(ids[i]), "object {i}");
    }
    assert_eq!(DRAWN.with_borrow(|kept| kept.boxes.len()), DRAWN_KEPT);
}

/// The objects in a symbol's art have the same ids in every instance, and those in the source of a repeat
/// in every copy. The art that a geometry effect draws of them is kept for each place, so that moving the
/// pointer from one to the other and back evaluates nothing again.
#[test]
fn drawn_art_is_kept_for_each_instance_and_each_copy() {
    set_drawn_art(shifted_art);
    let opt = HitOptions::default();
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let mut member = square(&mut d, 0.0, 0.0);
    member.appearance.effects.push(effect("test.shift"));
    group_symbol(&mut d, "Shifted", vec![Arc::new(member)]);
    let places = [0.0, 60.0].map(|y| {
        let id = d.alloc_id();
        let xf = craft_geom::Affine::translate((0.0, y));
        d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Shifted".into(), xf })).unwrap();
        (id, Point::new(125.0, y + 25.0))
    });
    let over_both = || {
        for (id, p) in places {
            assert_eq!(symbol_part_at(&d, d.node(id).unwrap(), p, opt), Some(vec![0]), "{p:?}");
        }
    };
    assert!(evaluated_by(over_both) >= 2, "each instance's art");
    assert_eq!(evaluated_by(over_both), 0, "both instances again");

    // Two repeats, drawn from x 100 and x 300, each with two copies of a column of two squares.
    let mut d = Document::new(400.0, 300.0);
    let l = d.layers[0].id;
    let repeats = [0.0, 200.0].map(|x| {
        let source = [0.0, 60.0].map(|y| {
            let mut n = square(&mut d, x, y);
            n.appearance.effects.push(effect("test.shift"));
            Arc::new(n)
        });
        let kind = crate::pattern::RepeatKind::Grid {
            h_spacing: 0.0,
            v_spacing: 10.0,
            rows: 2,
            cols: 1,
            grid_type: crate::pattern::TileType::Grid,
            flip_rows: false,
            flip_cols: false,
        };
        let id = d.alloc_id();
        let spec = crate::pattern::RepeatSpec { kind, source: source.into() };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Repeat(spec))).unwrap();
        (id, x)
    });
    let over_all = || {
        for (repeat, x) in repeats {
            for y in [25.0, 85.0, 145.0, 205.0] {
                assert_eq!(hit_at(&d, x + 125.0, y, opt).map(|h| h.0), Some(repeat), "the square at {x}, {y}");
                let edge = Rect::new(x + 145.0, y - 5.0, x + 155.0, y + 5.0);
                assert_eq!(marquee(&d, edge, None, false), [repeat], "a marquee over the square at {x}, {y}");
            }
        }
    };
    assert!(evaluated_by(over_all) >= 8, "the art of each square in each copy");
    assert_eq!(evaluated_by(over_all), 0, "all copies again");
}

/// The objects in a copy that a live object draws have no ids. Each has a key of its own for its drawn art,
/// by the live object, the copy and its position in the copy, and so has the art of a symbol instance there.
#[test]
fn objects_in_copies_have_keys_of_their_own() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 300.0);
    let mut member = square(&mut d, 0.0, 0.0);
    member.appearance.effects.push(effect("test.shift"));
    group_symbol(&mut d, "Shifted", vec![Arc::new(member.clone())]);
    let sources = [0, 1].map(|_| Node::group(d.alloc_id(), vec![]));
    member.id = NodeId(0);
    let instance = || Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Shifted".into(), xf: Affine::IDENTITY });
    let copy = Node::group(NodeId(0), vec![Arc::new(member.clone()), Arc::new(member), Arc::new(instance()), Arc::new(instance())]);
    let keys = || {
        let mut keys = Vec::new();
        for source in &sources {
            for i in 0..3 {
                let _placed = Placement::copy(source, i, &copy);
                let children = copy.children().unwrap();
                keys.extend(children.iter().map(|c| drawn_key(c)));
                keys.extend(children.iter().filter_map(|c| InstanceArt::of(&d, c)).map(|art| (art.placement, NodeId(0))));
            }
        }
        keys
    };
    let first = keys();
    // Four objects and the art of two instances, in three copies of two live objects.
    assert_eq!(first.iter().collect::<HashSet<_>>().len(), 36);
    assert_eq!(keys(), first, "the same keys on the next pass");
    assert_eq!(drawn_key(&copy), (0, NodeId(0)), "outside the copies");
}

/// A group whose drawn art follows the pixels of an image in it is hit where it is drawn once the file
/// under the image's key is another one, by clicks and by marquees.
#[test]
fn art_drawn_from_an_images_pixels_is_evaluated_again_with_another_file() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(400.0, 200.0);
    let l = d.layers[0].id;
    let xf = craft_geom::Affine::IDENTITY;
    let im = crate::ImageObject { key: "photo".into(), width: 10, height: 10, xf, link: None, placement: Default::default(), pixels: None };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    let id = image.id;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(image)]);
    group.appearance.effects.push(effect("test.pixels"));
    d.insert(Some(l), 0, group).unwrap();
    let opt = HitOptions::default();
    d.images.insert("photo".into(), crate::ImageBlob::new("image/png", vec![0; 100]));
    assert_eq!(hit_at(&d, 125.0, 25.0, opt).map(|h| h.0), Some(id));
    assert_eq!(evaluated_by(|| assert_eq!(hit_at(&d, 126.0, 25.0, opt).map(|h| h.0), Some(id))), 0, "the same file");

    d.images.insert("photo".into(), crate::ImageBlob::new("image/png", vec![0; 200]));
    assert_eq!(hit_at(&d, 225.0, 25.0, opt).map(|h| h.0), Some(id), "where the other file draws it");
    assert_eq!(hit_at(&d, 125.0, 25.0, opt), None, "where the first file drew it");
    assert_eq!(marquee(&d, Rect::new(245.0, 20.0, 255.0, 30.0), None, true), [id]);
}

/// A compound path that a geometry effect moves keeps its hole where it is drawn, for clicks and
/// marquees.
#[test]
fn a_compound_paths_shifted_art_keeps_its_hole() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let outer = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default());
    let hole = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), Appearance::default());
    let c = d.alloc_id();
    let mut compound = Node::new(c, NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(hole)], rule: FillRule::EvenOdd });
    compound.appearance = Appearance::default_art().into();
    compound.appearance.effects.push(effect("test.shift"));
    d.insert(Some(l), 0, compound).unwrap();
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 105.0, 5.0, opt), Some((c, HitKind::Fill)), "its drawn fill");
    assert_eq!(hit_at(&d, 130.0, 30.0, opt), None, "its drawn hole");
    assert_eq!(hit_at(&d, 5.0, 5.0, opt), None, "its own place");
    assert_eq!(marquee(&d, Rect::new(155.0, 25.0, 165.0, 35.0), None, false), [c], "a marquee across the drawn edge");
    assert!(marquee(&d, Rect::new(-5.0, 25.0, 5.0, 35.0), None, false).is_empty(), "a marquee across its own edge");
}

/// A marquee touches a path that a geometry effect moves where it is drawn, and not at its own
/// place; in Outline view, at its own place.
#[test]
fn a_marquee_touches_a_paths_shifted_art_not_its_source() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let mut p = square(&mut d, 0.0, 0.0);
    p.appearance.effects.push(effect("test.shift"));
    let a = p.id;
    d.insert(Some(l), 0, p).unwrap();
    let (drawn, own) = (Rect::new(140.0, 40.0, 160.0, 60.0), Rect::new(40.0, 40.0, 60.0, 60.0));
    for leaves in [false, true] {
        assert_eq!(marquee(&d, drawn, None, leaves), [a], "where it is drawn");
        assert!(marquee(&d, own, None, leaves).is_empty(), "its own place");
        assert!(marquee_in_view(&d, drawn, None, leaves, true, false).is_empty(), "outline: no drawn art");
        assert_eq!(marquee_in_view(&d, own, None, leaves, true, false), [a], "outline: its own place");
    }
}

/// A group whose own geometry effect moves its members is clicked where each member is drawn: the
/// member, inside the group, is hit, and a locked member lets the click through to what is below
/// and is listed for unlocking there. A marquee there touches the group, or the member for Direct
/// Selection.
#[test]
fn a_groups_own_effect_moves_where_its_members_are_hit() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let below = square(&mut d, 150.0, 0.0);
    let (a, b) = (square(&mut d, 0.0, 0.0), square(&mut d, 50.0, 0.0));
    let (below_id, a_id, b_id, g) = (below.id, a.id, b.id, d.alloc_id());
    let mut group = Node::group(g, vec![Arc::new(a), Arc::new(b)]);
    group.appearance.effects.push(effect("test.shift"));
    d.insert(Some(l), 0, below).unwrap();
    d.insert(Some(l), 1, group).unwrap();
    let opt = HitOptions::default();
    let h = hit_test(&d, Point::new(125.0, 25.0), opt).unwrap();
    assert_eq!((h.leaf, h.top_object(None)), (a_id, g), "the first member, drawn there");
    assert_eq!(h.ancestry, [l, g, a_id]);
    assert_eq!(hit_at(&d, 175.0, 25.0, opt).map(|h| h.0), Some(b_id), "the second member, over the square below");
    assert_eq!(hit_at(&d, 25.0, 25.0, opt), None, "the first member's own place");
    assert_eq!(objects_at(&d, Point::new(175.0, 25.0), opt, None), [g, below_id]);
    let drawn = Rect::new(195.0, 20.0, 205.0, 30.0);
    assert_eq!(marquee(&d, drawn, None, false), [below_id, g]);
    assert_eq!(marquee(&d, drawn, None, true), [below_id, b_id]);
    assert!(marquee(&d, Rect::new(-5.0, 20.0, 5.0, 30.0), None, true).is_empty(), "the members' own place");
    d.node_mut(b_id).unwrap().locked = true;
    assert_eq!(hit_at(&d, 175.0, 25.0, opt).map(|h| h.0), Some(below_id), "a locked member lets the click through");
    assert_eq!(marquee(&d, drawn, None, true), [below_id], "nor does a marquee collect it");
    assert_eq!(locked_objects_at(&d, Point::new(175.0, 25.0), opt), [b_id], "the Unlock submenu lists it where it is drawn");
    assert!(locked_objects_at(&d, Point::new(75.0, 25.0), opt).is_empty(), "and not at its own place");
    // Outline view draws no effects: the members are clicked at their own places.
    let outline = HitOptions { outline: true, ..opt };
    assert_eq!(hit_at(&d, 0.5, 25.0, outline).map(|h| h.0), Some(a_id));
}

/// Does a live object have a visible effect that [`shifted_art`] draws its art with?
fn shifts_live(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && (e.id == "test.shift" || e.id == "test.copy"))
}

/// The live objects [`live_object`] makes.
const LIVE_KINDS: [&str; 5] = ["blend", "envelope", "repeat", "mesh", "placed document"];

/// A live object of `kind` ([`LIVE_KINDS`]) with a visible effect named `test.shift`, whose art
/// covers (0, 0) to (50, 50) without the effect. A blend has its other key 100 pt below.
fn live_object(d: &mut Document, kind: &str) -> Node {
    set_drawn_art(shifted_art);
    set_live_reshapes(shifts_live);
    let source = Arc::new(square(d, 0.0, 0.0));
    let made = match kind {
        "blend" => NodeKind::Blend { children: vec![source, Arc::new(square(d, 0.0, 100.0))], spec: Default::default() },
        "envelope" => NodeKind::Envelope {
            content: vec![source],
            kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 100.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        },
        "repeat" => {
            let grid = crate::pattern::RepeatKind::Grid {
                h_spacing: 0.0,
                v_spacing: 10.0,
                rows: 2,
                cols: 1,
                grid_type: crate::pattern::TileType::Grid,
                flip_rows: false,
                flip_cols: false,
            };
            NodeKind::Repeat(crate::pattern::RepeatSpec { kind: grid, source: vec![source] })
        }
        "mesh" => {
            let area = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0));
            NodeKind::Mesh(crate::GradientMesh::for_path_with(&area, 2, 2, &|_| (Color::BLACK, 1.0)).unwrap())
        }
        _ => NodeKind::PlacedDocument(Box::new(crate::PlacedDocument {
            link: crate::LinkInfo::new("/art/shifted.vectorcraft"),
            key: "hit-shifted".into(),
            bounding: false,
            page_box: crate::PageBox::Crop,
            width: 50.0,
            height: 50.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        })),
    };
    let mut n = Node::new(d.alloc_id(), made);
    n.appearance.effects.push(effect("test.shift"));
    n
}

/// The gap between a blend and the copy that its Transform effect makes of it is empty, whether the
/// effect holds the number of copies as a number or as text. Without copies the blend is hit anywhere in
/// its box.
#[test]
fn the_gap_between_a_blend_and_its_copy_misses_with_the_copies_given_as_text() {
    for (copies, gap) in [(serde_json::json!(1), false), (serde_json::json!("1"), false), (serde_json::json!(0), true)] {
        let mut d = Document::new(300.0, 300.0);
        let l = d.layers[0].id;
        let mut live = live_object(&mut d, "blend");
        let id = live.id;
        live.appearance.effects =
            vec![effect("test.copy"), crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": copies}), visible: true }];
        d.insert(Some(l), 0, live).unwrap();
        // The blend is drawn from 0 to 50 and again from 100 to 150.
        let at = |x: f64| hit_test(&d, Point::new(x, 25.0), HitOptions::default()).map(|h| h.top_object(None));
        assert_eq!([at(25.0), at(125.0)], [Some(id); 2], "{copies}: on the art");
        assert_eq!(at(75.0), gap.then_some(id), "{copies}: a click in the gap");
        let across = marquee(&d, Rect::new(70.0, 20.0, 80.0, 30.0), None, false);
        assert_eq!(!across.is_empty(), gap, "{copies}: a marquee in the gap");
    }
}

/// A blend, an envelope, a repeat, a mesh and a placed document that a geometry effect of their own
/// moves are clicked, listed and touched by a marquee where they are drawn, and not at their own
/// place. In Outline view, and with the effect hidden, they are at their own place.
#[test]
fn live_objects_are_hit_where_their_own_effect_draws_them() {
    for kind in LIVE_KINDS {
        let mut d = Document::new(300.0, 300.0);
        let l = d.layers[0].id;
        let live = live_object(&mut d, kind);
        let id = live.id;
        d.insert(Some(l), 0, live).unwrap();
        let (drawn, own) = (Point::new(125.0, 25.0), Point::new(25.0, 25.0));
        let at = |d: &Document, p, opt| hit_test(d, p, opt).map(|h| h.top_object(None));
        // Across the top edge of the art, drawn and at its own place.
        let (drawn_edge, own_edge) = (Rect::new(120.0, -5.0, 130.0, 5.0), Rect::new(20.0, -5.0, 30.0, 5.0));
        let opt = HitOptions::default();
        assert_eq!(at(&d, drawn, opt), Some(id), "{kind}: where it is drawn");
        assert_eq!(at(&d, own, opt), None, "{kind}: its own place");
        assert_eq!(objects_at(&d, drawn, opt, None), [id], "{kind}");
        assert_eq!(leaves_at(&d, drawn, opt).first().map(|h| h.top_object(None)), Some(id), "{kind}");
        assert!(objects_at(&d, own, opt, None).is_empty() && leaves_at(&d, own, opt).is_empty(), "{kind}: nothing listed at its own place");
        assert_eq!(marquee(&d, drawn_edge, None, false), [id], "{kind}: a marquee where it is drawn");
        assert!(marquee(&d, own_edge, None, false).is_empty(), "{kind}: a marquee at its own place");
        assert_eq!(marquee_in_view(&d, own_edge, None, false, true, false), [id], "{kind}: Outline view");
        assert!(marquee_in_view(&d, drawn_edge, None, false, true, false).is_empty(), "{kind}: no drawn art in Outline view");

        d.node_mut(id).unwrap().appearance.effects[0].visible = false;
        assert_eq!(at(&d, own, opt), Some(id), "{kind}: a hidden effect");
        assert_eq!(at(&d, drawn, opt), None, "{kind}: a hidden effect draws nothing there");
        assert_eq!(marquee(&d, own_edge, None, false), [id], "{kind}: a marquee with a hidden effect");
    }
}

/// The pointer moving over a live object with a geometry effect of its own, and over the place its
/// sources are stored, evaluates its art once until it changes.
#[test]
fn hovers_over_a_live_object_evaluate_its_drawn_art_once() {
    for kind in ["blend", "envelope", "repeat", "mesh"] {
        let mut d = Document::new(300.0, 300.0);
        let l = d.layers[0].id;
        let live = live_object(&mut d, kind);
        let id = live.id;
        d.insert(Some(l), 0, live).unwrap();
        let evaluated = || DRAWN_EVALUATED.with(std::cell::Cell::get);
        let before = evaluated();
        let hover = |d: &Document| {
            for x in [110.0, 120.0, 130.0] {
                assert!(hit_at(d, x, 25.0, HitOptions::default()).is_some(), "{kind} at {x}");
                assert_eq!(hit_at(d, x - 100.0, 25.0, HitOptions::default()), None, "{kind} at {}", x - 100.0);
            }
        };
        hover(&d);
        assert_eq!(evaluated(), before + 1, "{kind}: evaluated once");
        d.node_mut(id).unwrap().opacity = 0.5;
        hover(&d);
        assert_eq!(evaluated(), before + 2, "{kind}: evaluated again after a change");
    }
}

/// The drawn art of a placed document with a geometry effect of its own is kept while no placed file
/// is read, and evaluated again once one is.
#[test]
fn a_placed_documents_drawn_art_is_kept_until_a_file_is_read() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let live = live_object(&mut d, "placed document");
    d.insert(Some(l), 0, live).unwrap();
    let evaluated = || DRAWN_EVALUATED.with(std::cell::Cell::get);
    let hover = |x: f64| assert!(hit_at(&d, x, 25.0, HitOptions::default()).is_some(), "at {x}");
    let revision = crate::placed_document::reads_revision;
    let caller = crate::placed_document::tests::stand_for;
    caller(0);
    // A test on another thread can read a file, which lets the kept art go once.
    let again = loop {
        let read = revision();
        hover(110.0);
        let before = evaluated();
        hover(120.0);
        hover(130.0);
        if revision() == read {
            break evaluated() - before;
        }
    };
    assert_eq!(again, 0, "kept while nothing is read");

    let mut other = live_object(&mut Document::new(10.0, 10.0), "placed document");
    let NodeKind::PlacedDocument(placed) = &mut other.kind else { panic!("not a placed document") };
    placed.key = "hit-shifted-other".into();
    let read = (Document::new(50.0, 50.0), Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 50.0, 50.0));
    crate::placed_document::prime(placed, Arc::new(b"other".to_vec()), read);
    let before = evaluated();
    hover(110.0);
    assert!(evaluated() > before, "evaluated again after a read");

    // A caller that may read other files gets art of its own, which is kept too.
    let evaluations = loop {
        let read = revision();
        caller(0);
        hover(110.0);
        let first = evaluated();
        caller(1);
        hover(120.0);
        let second = evaluated();
        hover(130.0);
        caller(0);
        if revision() == read {
            break (second > first, evaluated() - second);
        }
    };
    assert_eq!(evaluations, (true, 0), "evaluated again for another caller, once");
}

/// Direct and Group Selection find a key of a blend with a geometry effect of its own where it is
/// drawn, and a locked key there is listed for unlocking. In isolation mode the keys are clicked and
/// touched where they are stored.
#[test]
fn the_keys_of_a_moved_blend_are_hit_where_they_are_drawn_and_edited_where_they_are_stored() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let live = live_object(&mut d, "blend");
    let (blend, key) = (live.id, live.children().unwrap()[0].id);
    d.insert(Some(l), 0, live).unwrap();
    let opt = HitOptions::default();
    let hit = hit_test(&d, Point::new(125.0, 25.0), opt).unwrap();
    assert_eq!((hit.leaf, hit.ancestry), (key, vec![l, blend, key]));
    let (drawn_edge, own_edge) = (Rect::new(120.0, -5.0, 130.0, 5.0), Rect::new(20.0, -5.0, 30.0, 5.0));

    let isolated = HitOptions { scope: Some(blend), ..opt };
    assert_eq!(hit_at(&d, 25.0, 25.0, isolated).map(|h| h.0), Some(key), "isolated: where it is stored");
    assert_eq!(hit_at(&d, 125.0, 25.0, isolated), None, "isolated: where the effect draws it");
    assert_eq!(leaves_at(&d, Point::new(25.0, 25.0), isolated).first().map(|h| h.leaf), Some(key));
    assert_eq!(marquee(&d, own_edge, Some(blend), false), [key]);
    assert!(marquee(&d, drawn_edge, Some(blend), false).is_empty());

    d.node_mut(key).unwrap().locked = true;
    assert_eq!(locked_objects_at(&d, Point::new(125.0, 25.0), opt), [key]);
    assert!(locked_objects_at(&d, Point::new(25.0, 25.0), opt).is_empty());
    assert_eq!(locked_objects_at(&d, Point::new(25.0, 25.0), isolated), [key]);
}

/// The place of a mesh that its own effect draws elsewhere counts outside the mask of an isolated clip
/// group for the selection tools, which edit what the mask hides there, and for nothing else.
#[test]
fn the_grid_of_a_moved_mesh_is_found_outside_the_mask_of_an_isolated_clip_group() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let mesh = live_object(&mut d, "mesh");
    let id = mesh.id;
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 50.0)), Appearance::default());
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(mesh)]);
    group.set_clips(true);
    let scope = Some(d.insert(Some(l), 0, group).unwrap());
    let at = |x: f64, opt| hits_without_own_effects(&d, id, Point::new(x, 25.0), opt);
    let (opt, tools) = (HitOptions::default(), HitOptions { clip_outlines: true, ..HitOptions::default() });
    assert_eq!(at(40.0, HitOptions { scope, ..tools }), Some(true), "isolated, outside the mask");
    assert_eq!(at(60.0, HitOptions { scope, ..tools }), Some(false), "isolated, off the grid");
    assert_eq!(at(40.0, HitOptions { scope, ..opt }), Some(false), "a tool that keeps to the mask");
    assert_eq!(at(40.0, tools), Some(false), "not isolated");
    assert_eq!(at(10.0, tools), Some(true), "inside the mask");
}

/// Whether an object's own effects reshape it is told without testing a point: for a visible object that
/// shows in Preview only.
#[test]
fn whether_own_effects_reshape_an_object_is_told_without_a_hit_test() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let mesh = live_object(&mut d, "mesh");
    let id = d.insert(Some(l), 0, mesh).unwrap();
    let opt = HitOptions::default();
    LEAVES_TESTED.with(|c| c.set(0));
    assert!(own_effects_reshape(&d, id, opt));
    assert!(!own_effects_reshape(&d, id, HitOptions { outline: true, ..opt }), "in Outline view");
    assert!(!own_effects_reshape(&d, l, opt), "a layer");
    d.node_mut(id).unwrap().visible = false;
    assert!(!own_effects_reshape(&d, id, opt), "hidden");
    assert_eq!(LEAVES_TESTED.with(std::cell::Cell::get), 0, "no object is hit-tested");
}

/// A layer whose own geometry effect moves its art is clicked and marqueed where the art is
/// drawn. With the layer's Preview off, its art is clicked at its own place, in outline.
#[test]
fn a_layers_own_effect_moves_where_its_art_is_hit() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let a = square(&mut d, 0.0, 0.0);
    let a_id = a.id;
    d.insert(Some(l), 0, a).unwrap();
    d.node_mut(l).unwrap().appearance.effects.push(effect("test.shift"));
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 125.0, 25.0, opt), Some((a_id, HitKind::Fill)), "where it is drawn");
    assert_eq!(hit_at(&d, 25.0, 25.0, opt), None, "its own place");
    assert_eq!(objects_at(&d, Point::new(125.0, 25.0), opt, None), [a_id]);
    assert!(objects_at(&d, Point::new(25.0, 25.0), opt, None).is_empty());
    let (drawn, own) = (Rect::new(145.0, 20.0, 155.0, 30.0), Rect::new(-5.0, 20.0, 5.0, 30.0));
    for leaves in [false, true] {
        assert_eq!(marquee(&d, drawn, None, leaves), [a_id], "a marquee where it is drawn");
        assert!(marquee(&d, own, None, leaves).is_empty(), "a marquee at its own place");
    }
    if let Some(NodeKind::Layer { preview, .. }) = d.node_mut(l).map(|n| &mut n.kind) {
        *preview = false;
    }
    assert_eq!(hit_at(&d, 0.5, 25.0, opt), Some((a_id, HitKind::Outline)), "preview off: its own outline");
    assert_eq!(hit_at(&d, 125.0, 25.0, opt), None, "preview off: no drawn art");
    assert_eq!(marquee(&d, own, None, false), [a_id], "preview off: a marquee at its own place");
}

/// In a layer whose own geometry effect moves its art, a sublayer with Preview off is clicked in
/// outline: on the outline of its art where the art is drawn, not inside its fill.
#[test]
fn a_preview_off_sublayer_of_an_effected_layer_is_clicked_in_outline() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let sub = d.alloc_id();
    d.insert(Some(l), 0, Node::layer(sub, "Sub", crate::LayerColor::Preset(2))).unwrap();
    let a = square(&mut d, 0.0, 0.0);
    let a_id = a.id;
    d.insert(Some(sub), 0, a).unwrap();
    d.node_mut(l).unwrap().appearance.effects.push(effect("test.shift"));
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 125.0, 25.0, opt), Some((a_id, HitKind::Fill)), "preview on: inside its fill");
    if let Some(NodeKind::Layer { preview, .. }) = d.node_mut(sub).map(|n| &mut n.kind) {
        *preview = false;
    }
    assert_eq!(hit_at(&d, 125.0, 25.0, opt), None, "preview off: inside its fill");
    assert_eq!(hit_at(&d, 100.5, 25.0, opt), Some((a_id, HitKind::Outline)), "preview off: on its outline");
}

/// A group with fills and strokes of its own around an instance of a symbol whose art has an
/// effect is clicked where its art is drawn, though no object in the group has an effect.
#[test]
fn a_painted_group_around_an_effected_symbols_instance_is_hit_where_its_art_is_drawn() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let mut art = square(&mut d, 0.0, 0.0);
    art.appearance.effects.push(effect("test.raster"));
    d.symbols.push(crate::Symbol { dynamic: false, name: "Effected".into(), art: Arc::new(art) });
    let (g, inst) = (d.alloc_id(), d.alloc_id());
    let instance = Node::new(inst, NodeKind::SymbolInstance { symbol: "Effected".into(), xf: craft_geom::Affine::IDENTITY });
    let mut group = Node::group(g, vec![Arc::new(instance)]);
    group.appearance = Appearance::default_art().into();
    d.insert(Some(l), 0, group).unwrap();
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 125.0, 25.0, opt), Some((inst, HitKind::Fill)), "where its art is drawn");
    assert_eq!(objects_at(&d, Point::new(125.0, 25.0), opt, None), [g]);
}

/// In a layer with fills and strokes of its own whose art is evaluated for a member's geometry
/// effect, an Intertwine group's members are still clicked in the order they are drawn at the
/// click: where the lower member is woven over the upper one, the click takes the lower member.
#[test]
fn an_intertwine_group_in_a_layers_drawn_art_is_hit_in_its_woven_order() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    d.node_mut(l).unwrap().appearance = Appearance::default_art().into();
    let mut a = square(&mut d, 0.0, 100.0);
    a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(25.0, 100.0, 50.0, 150.0))));
    let b = square(&mut d, 25.0, 100.0);
    let (a_id, b_id, g) = (a.id, b.id, d.alloc_id());
    d.insert(Some(l), 0, Node::new(g, NodeKind::Intertwine { children: vec![Arc::new(a), Arc::new(b)] })).unwrap();
    let mut moved = square(&mut d, 200.0, 0.0);
    moved.appearance.effects.push(effect("test.shift"));
    d.insert(Some(l), 1, moved).unwrap();
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 40.0, 125.0, opt), Some((a_id, HitKind::Fill)), "where the lower member is woven over");
    assert_eq!(hit_at(&d, 60.0, 125.0, opt), Some((b_id, HitKind::Fill)), "where the upper member is drawn over");
}

/// An Intertwine group whose own geometry effect moves its members is clicked and marqueed where they
/// are drawn, and in outline at their own places.
#[test]
fn an_intertwine_group_with_a_geometry_effect_is_hit_where_its_art_is_drawn() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let mut a = square(&mut d, 0.0, 0.0);
    a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(25.0, 0.0, 50.0, 50.0))));
    let b = square(&mut d, 25.0, 0.0);
    let (a_id, b_id, g) = (a.id, b.id, d.alloc_id());
    let mut woven = Node::new(g, NodeKind::Intertwine { children: vec![Arc::new(a), Arc::new(b)] });
    woven.appearance.effects.push(effect("test.shift"));
    d.insert(Some(l), 0, woven).unwrap();
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 110.0, 25.0, opt), Some((a_id, HitKind::Fill)), "where it is drawn");
    assert_eq!(hit_at(&d, 165.0, 25.0, opt), Some((b_id, HitKind::Fill)), "where it is drawn");
    assert_eq!(hit_at(&d, 10.0, 25.0, opt), None, "its own place");
    let (drawn, own) = (Rect::new(95.0, 20.0, 105.0, 30.0), Rect::new(-5.0, 20.0, 5.0, 30.0));
    assert_eq!(marquee(&d, drawn, None, false), [g], "a marquee where it is drawn");
    assert_eq!(marquee(&d, drawn, None, true), [a_id], "the object it touches there");
    assert!(marquee(&d, own, None, false).is_empty(), "a marquee at its own place");
    let outline = HitOptions { outline: true, ..opt };
    assert_eq!(hit_at(&d, 0.5, 25.0, outline), Some((a_id, HitKind::Outline)), "outline: its own place");
    assert_eq!(hit_at(&d, 100.5, 25.0, outline), None, "outline: no drawn art");
}

/// The clipping path of a clip group and of a clipping layer is still marqueed by its own geometry
/// when a geometry effect moves what it draws.
#[test]
fn a_clipping_path_keeps_its_own_geometry_under_a_geometry_effect() {
    set_drawn_art(shifted_art);
    let edge = Rect::new(-5.0, 40.0, 5.0, 60.0);
    // A clip group.
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mut mask, art) = half_clipped(&mut d);
    mask.appearance.effects.push(effect("test.shift"));
    let (g, mask_id, art_id) = (d.alloc_id(), mask.id, art.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert_eq!(marquee(&d, edge, None, true), [mask_id, art_id], "clip group");
    // A clipping layer.
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mut mask, art) = half_clipped(&mut d);
    mask.appearance.effects.push(effect("test.shift"));
    let (mask_id, art_id) = (mask.id, art.id);
    let layer = d.node_mut(l).unwrap();
    if let NodeKind::Layer { children, clip, .. } = &mut layer.kind {
        (*children, *clip) = (vec![Arc::new(mask), Arc::new(art)], true);
    }
    assert_eq!(marquee(&d, edge, None, true), [mask_id, art_id], "clipping layer");
}

/// The selection tools take the clipping path of a clip group whose own geometry effect moves it
/// on its outline where it is drawn, before the art it clips, and not at its own place.
#[test]
fn a_clip_groups_own_effect_moves_where_its_mask_outline_is_hit() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(400.0, 200.0);
    let l = d.layers[0].id;
    let (contour, _) = half_clipped(&mut d);
    let mut mask = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(contour)], rule: FillRule::NonZero });
    mask.set_clipping_path(true);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 60.0)), Appearance::default_art());
    let (g, mask_id, art_id) = (d.alloc_id(), mask.id, art.id);
    let mut clip = Node::group(g, vec![Arc::new(art), Arc::new(mask)]);
    clip.set_clips(true);
    clip.appearance.effects.push(effect("test.shift"));
    d.insert(Some(l), 0, clip).unwrap();
    let tools = HitOptions { clip_outlines: true, ..HitOptions::default() };
    assert_eq!(hit_at(&d, 199.5, 50.0, tools), Some((mask_id, HitKind::Outline)), "the drawn edge, over the art");
    assert_eq!(hit_at(&d, 150.0, 50.0, tools).map(|h| h.0), Some(art_id), "the drawn art inside the mask");
    assert_eq!(hit_at(&d, 0.5, 50.0, tools), None, "the mask's own edge");
    let interiors = HitOptions { unfilled_interiors: true, ..tools };
    assert_eq!(hit_at(&d, 180.0, 80.0, interiors), None, "the compound mask's empty drawn interior");
    assert_eq!(hit_at(&d, 150.0, 50.0, interiors).map(|h| h.0), Some(art_id), "painted art still hits");
    assert_eq!(hit_at(&d, 199.5, 50.0, interiors), Some((mask_id, HitKind::Outline)), "the mask outline still hits");
    // The same clip group in a group whose own effect moves it.
    let mut d = Document::new(400.0, 200.0);
    let l = d.layers[0].id;
    let (mask, art) = half_clipped(&mut d);
    let (g, mask_id, art_id) = (d.alloc_id(), mask.id, art.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    let mut outer = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
    outer.appearance.effects.push(effect("test.shift"));
    d.insert(Some(l), 0, outer).unwrap();
    assert_eq!(hit_at(&d, 199.5, 50.0, tools), Some((mask_id, HitKind::Outline)), "in a moved group: the drawn edge, over the art");
    assert_eq!(hit_at(&d, 150.0, 50.0, tools).map(|h| h.0), Some(art_id), "in a moved group: the drawn art");
}

/// In isolation mode in a clip group whose own geometry effect moves it, the selection tools take
/// the art outside the clipping mask by its own geometry, for a marquee as for a click.
#[test]
fn an_isolated_clip_group_with_its_own_effect_is_marqueed_by_its_members_own_geometry() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(400.0, 200.0);
    let l = d.layers[0].id;
    let (mask, art) = half_clipped(&mut d);
    let (g, art_id) = (d.alloc_id(), art.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    clip.appearance.effects.push(effect("test.shift"));
    d.insert(Some(l), 0, clip).unwrap();
    let tools = HitOptions { clip_outlines: true, scope: Some(g), ..HitOptions::default() };
    assert_eq!(hit_at(&d, 150.0, 50.0, tools).map(|h| h.0), Some(art_id), "a click outside the mask");
    let edge = Rect::new(190.0, 40.0, 210.0, 60.0);
    for leaves in [false, true] {
        assert_eq!(marquee(&d, edge, Some(g), leaves), [art_id], "a marquee across its own edge outside the mask");
    }
}

/// A clip group whose drawn art holds only its clipping path still has the art it clips clicked
/// inside the mask.
#[test]
fn a_clip_groups_art_is_hit_when_its_drawn_art_holds_only_the_clipping_path() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(400.0, 200.0);
    let l = d.layers[0].id;
    let (mask, art) = half_clipped(&mut d);
    let (g, art_id) = (d.alloc_id(), art.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    clip.appearance.effects.push(effect("test.mask_only"));
    d.insert(Some(l), 0, clip).unwrap();
    let opt = HitOptions::default();
    assert_eq!(hit_at(&d, 50.0, 50.0, opt), Some((art_id, HitKind::Fill)), "inside the mask");
    assert_eq!(objects_at(&d, Point::new(50.0, 50.0), opt, None), [g]);
    assert!(hit_at(&d, 150.0, 50.0, opt).is_none(), "outside the mask");
}

/// Every test of a clip group by its clipping path follows the region a live effect moved it to:
/// the selected art hidden by the mask, a click into a group holding the clip group, the locked
/// objects under the pointer, and, below a clipping layer whose Preview is on, art on a sublayer
/// whose Preview is off, which is clicked in outline while the layer above clips by its region.
#[test]
fn every_clip_test_follows_the_moved_region() {
    set_clip_region(moved_clip_region);
    let (moved, own) = (Point::new(150.0, 50.0), Point::new(50.0, 50.0));
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mut mask, art) = half_clipped(&mut d);
    mask.appearance.effects.push(test_move());
    let (g, art_id) = (d.alloc_id(), art.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    let outer = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
    d.insert(Some(l), 0, outer.clone()).unwrap();
    let opt = HitOptions::default();
    assert_eq!(selected_hidden_at(&d, own, opt, &[art_id]), Some(art_id), "hidden at the clipping path's own place");
    assert_eq!(selected_hidden_at(&d, moved, opt, &[art_id]), None, "shown in the moved region");
    let symbols = d.symbol_boxes();
    assert_eq!(hit_any(&outer, moved, opt, &symbols), Some(HitKind::Fill));
    assert_eq!(hit_any(&outer, own, opt, &symbols), None);
    d.node_mut(art_id).unwrap().locked = true;
    assert_eq!(locked_objects_at(&d, moved, opt), [art_id]);
    assert!(locked_objects_at(&d, own, opt).is_empty());

    // A clipping layer holding the mask and a sublayer whose Preview is off, with the art.
    let mut d = Document::new(300.0, 200.0);
    let top = d.layers[0].id;
    let (mut mask, art) = half_clipped(&mut d);
    mask.appearance.effects.push(test_move());
    let art_id = art.id;
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    if let NodeKind::Layer { children, preview, .. } = &mut sublayer.kind {
        (*children, *preview) = (vec![Arc::new(art)], false);
    }
    d.insert(Some(top), 0, sublayer).unwrap();
    d.insert(Some(top), 0, mask).unwrap();
    d.node_mut(top).unwrap().set_clips(true);
    // The art's top edge, at the clipping path's own place and in the moved region.
    let (own, moved) = (Point::new(50.0, 0.5), Point::new(150.0, 0.5));
    assert!(hit_test(&d, own, opt).is_none());
    assert_eq!(hit_test(&d, moved, opt).map(|h| h.leaf), Some(art_id));
    assert_eq!(selected_hidden_at(&d, own, opt, &[art_id]), Some(art_id));
    assert_eq!(selected_hidden_at(&d, moved, opt, &[art_id]), None);
}

/// The art a mask hides counts only for a selected object: there a click hits nothing, and the
/// selection tools grab the selection by that art. Not where the art shows (the click hits it),
/// beyond the art, for the clip group selected as a whole, nor for art a click can't hit (locked,
/// hidden, outside the isolated container). A layer's clipping mask hides art as a clip group's
/// does.
#[test]
fn a_selected_objects_art_hidden_by_a_mask_is_found_under_the_pointer() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mask, art) = half_clipped(&mut d);
    let (g, art_id) = (d.alloc_id(), art.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    let (hidden, shown, beyond) = (Point::new(150.0, 50.0), Point::new(50.0, 50.0), Point::new(250.0, 50.0));
    let opt = HitOptions::default();
    assert!(hit_test(&d, hidden, opt).is_none());
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[art_id]), Some(art_id));
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[]), None);
    assert_eq!(selected_hidden_at(&d, shown, opt, &[art_id]), None);
    assert_eq!(selected_hidden_at(&d, beyond, opt, &[art_id]), None);
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[g]), None);
    assert_eq!(selected_hidden_at(&d, hidden, HitOptions { scope: Some(g), ..opt }, &[art_id]), Some(art_id));
    assert_eq!(selected_hidden_at(&d, hidden, HitOptions { scope: Some(art_id), ..opt }, &[art_id]), Some(art_id));
    let other = d.add_layer(Some("Other"));
    assert_eq!(selected_hidden_at(&d, hidden, HitOptions { scope: Some(other), ..opt }, &[art_id]), None);
    for change in [|n: &mut Node| n.locked = true, |n: &mut Node| n.visible = false] {
        let mut d = d.clone();
        change(d.node_mut(art_id).unwrap());
        assert_eq!(selected_hidden_at(&d, hidden, opt, &[art_id]), None);
    }
    // A layer's clipping mask.
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mask, art) = half_clipped(&mut d);
    let art_id = art.id;
    d.insert(Some(l), 0, mask).unwrap();
    d.insert(Some(l), 1, art).unwrap();
    d.node_mut(l).unwrap().set_clips(true);
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[art_id]), Some(art_id));
}

/// How a click reaches a selected object, which searches its parents' children, is looked up
/// only when a mask around it hides its art under the pointer: a press beside thousands of
/// selected objects under no clip looks up none of them. Art that one of several nested clip
/// groups hides is still found, also below thousands of selected objects no mask hides.
#[test]
fn only_selected_objects_a_mask_hides_are_checked_for_a_click_reaching_them() {
    let count = |d: &Document, p: Point, selected: &[NodeId]| {
        PATHS_CHECKED.with(|c| c.set(0));
        let found = selected_hidden_at(d, p, HitOptions::default(), selected);
        (found, PATHS_CHECKED.with(std::cell::Cell::get))
    };
    // `art` (0..200 × 0..100) in five nested clip groups, each clipping to 0..200 but the one at
    // `narrow` (counted from the inside), which clips to 0..100 and so hides the art at (150, 50).
    let nested = |narrow: Option<usize>| {
        let mut d = Document::new(300.0, 200.0);
        let l = d.layers[0].id;
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Appearance::default_art());
        let art_id = art.id;
        let mut inner = art;
        for depth in 0..5 {
            let right = if narrow == Some(depth) { 100.0 } else { 200.0 };
            let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, right, 100.0)), Appearance::default());
            let mut g = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(inner)]);
            g.set_clips(true);
            inner = g;
        }
        d.insert(Some(l), 0, inner).unwrap();
        (d, l, art_id)
    };
    // 3,000 selected squares (0..10 × 0..10) on the layer, after whatever it holds.
    let squares = |d: &mut Document, l: NodeId| {
        let at = d.node(l).and_then(|n| n.children()).map_or(0, Vec::len);
        (0..3000)
            .map(|i| {
                let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
                d.insert(Some(l), at + i, square).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let p = Point::new(150.0, 50.0);
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let flat = squares(&mut d, l);
    assert_eq!(count(&d, p, &flat), (None, 0), "a press beside them");
    assert_eq!(count(&d, Point::new(5.0, 5.0), &flat), (None, 0), "a press on them");
    let (d, _, art_id) = nested(None);
    assert_eq!(count(&d, p, &[art_id]), (None, 0), "no clip hides it");
    for depth in 0..5 {
        let (d, _, art_id) = nested(Some(depth));
        assert_eq!(count(&d, p, &[art_id]), (Some(art_id), 1), "hidden by the clip group {depth} levels out");
    }
    let (mut d, l, art_id) = nested(Some(2));
    let mut selected = vec![art_id];
    selected.extend(squares(&mut d, l));
    assert_eq!(count(&d, p, &selected), (Some(art_id), 1), "below the squares");
}

/// A selected group's own art is what a click would hit in it: not a hidden or locked child, nor
/// art its own clipping mask hides, all under the pointer where an outer mask hides them.
#[test]
fn a_selected_groups_hidden_art_counts_only_where_a_click_would_hit_it() {
    // An outer clip group masking to the left half (0..100); the selected group inside it holds
    // `child` (100..200 × 0..100, under the pointer at (150, 50)) and `shown` (inside the mask).
    let build = |change: &dyn Fn(&mut Node, &mut Node)| {
        let mut d = Document::new(300.0, 200.0);
        let l = d.layers[0].id;
        let outer_mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
        let mut child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 0.0, 200.0, 100.0)), Appearance::default_art());
        let shown = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), Appearance::default_art());
        let (gid, cid) = (d.alloc_id(), d.alloc_id());
        let mut group = Node::group(gid, vec![Arc::new(shown)]);
        change(&mut group, &mut child);
        if let NodeKind::Group { children, .. } = &mut group.kind {
            children.push(Arc::new(child));
        }
        let mut clip = Node::group(cid, vec![Arc::new(outer_mask), Arc::new(group)]);
        clip.set_clips(true);
        d.insert(Some(l), 0, clip).unwrap();
        (d, gid)
    };
    let (hidden, opt) = (Point::new(150.0, 50.0), HitOptions::default());
    let (d, g) = build(&|_, _| {});
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[g]), Some(g));
    let (d, g) = build(&|_, child| child.visible = false);
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[g]), None, "a hidden child");
    let (d, g) = build(&|_, child| child.locked = true);
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[g]), None, "a locked child");
    // The selected group is a clip group too, whose own mask (its first child, 10..40) leaves
    // `child` out.
    let (d, g) = build(&|group, _| group.set_clips(true));
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[g]), None, "its own mask");
}

/// A selected guide path where a mask hides it counts only while guides can be clicked: not
/// while they are locked or hidden (`skip_guides`), as a click on it then hits nothing.
#[test]
fn a_selected_guide_hidden_by_a_mask_counts_only_while_guides_can_be_clicked() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mask, mut art) = half_clipped(&mut d);
    if let NodeKind::Path { guide, .. } = &mut art.kind {
        *guide = true;
    }
    let (g, guide_id) = (d.alloc_id(), art.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    let (hidden, opt) = (Point::new(150.0, 50.0), HitOptions::default());
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[guide_id]), Some(guide_id));
    assert_eq!(selected_hidden_at(&d, hidden, HitOptions { skip_guides: true, ..opt }, &[guide_id]), None);
}

/// #8538: while guides are locked or hidden (`skip_guides`), a marquee touches no guide path, at
/// the top of a layer or in a group (the group is not taken for it), nor in a group in a group,
/// with leaves or without. The group's other members still take it, and with the guides unlocked
/// the guide does.
#[test]
fn a_marquee_skips_guide_paths_in_groups_while_guides_are_locked() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let guide = |d: &mut Document, r: Rect| {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default_art());
        if let NodeKind::Path { guide, .. } = &mut n.kind {
            *guide = true;
        }
        n
    };
    let top = guide(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0));
    let inner = guide(&mut d, Rect::new(100.0, 0.0, 120.0, 20.0));
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(200.0, 0.0, 220.0, 20.0)), Appearance::default_art());
    let (top_id, inner_id, art_id) = (top.id, inner.id, art.id);
    let (outer_id, nested_id) = (d.alloc_id(), d.alloc_id());
    let nested = Node::group(nested_id, vec![Arc::new(inner)]);
    d.insert(Some(l), 0, top).unwrap();
    d.insert(Some(l), 1, Node::group(outer_id, vec![Arc::new(nested), Arc::new(art)])).unwrap();
    let (on_top, on_inner, on_art) = (Rect::new(-5.0, 5.0, 5.0, 10.0), Rect::new(95.0, 5.0, 105.0, 10.0), Rect::new(195.0, 5.0, 205.0, 10.0));
    for leaves in [false, true] {
        let m = |r: Rect, skip: bool| marquee_in_view(&d, r, None, leaves, false, skip);
        assert!(m(on_top, true).is_empty(), "a guide at the top, leaves {leaves}");
        assert!(m(on_inner, true).is_empty(), "a guide in a group in a group, leaves {leaves}");
        assert!(m(Rect::new(0.0, 0.0, 300.0, 200.0), true).iter().all(|id| ![top_id, inner_id].contains(id)), "all, leaves {leaves}");
        assert_eq!(m(on_art, true), [if leaves { art_id } else { outer_id }], "the group's art, leaves {leaves}");
        // Unlocked: the guides are touched.
        assert_eq!(m(on_top, false), [top_id], "unlocked, leaves {leaves}");
        assert_eq!(m(on_inner, false), [if leaves { inner_id } else { outer_id }], "unlocked, leaves {leaves}");
    }
    // An enclosing loop's candidates leave them out alike.
    assert!(enclosure_candidates(&d, on_inner, None, false, true).is_empty());
    assert_eq!(enclosure_candidates(&d, on_inner, None, false, false), [inner_id]);
}

/// #8538: an enclosing loop's candidates leave out a compound path whose touched contours are all
/// locked or hidden guides, as the marquee does.
#[test]
fn guide_contours_do_not_make_a_compound_an_enclosure_candidate() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let part = |d: &mut Document, r: Rect| {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default_art());
        if let NodeKind::Path { guide, .. } = &mut n.kind {
            *guide = true;
        }
        Arc::new(n)
    };
    let (a, b) = (part(&mut d, Rect::new(10.0, 10.0, 50.0, 50.0)), part(&mut d, Rect::new(20.0, 20.0, 40.0, 40.0)));
    let id = d.alloc_id();
    let mut compound = Node::group(id, vec![]);
    compound.kind = NodeKind::Compound { children: vec![a, b], rule: Default::default() };
    d.insert(Some(l), 0, compound).unwrap();
    let r = Rect::new(0.0, 0.0, 60.0, 60.0);
    assert!(enclosure_candidates(&d, r, None, false, true).is_empty(), "locked or hidden");
    assert_eq!(enclosure_candidates(&d, r, None, false, false), [id], "shown and unlocked");
}

/// A selected path in a Shaper group's original shapes, where an outer mask hides it, counts only
/// while those shapes can be clicked (Construction mode, with them isolated), however deep it
/// lies in them.
#[test]
fn a_selected_path_in_a_shaper_groups_hidden_shapes_counts_only_in_construction_mode() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    // The outer clip group masks to 0..100; the path, 100..200, lies in the Shaper group's
    // original shapes (its first child), under (150, 50).
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 0.0, 200.0, 100.0)), Appearance::default_art());
    let path_id = path.id;
    let mut sources = Node::group(d.alloc_id(), vec![Arc::new(path)]);
    sources.name = Some(crate::shaper::SOURCES.into());
    let sources_id = sources.id;
    let face = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), Appearance::default_art());
    let mut shaper = Node::group(d.alloc_id(), vec![Arc::new(sources), Arc::new(face)]);
    shaper.extras_mut().shaper = Some(Box::default());
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(shaper)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    let (hidden, opt) = (Point::new(150.0, 50.0), HitOptions::default());
    assert_eq!(selected_hidden_at(&d, hidden, opt, &[path_id]), None);
    assert_eq!(selected_hidden_at(&d, hidden, HitOptions { scope: Some(sources_id), ..opt }, &[path_id]), Some(path_id));
}

/// On a layer whose Preview is off, a click hits art in outline, and the canvas draws a clip
/// group's art whole there: no mask hides a selected object's art, on its outline or inside its
/// fill. With Preview on, the mask hides the art inside its fill.
#[test]
fn a_selected_objects_art_on_a_preview_off_layer_is_not_hidden_by_its_mask() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mask, art) = half_clipped(&mut d);
    let (g, art_id) = (d.alloc_id(), art.id);
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    let opt = HitOptions::default();
    assert_eq!(selected_hidden_at(&d, Point::new(150.0, 50.0), opt, &[art_id]), Some(art_id), "Preview on, inside the fill");
    if let NodeKind::Layer { preview, .. } = &mut d.node_mut(l).unwrap().kind {
        *preview = false;
    }
    assert_eq!(selected_hidden_at(&d, Point::new(150.0, 50.0), opt, &[art_id]), None, "inside the fill");
    assert_eq!(selected_hidden_at(&d, Point::new(200.0, 50.0), opt, &[art_id]), None, "on the outline");
    assert_eq!(hit_test(&d, Point::new(200.0, 50.0), opt).map(|h| h.leaf), Some(art_id), "a click on the outline hits it");
}

/// #2345: a marquee touches a clip group only where its art shows. Over the clipped-away
/// half alone it selects nothing, and around a rectangle drawn beside the group's mask it
/// takes that rectangle alone; reaching into the mask takes the group. The same holds for
/// Group Selection's leaves. In isolation mode (#3748) the isolated group's own mask does not
/// limit the marquee, as it does not limit clicks: with the group or the art isolated, the
/// marquee takes the hidden art.
#[test]
fn a_marquee_leaves_a_clip_group_by_its_clipped_away_art() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mask, art) = half_clipped(&mut d);
    let (g, art_id, beside) = (d.alloc_id(), art.id, d.alloc_id());
    let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    d.insert(Some(l), 1, Node::path(beside, shapes::rectangle(Rect::new(150.0, 80.0, 190.0, 130.0)), Appearance::default_art())).unwrap();
    // This marquee crosses only the hidden art's top and right edges.
    let hidden = Rect::new(150.0, -10.0, 210.0, 50.0);
    assert!(marquee(&d, hidden, None, false).is_empty());
    assert!(marquee(&d, hidden, None, true).is_empty());
    assert_eq!(marquee(&d, hidden, Some(g), false), vec![art_id]);
    assert_eq!(marquee(&d, hidden, Some(g), true), vec![art_id]);
    assert_eq!(marquee(&d, hidden, Some(art_id), false), vec![art_id]);
    // This marquee surrounds the rectangle beside and crosses the hidden art's bottom edge.
    assert_eq!(marquee(&d, Rect::new(140.0, 70.0, 195.0, 140.0), None, false), vec![beside]);
    // This marquee crosses the shown half's top edge and goes on into the hidden half.
    let shown = Rect::new(50.0, -10.0, 160.0, 10.0);
    assert_eq!(marquee(&d, shown, None, false), vec![g]);
    assert!(marquee(&d, shown, None, true).contains(&art_id));
    assert_eq!(marquee(&d, shown, Some(g), false).len(), 2, "the mask and the art");
}

/// #2345: in the corner of a diamond mask's box, outside the diamond, a marquee over the
/// clipped art's corner leaves the clip group. An open mask clips to its area closed by a
/// straight line, and a marquee across that line takes the art it reaches inside.
#[test]
fn a_marquee_must_meet_the_clipping_path_itself() {
    // A clip group of a mask through `pts` (closed or open) over the art `art`.
    let clipped = |pts: &[(f64, f64)], closed: bool, art: Rect| {
        let mut d = Document::new(200.0, 200.0);
        let l = d.layers[0].id;
        let mut mask = craft_geom::BezPath::new();
        mask.move_to(pts[0]);
        for &p in &pts[1..] {
            mask.line_to(p);
        }
        if closed {
            mask.close_path();
        }
        let mask = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&mask), Appearance::default());
        let art = Node::path(d.alloc_id(), shapes::rectangle(art), Appearance::default_art());
        let g = d.alloc_id();
        let mut clip = Node::group(g, vec![Arc::new(mask), Arc::new(art)]);
        clip.set_clips(true);
        d.insert(Some(l), 0, clip).unwrap();
        (d, g)
    };
    let (d, g) = clipped(&[(50.0, 0.0), (100.0, 50.0), (50.0, 100.0), (0.0, 50.0)], true, Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(marquee(&d, Rect::new(-10.0, -10.0, 10.0, 10.0), None, false).is_empty());
    assert_eq!(marquee(&d, Rect::new(-10.0, 40.0, 10.0, 60.0), None, false), vec![g], "over the diamond's left point");
    // The mask is the triangle above the line from (0, 0) to (100, 100), and the art lies inside it.
    let (d, g) = clipped(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)], false, Rect::new(55.0, 40.0, 70.0, 50.0));
    assert_eq!(marquee(&d, Rect::new(40.0, 45.0, 60.0, 70.0), None, false), vec![g]);
}

/// #2345: the objects of a layer or sublayer with a clipping mask are touched only where the
/// mask shows them, as in a clip group.
#[test]
fn a_marquee_leaves_art_a_layer_clips_away() {
    for sublayer in [false, true] {
        let mut d = Document::new(300.0, 200.0);
        let l = d.layers[0].id;
        let beside = d.alloc_id();
        d.insert(Some(l), 0, Node::path(beside, shapes::rectangle(Rect::new(150.0, 80.0, 190.0, 130.0)), Appearance::default_art())).unwrap();
        let masked = d.alloc_id();
        let mut layer = Node::layer(masked, "Masked", crate::LayerColor::Preset(2));
        layer.set_clips(true);
        d.insert(sublayer.then_some(l), 9, layer).unwrap();
        let (mask, art) = half_clipped(&mut d);
        let (mask_id, art_id) = (mask.id, art.id);
        d.insert(Some(masked), 0, mask).unwrap();
        d.insert(Some(masked), 1, art).unwrap();
        assert!(marquee(&d, Rect::new(150.0, -10.0, 210.0, 50.0), None, false).is_empty(), "sublayer: {sublayer}");
        assert_eq!(marquee(&d, Rect::new(140.0, 70.0, 195.0, 140.0), None, false), vec![beside], "sublayer: {sublayer}");
        assert_eq!(marquee(&d, Rect::new(50.0, -10.0, 160.0, 10.0), None, false), vec![mask_id, art_id], "sublayer: {sublayer}");
    }
}

/// A marquee touches a Shaper Group only by the art it shows, as clicks do ([`may_hit`]): over
/// the original shape of a face the group erased it selects nothing, with Group Selection's
/// leaves too, and over a face it shows it takes the group. With the original shapes isolated
/// (Construction mode) it takes the original shape it reaches.
#[test]
fn a_marquee_leaves_a_shaper_group_by_its_original_shapes() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    // Two original squares, 0..100 and 50..150; the group shows only the first one's face.
    let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0));
    let a = Node::path(d.alloc_id(), square(0.0), Appearance::default_art());
    let b = Node::path(d.alloc_id(), square(50.0), Appearance::default_art());
    let b_id = b.id;
    let mut sources = Node::group(d.alloc_id(), vec![Arc::new(a), Arc::new(b)]);
    sources.name = Some(crate::shaper::SOURCES.into());
    sources.opacity = 0.0;
    let sources_id = sources.id;
    let mut face = Node::path(d.alloc_id(), square(0.0), Appearance::default_art());
    face.name = Some(format!("{}0", crate::shaper::FILL_PREFIX));
    let face_id = face.id;
    let g = d.alloc_id();
    let mut group = Node::group(g, vec![Arc::new(sources), Arc::new(face)]);
    group.extras_mut().shaper = Some(Box::default());
    d.insert(Some(l), 0, group).unwrap();
    // This marquee crosses only the right edge of the second square, whose face is erased.
    let erased = Rect::new(140.0, 40.0, 160.0, 60.0);
    assert!(hit_test(&d, Point::new(150.0, 50.0), HitOptions::default()).is_none(), "a click there misses");
    assert!(marquee(&d, erased, None, false).is_empty());
    assert!(marquee(&d, erased, None, true).is_empty());
    assert!(marquee(&d, erased, Some(g), false).is_empty());
    // This marquee crosses the shown face's left edge.
    let shown = Rect::new(-10.0, 40.0, 10.0, 60.0);
    assert_eq!(marquee(&d, shown, None, false), vec![g]);
    assert_eq!(marquee(&d, shown, None, true), vec![face_id]);
    assert_eq!(marquee(&d, shown, Some(g), false), vec![face_id]);
    // Construction mode: the original shapes are the objects.
    assert_eq!(marquee(&d, erased, Some(sources_id), false), vec![b_id]);
}

/// A marquee touches an Intertwine group by its members, as it touches a plain group (#1103) and
/// as clicks do: in the gap between two members, or inside one member's fill, it selects nothing.
/// Across a member's edge it selects the group, and with the leaves that Direct and Group
/// Selection take, or in isolation mode, it selects the member.
#[test]
fn a_marquee_meets_an_intertwine_group_by_its_members() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    // Two squares, 0..100 and 150..250, with a gap between them inside the group's box.
    let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0));
    let mut a = Node::path(d.alloc_id(), square(0.0), Appearance::default_art());
    a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(50.0, 0.0, 100.0, 100.0))));
    let b = Node::path(d.alloc_id(), square(150.0), Appearance::default_art());
    let (a_id, g) = (a.id, d.alloc_id());
    d.insert(Some(l), 0, Node::new(g, NodeKind::Intertwine { children: vec![Arc::new(a), Arc::new(b)] })).unwrap();
    let gap = Rect::new(110.0, 40.0, 140.0, 60.0);
    assert!(hit_test(&d, gap.center(), HitOptions::default()).is_none(), "a click in the gap misses");
    assert!(marquee(&d, gap, None, false).is_empty());
    assert!(marquee(&d, gap, None, true).is_empty());
    assert!(marquee(&d, gap, Some(g), false).is_empty());
    assert!(marquee(&d, Rect::new(20.0, 20.0, 40.0, 40.0), None, false).is_empty(), "inside a member's fill");
    // This marquee crosses the first square's left edge.
    let edge = Rect::new(-10.0, 40.0, 10.0, 60.0);
    assert_eq!(marquee(&d, edge, None, false), vec![g]);
    assert_eq!(marquee(&d, edge, None, true), vec![a_id]);
    assert_eq!(marquee(&d, edge, Some(g), false), vec![a_id]);
}

/// A marquee touches a repeat by the copies it draws, as clicks do: between two copies of a
/// grid repeat it selects nothing, and across a copy's edge it takes the repeat.
#[test]
fn a_marquee_meets_a_repeat_by_its_copies() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let source = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    // Copies at 0..20, 40..60 and 80..100.
    let kind = crate::pattern::RepeatKind::Grid {
        h_spacing: 20.0,
        v_spacing: 20.0,
        rows: 1,
        cols: 3,
        grid_type: crate::pattern::TileType::Grid,
        flip_rows: false,
        flip_cols: false,
    };
    let r = d.alloc_id();
    d.insert(Some(l), 0, Node::new(r, NodeKind::Repeat(crate::pattern::RepeatSpec { kind, source: vec![Arc::new(source)] }))).unwrap();
    let gap = Rect::new(25.0, 5.0, 35.0, 15.0);
    assert!(hit_test(&d, gap.center(), HitOptions::default()).is_none(), "a click between copies misses");
    assert!(marquee(&d, gap, None, false).is_empty());
    assert!(marquee(&d, gap, None, true).is_empty());
    assert_eq!(marquee(&d, Rect::new(35.0, 5.0, 45.0, 15.0), None, false), vec![r], "across the second copy's left edge");
    assert_eq!(marquee(&d, Rect::new(35.0, 5.0, 45.0, 15.0), None, true), vec![r]);
}

/// A blend and an envelope are clicked anywhere in their box, and a marquee touches them there
/// too: inside the box, away from every key object's and the content's outline, it takes them.
#[test]
fn a_marquee_meets_blends_and_envelopes_by_their_box() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let square = |id, x: f64, y: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0)), Appearance::default_art()));
    let blend = d.alloc_id();
    let keys = vec![square(d.alloc_id(), 0.0, 0.0), square(d.alloc_id(), 100.0, 0.0)];
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Default::default() })).unwrap();
    let envelope = d.alloc_id();
    let content = vec![Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 150.0, 100.0, 250.0)), Appearance::default_art()))];
    let e = Node::new(
        envelope,
        NodeKind::Envelope {
            content,
            kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".to_string(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 100.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        },
    );
    d.insert(Some(l), 1, e).unwrap();
    for (r, id) in [(Rect::new(50.0, 5.0, 60.0, 15.0), blend), (Rect::new(40.0, 190.0, 60.0, 210.0), envelope)] {
        assert_eq!(hit_test(&d, r.center(), HitOptions::default()).map(|h| h.leaf), Some(id));
        assert_eq!(marquee(&d, r, None, false), vec![id]);
        assert_eq!(marquee(&d, r, None, true), vec![id]);
    }
}

/// A blend and a repeat of objects that a geometry effect moves are clicked where their keys, steps
/// and copies are drawn, past their own box. The pointer moving over them evaluates their art and
/// measures its box once.
#[test]
fn blends_and_repeats_are_hit_where_effects_draw_their_objects() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    // Each draws 100 pt to the right of its own place.
    let shifted = |id, y: f64| {
        let mut n = Node::path(id, shapes::rectangle(Rect::new(0.0, y, 20.0, y + 20.0)), Appearance::default_art());
        n.appearance.effects.push(effect("test.shift"));
        Arc::new(n)
    };
    let (blend, first, last) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(1), ..Default::default() };
    let keys = vec![shifted(first, 0.0), shifted(last, 80.0)];
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
    let (repeat, source) = (d.alloc_id(), d.alloc_id());
    // Copies at 0..20 and 40..60.
    let kind = crate::pattern::RepeatKind::Grid {
        h_spacing: 20.0,
        v_spacing: 20.0,
        rows: 1,
        cols: 2,
        grid_type: crate::pattern::TileType::Grid,
        flip_rows: false,
        flip_cols: false,
    };
    d.insert(Some(l), 1, Node::new(repeat, NodeKind::Repeat(crate::pattern::RepeatSpec { kind, source: vec![shifted(source, 200.0)] }))).unwrap();
    let hit = |x, y| hit_at(&d, x, y, HitOptions::default());
    for (what, y, id) in [("the first key", 10.0, first), ("the step", 50.0, blend), ("the last key", 90.0, last)] {
        assert_eq!(hit(110.0, y), Some((id, HitKind::Fill)), "{what}");
    }
    assert_eq!(hit(110.0, 30.0), None, "between the first key and the step");
    assert_eq!(hit(150.0, 210.0), Some((repeat, HitKind::Fill)), "the second copy");
    assert_eq!(hit(170.0, 210.0), None, "past the copies");
    let evaluated = || LIVE_EVALUATED.with(std::cell::Cell::get);
    let before = evaluated();
    for y in 0..10 {
        assert_eq!(hit(250.0, 30.0 * f64::from(y)), None, "beside them");
    }
    assert_eq!(evaluated(), before, "their boxes are kept");
}

/// Path Only and Outline select evaluated blend/envelope art, not their broad bounds.
#[test]
fn path_only_and_outline_hit_blend_art_instead_of_its_bounds() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let square = |id, x: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(x, 20.0, x + 20.0, 40.0)), Appearance::default_art()));
    let blend = d.alloc_id();
    let keys = vec![square(d.alloc_id(), 0.0), square(d.alloc_id(), 100.0)];
    let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(1), ..Default::default() };
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();

    let between_steps = Point::new(25.0, 30.0);
    let on_step_fill = Point::new(60.0, 30.0);
    let on_step_outline = Point::new(60.0, 20.5);
    let painted = HitOptions { painted_live_art_only: true, ..Default::default() };
    let evaluated = LIVE_EVALUATED.with(std::cell::Cell::get);
    assert_eq!(hit_test(&d, between_steps, painted), None);
    for _ in 0..3 {
        assert_eq!(hit_test(&d, on_step_fill, painted).map(|hit| hit.leaf), Some(blend));
    }
    assert_eq!(LIVE_EVALUATED.with(std::cell::Cell::get), evaluated + 1);
    assert_eq!(hit_test(&d, between_steps, HitOptions::default()).map(|h| h.leaf), Some(blend), "default retains bounding-box selection");
    for options in [HitOptions { path_only: true, ..Default::default() }, HitOptions { outline: true, ..Default::default() }] {
        assert_eq!(hit_test(&d, between_steps, options), None, "no evaluated step at this point");
    }
    assert_eq!(
        hit_test(&d, on_step_fill, HitOptions { path_only: true, ..Default::default() }),
        None,
        "Path Only does not select a step by its fill"
    );
    assert_eq!(
        hit_test(&d, on_step_outline, HitOptions { path_only: true, ..Default::default() }).map(|h| h.leaf),
        Some(blend),
        "Path Only hits the step path, not its fill"
    );
    assert_eq!(hit_test(&d, on_step_outline, HitOptions { outline: true, ..Default::default() }).map(|h| h.leaf), Some(blend));

    let envelope = d.alloc_id();
    let outline_art = Arc::new(Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(150.0, 20.0, 250.0, 40.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
    ));
    d.insert(
        Some(l),
        0,
        Node::new(
            envelope,
            NodeKind::Envelope {
                content: vec![outline_art],
                kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".to_string(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 100.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(craft_geom::Affine::IDENTITY),
            },
        ),
    )
    .unwrap();
    let envelope_interior = Point::new(200.0, 30.0);
    assert_eq!(hit_test(&d, envelope_interior, painted), None);
    assert_eq!(hit_test(&d, envelope_interior, HitOptions { unfilled_interiors: true, ..painted }), None, "nor by its unfilled interior");
    assert_eq!(hit_test(&d, Point::new(150.5, 30.0), painted).map(|hit| hit.leaf), Some(envelope));
    assert_eq!(hit_test(&d, envelope_interior, HitOptions::default()).map(|h| h.leaf), Some(envelope));
    assert_eq!(hit_test(&d, envelope_interior, HitOptions { path_only: true, ..Default::default() }), None);
    assert_eq!(hit_test(&d, Point::new(150.5, 30.0), HitOptions { outline: true, ..Default::default() }).map(|h| h.leaf), Some(envelope));
}

/// Inside an isolated blend, a click, the list of overlapping objects and the list of locked objects
/// all find a symbol key by its artwork with `painted_live_art_only`, and not in the gap in its art.
#[test]
fn an_isolated_blends_keys_hit_by_artwork_in_every_walk() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let bar = |x: f64| Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 40.0)), Appearance::default_art()));
    d.symbols.push(crate::Symbol { name: "Bars".into(), art: Arc::new(Node::group(NodeId(0), vec![bar(0.0), bar(50.0)])), dynamic: false });
    let (blend, first, second) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let key = |id, x| Arc::new(Node::new(id, NodeKind::SymbolInstance { symbol: "Bars".into(), xf: craft_geom::Affine::translate((x, 0.0)) }));
    let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(1), ..Default::default() };
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: vec![key(first, 0.0), key(second, 200.0)], spec: Box::new(spec) })).unwrap();
    let (gap, on_bar) = (Point::new(30.0, 20.0), Point::new(5.0, 20.0));
    let bounds = HitOptions { scope: Some(blend), ..Default::default() };
    let by_art = HitOptions { painted_live_art_only: true, ..bounds };
    let click = |d: &Document, p, opt| hit_test(d, p, opt).map(|hit| hit.leaf);
    let listed = |d: &Document, p, opt| leaves_at(d, p, opt).iter().map(|hit| hit.leaf).collect::<Vec<_>>();
    assert_eq!((click(&d, gap, bounds), listed(&d, gap, bounds)), (Some(first), vec![first]));
    assert_eq!((click(&d, gap, by_art), listed(&d, gap, by_art)), (None, vec![]));
    assert_eq!((click(&d, on_bar, by_art), listed(&d, on_bar, by_art)), (Some(first), vec![first]));
    d.node_mut(first).unwrap().locked = true;
    assert_eq!(locked_objects_at(&d, gap, bounds), [first]);
    assert!(locked_objects_at(&d, gap, by_art).is_empty());
    assert_eq!(locked_objects_at(&d, on_bar, by_art), [first]);
}

/// The leading key `id` of a blend, off to the upper left, and the options of the blend: its spine
/// leaves that key to the right and then runs down through (10, 30) to (10, 230), where its two
/// other keys sit, each turned a quarter turn by Align to Path.
fn lead_and_turning_spec(id: NodeId) -> (Arc<Node>, crate::live::BlendSpec) {
    let lead = Node::path(id, shapes::rectangle(Rect::new(-220.0, -155.0, -180.0, -145.0)), Appearance::default_art());
    let points = [Point::new(-200.0, -150.0), Point::new(10.0, -150.0), Point::new(10.0, 30.0), Point::new(10.0, 230.0)];
    let spec = crate::live::BlendSpec {
        spacing: crate::live::BlendSpacing::Steps(1),
        spine: Some(craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false))),
        key_anchors: vec![0, 2, 3],
        orientation: crate::live::BlendOrientation::AlignToPath,
        ..Default::default()
    };
    (Arc::new(lead), spec)
}

/// A blend on a replaced spine draws its keys moved onto the spine. Clicks pick a key where it is
/// drawn, as the key itself (Direct and Group Selection), and not at its stored place, where
/// nothing is drawn.
#[test]
fn keys_on_a_replaced_spine_are_hit_where_they_are_drawn() {
    // Bars 40 pt wide and 10 pt tall, centered on the ends of the last, vertical stretch of a spine.
    let bar = |id, y: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(-10.0, y - 5.0, 30.0, y + 5.0)), Appearance::default_art()));
    // After the leading key, the first bar is in a group and the last in a compound path.
    let (blend, first, last, key, member) = (NodeId(1010), NodeId(1011), NodeId(1012), NodeId(1013), NodeId(1014));
    let compound = Arc::new(Node::new(last, NodeKind::Compound { children: vec![bar(member, 230.0)], rule: Default::default() }));
    let (lead, spec) = lead_and_turning_spec(NodeId(1015));
    let children = vec![lead, Arc::new(Node::group(key, vec![bar(first, 30.0)])), compound];
    let node = Node::new(blend, NodeKind::Blend { children, spec: Box::new(spec) });
    // Align to Path turns the first bar a quarter turn about its center: from (-10, 25)-(30, 35)
    // to (5, 10)-(15, 50). It is drawn after the leading key and a step.
    let drawn = crate::live::expand_live(&node).get(2).and_then(Node::geometric_bounds).expect("the first bar is drawn");
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    assert!(near(drawn.x0, 5.0) && near(drawn.y0, 10.0) && near(drawn.x1, 15.0) && near(drawn.y1, 50.0), "{drawn:?}");
    let (stored_edge, drawn_edge) = (Point::new(30.0, 30.0), Point::new(10.0, 10.0));
    let (stored_inside, drawn_inside) = (Point::new(25.0, 30.0), Point::new(10.0, 15.0));

    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, node.clone()).unwrap();
    for opt in [HitOptions { path_only: true, ..Default::default() }, HitOptions { outline: true, ..Default::default() }] {
        let hit = hit_test(&d, drawn_edge, opt).map(|h| (h.leaf, h.ancestry.contains(&blend) && h.ancestry.contains(&key)));
        assert_eq!(hit, Some((first, true)), "the key's own art, inside the blend");
        assert_eq!(hit_test(&d, stored_edge, opt), None, "nothing is drawn at the key's stored outline");
        assert_eq!(objects_at(&d, drawn_edge, opt, None), vec![blend]);
        assert!(objects_at(&d, stored_edge, opt, None).is_empty());
        assert_eq!(leaves_at(&d, drawn_edge, opt).first().map(|h| h.leaf), Some(first));
        assert!(leaves_at(&d, stored_edge, opt).is_empty());
        // In isolation mode, inside the blend, inside the key, or with the bar alone isolated.
        for scope in [blend, key, first] {
            let opt = HitOptions { scope: Some(scope), ..opt };
            assert_eq!(hit_test(&d, drawn_edge, opt).map(|h| h.leaf), Some(first), "isolating {scope:?}");
            assert_eq!(hit_test(&d, stored_edge, opt), None, "isolating {scope:?}");
            assert_eq!(leaves_at(&d, drawn_edge, opt).first().map(|h| h.leaf), Some(first), "isolating {scope:?}");
            assert!(leaves_at(&d, stored_edge, opt).is_empty(), "isolating {scope:?}");
        }
    }
    // The last key's compound path picks its member where it is drawn, turned to (5, 210)-(15, 250),
    // and not on its stored right edge.
    let tol = HitOptions::default().tol;
    assert_eq!(compound_part_hit(&d, last, Point::new(10.0, 210.0), tol), Some(member));
    assert_eq!(compound_part_hit(&d, last, Point::new(30.0, 230.0), tol), None);
    let opt = HitOptions::default();
    assert_eq!(hit_test(&d, drawn_inside, opt).map(|h| h.leaf), Some(first));
    assert_ne!(hit_test(&d, stored_inside, opt).map(|h| h.leaf), Some(first));
    // Locked, the key is listed where it is drawn, not at its stored place, also in isolation.
    if let Some(key) = d.node_mut(first) {
        key.locked = true;
    }
    for scope in [None, Some(blend), Some(key), Some(first)] {
        let opt = HitOptions { scope, ..opt };
        assert_eq!(locked_objects_at(&d, drawn_inside, opt), vec![first], "isolating {scope:?}");
        assert!(locked_objects_at(&d, stored_inside, opt).is_empty(), "isolating {scope:?}");
    }

    // In a clip group whose mask covers the first key's stored place and not where it is drawn
    // above and below that, the selected key is hidden by the mask where it is drawn.
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let mut mask = Node::path(NodeId(1020), shapes::rectangle(Rect::new(-5.0, 20.0, 40.0, 40.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut mask.kind {
        *clipping = true;
    }
    d.insert(Some(l), 0, Node::new(NodeId(1021), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(node)], clip: true })).unwrap();
    assert_eq!(selected_hidden_at(&d, drawn_inside, opt, &[first]), Some(first));
    assert_eq!(selected_hidden_at(&d, Point::new(25.0, 45.0), opt, &[first]), None, "beside the key as it is drawn");
    // The key's stored left edge, outside the mask, where nothing is drawn.
    let path_only = HitOptions { path_only: true, ..Default::default() };
    for selected in [first, key, blend] {
        assert_eq!(selected_hidden_at(&d, Point::new(-10.0, 30.0), path_only, &[selected]), None);
        assert_eq!(selected_hidden_at(&d, drawn_edge, path_only, &[selected]), Some(selected));
    }
}

/// A clip group that is a key of a blend hides its selected art where the blend draws its clipping
/// path, not at that path's stored place.
#[test]
fn a_clip_group_key_hides_art_where_its_clipping_path_is_drawn() {
    let bar =
        |id, x0: f64, x1: f64, y: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, y - 5.0, x1, y + 5.0)), Appearance::default_art());
    let art = NodeId(1012);
    let mut mask = bar(1011, 10.0, 30.0, 30.0);
    mask.set_clipping_path(true);
    let (lead, spec) = lead_and_turning_spec(NodeId(1015));
    // The clipping path below the art it clips, and above it.
    for order in [[mask.clone(), bar(1012, -10.0, 30.0, 30.0)], [bar(1012, -10.0, 30.0, 30.0), mask]] {
        let mut key = Node::group(NodeId(1013), order.map(Arc::new).into());
        key.set_clips(true);
        let children = vec![lead.clone(), Arc::new(key), Arc::new(bar(1014, -10.0, 30.0, 230.0))];
        let mut d = Document::new(300.0, 300.0);
        d.insert(d.default_layer(), 0, Node::new(NodeId(1010), NodeKind::Blend { children, spec: Box::new(spec.clone()) })).unwrap();
        let drawn = drawn_transform(&d, art);
        let (shown, hidden) = (drawn * Point::new(28.0, 30.0), drawn * Point::new(0.0, 30.0));
        assert!(!(25.0..35.0).contains(&shown.y), "beyond the clipping path's stored place: {shown:?}");
        assert_eq!(selected_hidden_at(&d, shown, HitOptions::default(), &[art]), None);
        assert_eq!(selected_hidden_at(&d, hidden, HitOptions::default(), &[art]), Some(art));
    }
}

/// The objects of a blend as the canvas shows them: a turned key, what a key holds, and the whole
/// blend with its keys turned. Objects no blend moves come as they are stored.
#[test]
fn objects_of_a_blend_are_given_where_they_are_drawn() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let bar = |id, y: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(-10.0, y - 5.0, 30.0, y + 5.0)), Appearance::default_art()));
    let (lead, spec) = lead_and_turning_spec(d.alloc_id());
    let (blend, key, inside, last, plain, lead_id) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id(), lead.id);
    let keys = vec![lead, Arc::new(Node::group(key, vec![bar(inside, 30.0)])), bar(last, 230.0)];
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
    d.insert(Some(l), 0, (*bar(plain, 100.0)).clone()).unwrap();
    let is_at = |n: &Node, r: Rect| {
        let b = n.geometric_bounds().unwrap();
        assert!([b.x0 - r.x0, b.y0 - r.y0, b.x1 - r.x1, b.y1 - r.y1].iter().all(|off| off.abs() < 1e-6), "{b:?}, not {r:?}");
    };
    let first = Rect::new(5.0, 10.0, 15.0, 50.0);
    is_at(&drawn_object(&d, key).unwrap(), first);
    is_at(&drawn_object(&d, inside).unwrap(), first);
    is_at(&drawn_object(&d, last).unwrap(), Rect::new(5.0, 210.0, 15.0, 250.0));
    let whole = drawn_object(&d, blend).unwrap();
    is_at(&whole.children().unwrap()[1], first);
    for id in [plain, lead_id, l] {
        assert_eq!(drawn_object(&d, id).unwrap().id, id);
    }
    assert!(matches!(drawn_object(&d, plain), Some(std::borrow::Cow::Borrowed(_))), "no copy of an object no blend moves");
    assert!(drawn_object(&d, NodeId(9999)).is_none());
    assert!(HeldKeys::of(&d, [plain, lead_id, blend]).is_empty(), "only turned keys are held");
    assert!(!HeldKeys::of(&d, [inside]).is_empty());
}

/// Whether a blend draws objects away from their stored places is worked out once for each container that
/// holds them. The objects of a turned key are found with their placement, in any company.
#[test]
fn objects_are_placed_by_reading_each_container_once() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let bar = |id, y: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(-10.0, y - 5.0, 30.0, y + 5.0)), Appearance::default_art()));
    let mut plain: Vec<NodeId> = (0..20).map(|_| d.alloc_id()).collect();
    for id in &plain[..10] {
        d.insert(Some(l), usize::MAX, (*bar(*id, 100.0)).clone()).unwrap();
    }
    let group = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::group(group, plain[10..].iter().map(|id| bar(*id, 150.0)).collect())).unwrap();
    plain.extend([group, l, NodeId(9999)]);
    let containers_read = |ids: &[NodeId]| {
        drawn::PLACING_READS.set(0);
        (held_by_placing_blends(&d, ids.iter().copied()), drawn::PLACING_READS.get())
    };
    assert_eq!(containers_read(&plain), (vec![], 2), "the layer and the group");
    assert!(HeldKeys::of(&d, plain.iter().copied()).is_empty());
    assert_eq!(drawn_transforms(&d, plain.iter().copied()), vec![]);

    let (lead, spec) = lead_and_turning_spec(d.alloc_id());
    let (blend, key, inside) = (d.alloc_id(), d.alloc_id(), [d.alloc_id(), d.alloc_id()]);
    let keys = vec![lead, Arc::new(Node::group(key, vec![bar(inside[0], 30.0), bar(inside[1], 40.0)])), bar(d.alloc_id(), 230.0)];
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
    let mixed = plain.iter().copied().chain([blend, key]).chain(inside);
    assert_eq!(held_by_placing_blends(&d, mixed), [key, inside[0], inside[1]], "the layer holds the blend itself");
    let mut moved = drawn_transforms(&d, plain.iter().copied().chain([blend, key]).chain(inside));
    moved.sort_by_key(|(id, _)| *id);
    assert_eq!(moved, [key, inside[0], inside[1]].map(|id| (id, drawn_transform(&d, id))));
    for id in [key, inside[0], inside[1]] {
        assert!(!HeldKeys::of(&d, plain.iter().copied().chain([id])).is_empty(), "{id:?}");
    }
}

/// [`walk_drawn`] visits every object where [`drawn_object`] and [`drawn_transform`] put it, also in
/// a blend inside another blend's turned key and in one an envelope holds, and from an isolated
/// object inside a key.
#[test]
fn a_walk_gives_objects_where_they_are_drawn() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let bar = |id, y: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(-10.0, y - 5.0, 30.0, y + 5.0)), Appearance::default_art()));
    let (key, bars) = (d.alloc_id(), [d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id()]);
    let (lead, spec) = lead_and_turning_spec(d.alloc_id());
    let nested_keys = vec![lead, bar(bars[0], 30.0), bar(bars[1], 230.0)];
    let nested = Arc::new(Node::new(d.alloc_id(), NodeKind::Blend { children: nested_keys, spec: Box::new(spec) }));
    let (lead, spec) = lead_and_turning_spec(d.alloc_id());
    let keys = vec![lead, Arc::new(Node::group(key, vec![nested, bar(bars[2], 30.0)])), bar(bars[3], 230.0)];
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
    for envelope in [false, true] {
        let (mut d, mut art) = (d.clone(), blend.clone());
        if envelope {
            let kind = crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            art = Node::new(
                d.alloc_id(),
                NodeKind::Envelope {
                    content: vec![Arc::new(art)],
                    kind: Box::new(kind),
                    fidelity: 100.0,
                    editing: false,
                    options: Default::default(),
                    frame: Box::new(craft_geom::Affine::IDENTITY),
                },
            );
        }
        d.insert(Some(l), 0, art).unwrap();
        for (scope, expected) in [(None, &bars[..]), (Some(key), &bars[..3]), (Some(bars[1]), &bars[1..2]), (Some(NodeId(9999)), &bars[..0])] {
            let (mut seen, mut ends) = (vec![], vec![]);
            let every = |_: &Node| true;
            walk_drawn(&d, scope, every, |n, drawn, m| {
                assert_eq!(n.id, drawn.id);
                assert_eq!(m, drawn_transform(&d, n.id), "{:?}", n.id);
                seen.push(n.id);
                if n.children().is_none() {
                    assert!(*drawn == *drawn_object(&d, n.id).unwrap(), "{:?} from {scope:?}", n.id);
                    ends.push(n.id);
                }
            });
            ends.retain(|id| bars.contains(id));
            assert_eq!(ends, expected);
            assert_eq!(seen.first().copied(), scope.map_or(Some(l), |id| d.node(id).map(|n| n.id)));
        }
        for id in bars {
            assert_ne!(drawn_transform(&d, id), craft_geom::Affine::IDENTITY, "{id:?}");
        }
    }
}

/// [`walk_drawn`] places a blend with turned keys only when it holds an object the caller reads.
#[test]
fn a_walk_places_only_the_blends_that_hold_what_it_reads() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let bar = |id, y: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(-10.0, y - 5.0, 30.0, y + 5.0)), Appearance::default_art()));
    let mut blends = vec![];
    for _ in 0..2 {
        let (lead, spec) = lead_and_turning_spec(d.alloc_id());
        let (blend, first, last) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let keys = vec![lead, bar(first, 30.0), bar(last, 230.0)];
        d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
        blends.push((blend, first));
    }
    let placed = || crate::blend::PLACED_EVALUATED.with(std::cell::Cell::get);
    let walked = |scope: Option<NodeId>, reads: NodeId| {
        let (before, mut seen) = (placed(), vec![]);
        walk_drawn(&d, scope, |n| n.id == reads, |n, _, _| seen.push(n.id));
        (placed() - before, seen)
    };
    let [(one, first), (two, _)] = blends[..] else { panic!("two blends") };
    assert_eq!(walked(None, one), (0, vec![one]));
    assert_eq!(walked(Some(first), two), (0, vec![]));
    assert_eq!(walked(None, first), (1, vec![first]));
}

/// The outline of a mesh's drawn art is hit from all of the tolerance away, at any angle and with no
/// tolerance at all, and the edge that its two pieces share is not, also where an effect has moved them
/// apart by less than a fifth of the tolerance.
#[test]
fn the_painted_edge_of_adjoining_pieces_is_hit_within_the_whole_tolerance() {
    let d = Document::new(100.0, 100.0);
    let symbols = d.kept_symbol_boxes();
    for (degrees, gap) in [(0.0_f64, 0.0), (22.5, 0.0), (22.5, 0.15)] {
        let turn = craft_geom::Affine::rotate(degrees.to_radians());
        let piece = |x0: f64, x1: f64| {
            let corners = [(x0, -10.0), (x1, -10.0), (x1, 10.0), (x0, 10.0)].map(|(x, y)| turn * Point::new(x, y));
            let filled = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(0), craft_geom::PathData::single(craft_geom::SubPath::polyline(&corners, true)), filled)
        };
        let art = [piece(-10.0, -gap / 2.0), piece(gap / 2.0, 10.0)];
        let at = |x: f64, y: f64, tol: f64| {
            on_painted_edge(&art, turn * Point::new(x, y), HitOptions { path_only: true, tol, ..Default::default() }, &symbols)
        };
        for (x, y) in [(9.03, 3.0), (-9.03, 3.0), (5.0, 9.03), (5.0, -9.03), (10.97, 3.0)] {
            assert!(at(x, y, 1.0), "within the tolerance at ({x}, {y}), turned {degrees}, gap {gap}");
        }
        for (x, y) in [(8.9, 3.0), (5.0, 8.9), (11.1, 3.0), (0.0, 3.0), (0.4, 3.0)] {
            assert!(!at(x, y, 1.0), "off the outline at ({x}, {y}), turned {degrees}, gap {gap}");
        }
        if degrees == 0.0 {
            assert!(at(-10.0, 3.0, 0.0), "no tolerance: on the outline");
            assert!(!at(0.0, 3.0, 0.0), "no tolerance: on the shared edge");
            assert!(!at(-9.9, 3.0, 0.0), "no tolerance: inside");
        }
    }
}

/// Where two pieces overlap, the notch where their edges cross is hit from all of the tolerance away,
/// also where each piece covers the nearest point of the other's edge: with straight and curved edges,
/// and among many edges beside each other. A narrow notch is hit where it is wider than a seam.
#[test]
fn the_painted_edge_of_overlapping_pieces_is_hit_where_their_edges_cross() {
    let d = Document::new(300.0, 300.0);
    let symbols = d.kept_symbol_boxes();
    let filled = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let turned = |degrees: f64, inset: f64| {
        let turn = craft_geom::Affine::rotate(degrees.to_radians());
        let corners = [(-100.0, -100.0), (-inset, -100.0), (-inset, 100.0), (-100.0, 100.0)].map(|(x, y)| turn * Point::new(x, y));
        Node::path(NodeId(0), craft_geom::PathData::single(craft_geom::SubPath::polyline(&corners, true)), filled())
    };
    let circle = |y: f64| Node::path(NodeId(0), shapes::ellipse(Rect::new(-10.0, y - 10.0, 10.0, y + 10.0)), filled());
    let hit = |art: &[Node], p: Point| on_painted_edge(art, p, HitOptions { path_only: true, tol: 1.0, ..Default::default() }, &symbols);
    let rectangles = || vec![turned(10.0, 0.0), turned(-10.0, 0.0)];
    let mut many = rectangles();
    many.extend((1..=100).map(|i| turned(10.0, f64::from(i) * 1e-3)));
    for (what, art, notch) in [("rectangles", rectangles(), 0.0), ("many edges", many, 0.0), ("circles", vec![circle(-6.0), circle(6.0)], 8.0)] {
        let at = |x: f64| hit(&art, Point::new(x, 0.0));
        assert!(at(notch - 0.97), "{what}: within the tolerance of the notch");
        assert!(at(notch + 0.5), "{what}: in the notch");
        assert!(!at(notch - 1.03), "{what}: farther inside than the tolerance");
    }
    let rotated = [turned(66.25, 0.0), turned(-43.75, 0.0)];
    let along = craft_geom::Vec2::from_angle(11.25_f64.to_radians());
    assert!(hit(&rotated, Point::ORIGIN - along * 0.97), "within the tolerance of the rotated notch");
    assert!(!hit(&rotated, Point::ORIGIN - along * 1.03), "farther inside than the tolerance of the rotated notch");

    let mut repeated = vec![circle(-6.0); 101];
    repeated.push(circle(6.0));
    assert!(hit(&repeated, Point::new(7.03, 0.0)), "within the tolerance of the notch among duplicate circles");

    // A notch of 40°, which opens at 22.5°.
    let narrow = [turned(92.5, 0.0), turned(-47.5, 0.0)];
    let along = craft_geom::Vec2::from_angle(22.5_f64.to_radians());
    assert!(hit(&narrow, Point::ORIGIN - along * 0.55), "a narrow notch");
    assert!(!hit(&narrow, Point::ORIGIN - along * 1.03), "farther inside than the tolerance of a narrow notch");
}

/// Where many pieces lie within the tolerance, the outline of the whole is hit and the edges between
/// them are not.
#[test]
fn the_painted_edge_of_many_small_pieces_is_the_outline_of_the_whole() {
    let d = Document::new(100.0, 100.0);
    let symbols = d.kept_symbol_boxes();
    let mut art = vec![];
    for i in 0..40 {
        for j in 0..40 {
            let (x, y) = (f64::from(i) * 0.0625, f64::from(j) * 0.0625);
            let filled = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            art.push(Node::path(NodeId(0), shapes::rectangle(Rect::new(x, y, x + 0.0625, y + 0.0625)), filled));
        }
    }
    let at = |x: f64, y: f64| on_painted_edge(&art, Point::new(x, y), HitOptions { path_only: true, tol: 1.0, ..Default::default() }, &symbols);
    for (x, y) in [(0.97, 1.25), (1.53, 1.25), (1.25, 0.97), (1.25, 1.53), (-0.97, 1.25)] {
        assert!(at(x, y), "within the tolerance at ({x}, {y})");
    }
    // The second and third are within the tolerance of the edge next to the outline.
    for (x, y) in [(1.25, 1.25), (1.04, 1.25), (1.25, 1.46), (-1.1, 1.25)] {
        assert!(!at(x, y), "off the outline at ({x}, {y})");
    }
}

/// Hit tests and transform lookups reuse the placement of turned keys until the blend changes.
#[test]
fn moving_over_a_blend_with_turned_keys_places_them_once_until_it_changes() {
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let bar = |id, y: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(-10.0, y - 5.0, 30.0, y + 5.0)), Appearance::default_art()));
    let (lead, spec) = lead_and_turning_spec(d.alloc_id());
    let (blend, first, last, member) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let compound = Arc::new(Node::new(last, NodeKind::Compound { children: vec![bar(member, 230.0)], rule: Default::default() }));
    let keys = vec![lead, bar(first, 30.0), compound];
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
    let placed = || crate::blend::PLACED_EVALUATED.with(std::cell::Cell::get);
    let opt = HitOptions { path_only: true, ..Default::default() };
    let before = placed();
    for y in [10.0, 30.0, 50.0] {
        assert_eq!(hit_test(&d, Point::new(5.0, y), opt).map(|h| h.leaf), Some(first));
    }
    assert_eq!(placed(), before + 1);
    for y in [210.0, 230.0, 250.0] {
        assert_ne!(drawn_transform(&d, last), craft_geom::Affine::IDENTITY);
        assert_eq!(compound_part_hit(&d, last, Point::new(10.0, y), opt.tol), Some(member));
    }
    assert_eq!(placed(), before + 1);
    if let Some(NodeKind::Blend { spec, .. }) = d.node_mut(blend).map(|n| &mut n.kind) {
        spec.spacing = crate::live::BlendSpacing::Steps(2);
    }
    assert_eq!(hit_test(&d, Point::new(5.0, 30.0), opt).map(|h| h.leaf), Some(first));
    assert_eq!(placed(), before + 2);
}

/// Outline clicks reach the art of a clip group inside an envelope, even past the clipping path.
#[test]
fn outline_clicks_reach_a_clip_group_inside_an_envelope() {
    let p = Point::new(0.5, 90.0);
    let outline = HitOptions { outline: true, ..SELECTING };
    let (mut d, group, _, _) = masked_square(false);
    let mut clip = d.node(group).unwrap().clone();
    clip.id = d.alloc_id();
    let envelope = Node::new(
        group,
        NodeKind::Envelope {
            content: vec![Arc::new(clip)],
            kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 100.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        },
    );
    *d.node_mut(group).unwrap() = envelope;
    // The old reach was measured from the mask, whose left edge is at x = 40.
    let old_reach = plain_reach(d.node(group).unwrap(), &d.symbol_boxes()).unwrap();
    assert!(!old_reach.inflate(outline.tol, outline.tol).contains(p));
    assert_eq!(hit_test(&d, p, SELECTING), None);
    assert_eq!(hit_test(&d, p, outline).map(|h| (h.leaf, h.kind)), Some((group, HitKind::Outline)));
}

/// A click just outside a blend's bounds, in the reach of its keys' strokes, tests only the steps
/// whose own reach holds the point, not every step of the evaluated blend.
#[test]
fn a_click_in_a_blends_stroke_band_tests_only_the_steps_that_reach_it() {
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    // 10 pt circles with 4 pt strokes, y 295 to 305, from x 10 to x 890: 200 steps about 4.3 pt apart.
    let stroked = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0);
    let circle = |id, x: f64| Arc::new(Node::path(id, shapes::ellipse(Rect::new(x, 295.0, x + 10.0, 305.0)), stroked.clone()));
    let blend = d.alloc_id();
    let keys = vec![circle(d.alloc_id(), 10.0), circle(d.alloc_id(), 880.0)];
    let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(200), ..Default::default() };
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
    let count = |p: Point| {
        LEAVES_TESTED.with(|c| c.set(0));
        let h = hit_test(&d, p, HitOptions::default()).map(|h| h.leaf);
        (h, LEAVES_TESTED.with(std::cell::Cell::get))
    };
    // On the steps' strokes halfway between the keys, 4 pt above the bounds: a few steps reach it.
    let (h, tested) = count(Point::new(450.0, 291.0));
    assert_eq!(h, Some(blend));
    assert!(tested < 20, "{tested} objects tested");
    // In the corner of the reach, outside every stroke: nothing hits.
    let (h, tested) = count(Point::new(6.0, 291.0));
    assert_eq!(h, None);
    assert!(tested < 20, "{tested} objects tested");
}

/// An intertwine group in a live object's evaluated art (a blend key a spine moves) hits by its
/// members.
#[test]
fn evaluated_art_hits_an_intertwine_group_by_its_members() {
    let d = Document::new(200.0, 200.0);
    let square = Arc::new(Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art()));
    let group = Node::new(NodeId(8), NodeKind::Intertwine { children: vec![square] });
    let symbols = d.symbol_boxes();
    assert_eq!(hit_any(&group, Point::new(10.0, 10.0), HitOptions::default(), &symbols), Some(HitKind::Fill));
    assert_eq!(hit_any(&group, Point::new(50.0, 50.0), HitOptions::default(), &symbols), None);
}

/// The pointer moving in a blend's stroke band evaluates the blend once, and again after the blend
/// or a symbol of the document changes.
#[test]
fn clicks_in_a_blends_stroke_band_evaluate_it_once_until_it_changes() {
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    let stroked = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0);
    let circle = |id, x: f64| Arc::new(Node::path(id, shapes::ellipse(Rect::new(x, 295.0, x + 10.0, 305.0)), stroked.clone()));
    let blend = d.alloc_id();
    let keys = vec![circle(d.alloc_id(), 10.0), circle(d.alloc_id(), 880.0)];
    let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(200), ..Default::default() };
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
    let evaluated = || LIVE_EVALUATED.with(std::cell::Cell::get);
    let before = evaluated();
    for x in [448.0, 450.0, 452.0] {
        assert_eq!(hit_test(&d, Point::new(x, 291.0), HitOptions::default()).map(|h| h.leaf), Some(blend));
    }
    assert_eq!(evaluated(), before + 1);
    // 100 steps 8.7 pt apart: a step still reaches (450, 291).
    if let Some(NodeKind::Blend { spec, .. }) = d.node_mut(blend).map(|n| &mut n.kind) {
        spec.spacing = crate::live::BlendSpacing::Steps(100);
    }
    assert_eq!(hit_test(&d, Point::new(450.0, 291.0), HitOptions::default()).map(|h| h.leaf), Some(blend));
    assert_eq!(evaluated(), before + 2);
    let art = circle(d.alloc_id(), 0.0);
    d.symbols.push(crate::Symbol { dynamic: false, name: "dot".into(), art });
    hit_test(&d, Point::new(450.0, 291.0), HitOptions::default());
    assert_eq!(evaluated(), before + 3);
    hit_test(&d, Point::new(450.0, 291.0), HitOptions::default());
    assert_eq!(evaluated(), before + 3);
}

/// Evaluated art larger than [`LIVE_KEPT_SIZE`] is not kept: each click in the blend's stroke band
/// evaluates it again.
#[test]
fn evaluated_art_past_the_kept_size_is_not_kept() {
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    let stroked = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0);
    // A 10 pt circle drawn with 2,000 anchors: 202 objects of 2,000 anchors each with 200 steps.
    let circle = |id, x: f64| {
        let points: Vec<Point> = (0..2000)
            .map(|i| {
                let a = f64::from(i) * std::f64::consts::TAU / 2000.0;
                Point::new(x + 5.0 + 5.0 * a.cos(), 300.0 + 5.0 * a.sin())
            })
            .collect();
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
        Arc::new(Node::path(id, path, stroked.clone()))
    };
    let blend = d.alloc_id();
    let keys = vec![circle(d.alloc_id(), 10.0), circle(d.alloc_id(), 880.0)];
    let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(200), ..Default::default() };
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
    let evaluated = || LIVE_EVALUATED.with(std::cell::Cell::get);
    let before = evaluated();
    for x in [448.0, 450.0] {
        assert_eq!(hit_test(&d, Point::new(x, 291.0), HitOptions::default()).map(|h| h.leaf), Some(blend));
    }
    assert_eq!(evaluated(), before + 2);
}

/// While the document's symbols hold a placed document, whose art changes when its file is read,
/// each click in a blend's stroke band evaluates the blend again.
#[test]
fn evaluated_art_is_not_kept_while_a_placed_document_may_show_in_it() {
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    let stroked = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0);
    let circle = |id, x: f64| Arc::new(Node::path(id, shapes::ellipse(Rect::new(x, 295.0, x + 10.0, 305.0)), stroked.clone()));
    let blend = d.alloc_id();
    let keys = vec![circle(d.alloc_id(), 10.0), circle(d.alloc_id(), 880.0)];
    let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(200), ..Default::default() };
    d.insert(Some(l), 0, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
    let placed = crate::PlacedDocument {
        link: crate::LinkInfo::new("/art/logo.vectorcraft"),
        key: "logo".into(),
        bounding: false,
        page_box: crate::PageBox::Crop,
        width: 80.0,
        height: 40.0,
        xf: craft_geom::Affine::IDENTITY,
        placement: Default::default(),
    };
    let art = Arc::new(Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed))));
    d.symbols.push(crate::Symbol { dynamic: false, name: "logo".into(), art });
    let evaluated = || LIVE_EVALUATED.with(std::cell::Cell::get);
    let before = evaluated();
    for x in [448.0, 450.0] {
        assert_eq!(hit_test(&d, Point::new(x, 291.0), HitOptions::default()).map(|h| h.leaf), Some(blend));
    }
    assert_eq!(evaluated(), before + 2);
}

/// For instances of the symbols whose names start with "Painted", a fill that paints the square
/// from (300, 0) to (320, 20); nothing for anything else.
fn painted_far_away(_: Option<&Document>, n: &Node) -> Vec<(BezPath, FillRule, AppearanceItem)> {
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } if symbol == "FillAndStrokeSymbol" => {
            let fill_rect = shapes::rectangle(Rect::new(300.0, 0.0, 320.0, 20.0)).to_bezpath();
            let stroke_rect = shapes::rectangle(Rect::new(360.0, 0.0, 380.0, 20.0)).to_bezpath();
            vec![
                (fill_rect, FillRule::NonZero, AppearanceItem::Fill(crate::FillLayer::new(Paint::solid(Color::BLACK)))),
                (stroke_rect, FillRule::NonZero, AppearanceItem::Stroke(crate::StrokeLayer::new(Paint::solid(Color::BLACK), 4.0))),
            ]
        }
        NodeKind::SymbolInstance { symbol, .. } if symbol.starts_with("Painted") => {
            let square = shapes::rectangle(Rect::new(300.0, 0.0, 320.0, 20.0)).to_bezpath();
            vec![(square, FillRule::NonZero, AppearanceItem::Fill(crate::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)))))]
        }
        NodeKind::Image(im) if im.key == "StrokeFrame" => {
            let frame = shapes::rectangle(Rect::new(-100.0, -100.0, 200.0, 200.0)).to_bezpath();
            vec![(frame, FillRule::NonZero, AppearanceItem::Stroke(crate::StrokeLayer::new(Paint::solid(Color::BLACK), 4.0)))]
        }
        NodeKind::Image(im) if im.key == "FillAndStrokeFrame" => {
            let fill_rect = shapes::rectangle(Rect::new(-20.0, -20.0, 120.0, 120.0)).to_bezpath();
            let stroke_rect = shapes::rectangle(Rect::new(-40.0, -40.0, 140.0, 140.0)).to_bezpath();
            let fill = n.appearance.fill().cloned().unwrap_or_else(|| crate::FillLayer::new(Paint::solid(Color::BLACK)));
            vec![
                (fill_rect, FillRule::NonZero, AppearanceItem::Fill(fill)),
                (stroke_rect, FillRule::NonZero, AppearanceItem::Stroke(crate::StrokeLayer::new(Paint::solid(Color::BLACK), 4.0))),
            ]
        }
        _ => vec![],
    }
}

/// Clicks and hovers measure the shapes a symbol instance's fill and stroke effects paint once,
/// and again only after the instance or the symbols change.
#[test]
fn clicks_measure_a_symbol_instances_painted_shapes_once_until_it_changes() {
    set_image_paint(painted_far_away);
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    d.symbols.push(crate::Symbol { dynamic: false, name: "Painted".into(), art: Arc::new(art) });
    let inst = d.alloc_id();
    let mut n = Node::new(inst, NodeKind::SymbolInstance { symbol: "Painted".into(), xf: craft_geom::Affine::IDENTITY });
    n.appearance = Appearance::default_art().into();
    let offset = crate::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 10}), visible: true };
    n.appearance.items[0].effects_mut().push(offset);
    d.insert(Some(l), 0, n).unwrap();
    let measured = || PAINT_EVALUATED.with(std::cell::Cell::get);
    let before = measured();
    let at = |d: &Document, x: f64| hit_test(d, Point::new(x, 10.0), HitOptions::default()).map(|h| h.leaf);
    assert_eq!(at(&d, 310.0), Some(inst), "a click where the instance's fill paints");
    assert_eq!(at(&d, 500.0), None);
    assert_eq!(at(&d, 10.0), Some(inst));
    assert_eq!(measured(), before + 1);
    d.node_mut(inst).unwrap().appearance.items[0].effects_mut()[0].params = serde_json::json!({"offset": 12});
    assert_eq!(at(&d, 310.0), Some(inst));
    assert_eq!(measured(), before + 2, "a changed instance is measured again");
    let other = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
    d.symbols.push(crate::Symbol { dynamic: false, name: "Other".into(), art: Arc::new(other) });
    assert_eq!(at(&d, 310.0), Some(inst));
    assert_eq!(measured(), before + 3, "changed symbols measure it again");
    assert_eq!(at(&d, 310.0), Some(inst));
    assert_eq!(measured(), before + 3);
    // An image's pixels change when its file is read again, so with one in a symbol's art every
    // click measures the instance.
    let xf = craft_geom::Affine::IDENTITY;
    let im = crate::ImageObject { key: "k".into(), width: 10, height: 10, xf, link: None, placement: Default::default(), pixels: None };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    d.symbols.push(crate::Symbol { dynamic: false, name: "Photo".into(), art: Arc::new(image) });
    assert_eq!(at(&d, 310.0), Some(inst));
    assert_eq!(at(&d, 310.0), Some(inst));
    assert!(measured() >= before + 5, "each click measures it: {}", measured() - before);
}

/// The shapes that a group's own fills paint are kept, unless a live object in the group holds an
/// image, whose outline can follow pixels that change when the file is read again.
#[test]
fn a_groups_painted_shapes_are_kept_unless_a_live_object_in_it_holds_an_image() {
    set_image_paint(painted_far_away);
    let mut d = Document::new(1000.0, 1000.0);
    let image = {
        let xf = craft_geom::Affine::IDENTITY;
        let im = crate::ImageObject { key: "k".into(), width: 10, height: 10, xf, link: None, placement: Default::default(), pixels: None };
        Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(im))))
    };
    let path = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art()));
    let blend = |d: &mut Document, key: &Arc<Node>| {
        Arc::new(Node::new(d.alloc_id(), NodeKind::Blend { children: vec![path.clone(), key.clone()], spec: Default::default() }))
    };
    let (of_paths, of_image) = (blend(&mut d, &path), blend(&mut d, &image));
    let mut measured = |member: &Arc<Node>| {
        let group = Node::group(d.alloc_id(), vec![member.clone()]);
        let before = PAINT_EVALUATED.with(std::cell::Cell::get);
        image_paint(Some(&d), &group);
        image_paint(Some(&d), &group);
        PAINT_EVALUATED.with(std::cell::Cell::get) - before
    };
    assert_eq!(measured(&of_paths), 1);
    assert_eq!(measured(&image), 1, "an image adds no shape to its group");
    assert_eq!(measured(&of_image), 2, "a blend's art can follow the image's pixels");
}

/// A kept evaluation is the evaluation of the object only while the fonts and plug-ins
/// ([`LiveInputs`]) are as they were.
#[test]
fn a_kept_evaluation_is_stale_after_the_live_inputs_change() {
    let d = Document::new(100.0, 100.0);
    let n = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let e = kept_evaluation(&d, &n);
    assert!(e.is_of(&d, &n, 7));
    assert!(!e.is_of(&d, &n, 8));
}

/// An evaluation of `n` in `d`, with inputs 7, holding no symbols, patterns, image files or art.
fn kept_evaluation(d: &Document, n: &Node) -> Evaluated<Vec<Node>> {
    Evaluated {
        node: n.clone(),
        symbols: vec![],
        patterns: vec![],
        swatches: d.swatches.clone(),
        swatch_groups: d.swatch_groups.clone(),
        unknown: d.unknown.clone(),
        images: vec![],
        inputs: 7,
        art: std::rc::Rc::new(vec![]),
        size: 0,
    }
}

/// A kept evaluation is stale once a symbol's 9-slice guides or natural size change: they place
/// the symbol's art, and the document keeps them apart from the symbols.
#[test]
fn a_kept_evaluation_is_stale_after_a_symbols_placement_changes() {
    let mut d = Document::new(100.0, 100.0);
    let n = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let e = kept_evaluation(&d, &n);
    assert!(e.is_of(&d, &n, 7));
    d.unknown.insert(crate::SYMBOL_SIZES.into(), serde_json::json!({"Logo": [40.0, 20.0]}));
    assert!(!e.is_of(&d, &n, 7));
}

/// A kept evaluation is stale once a swatch changes, in a color group too: a painted live effect's
/// pieces name swatches.
#[test]
fn a_kept_evaluation_is_stale_after_a_swatch_changes() {
    let mut d = Document::new(100.0, 100.0);
    let n = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let e = kept_evaluation(&d, &n);
    assert!(e.is_of(&d, &n, 7));
    d.swatches.first_mut().unwrap().name = "Renamed".into();
    assert!(!e.is_of(&d, &n, 7));
    let mut d = Document::new(100.0, 100.0);
    let e = kept_evaluation(&d, &n);
    d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Added".into(), swatches: vec![] });
    assert!(!e.is_of(&d, &n, 7));
}

/// A rectangle (40, 40)–(140, 140) clipping a filled 200 × 200 square drawn over its edges, in a
/// clip group (or, `layer`, as the first layer's clipping mask): the group (or the layer), the
/// clipping path and the art.
fn masked_square(layer: bool) -> (Document, NodeId, NodeId, NodeId) {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let (g, clip, art) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let mut path = Node::path(clip, shapes::rectangle(Rect::new(40.0, 40.0, 140.0, 140.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut path.kind {
        *clipping = true;
    }
    let picture = Node::path(art, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art());
    if layer {
        d.insert(Some(l), 0, path).unwrap();
        d.insert(Some(l), 1, picture).unwrap();
        d.node_mut(l).unwrap().set_clips(true);
        (d, l, clip, art)
    } else {
        d.insert(Some(l), 0, Node::new(g, NodeKind::Group { children: vec![Arc::new(path), Arc::new(picture)], clip: true })).unwrap();
        (d, g, clip, art)
    }
}

const SELECTING: HitOptions = HitOptions {
    painted_live_art_only: false,
    tol: 3.0,
    outline: false,
    path_only: false,
    fill_only: false,
    painted_coverage: false,
    hides_below: false,
    erases_below: false,
    hide_templates: false,
    type_path_only: false,
    skip_guides: false,
    clip_outlines: true,
    area_type_interior: false,
    ignore_layer_preview: false,
    unfilled_interiors: false,
    scope: None,
};

/// For the selection tools a clip group's clipping path is hit on its outline, within the
/// tolerance, before the art it clips and just outside it too; inside, the art is hit.
#[test]
fn a_clipping_path_is_hit_on_its_outline_before_its_art() {
    let (d, g, clip, art) = masked_square(false);
    for (x, y) in [(140.0, 90.0), (141.5, 90.0), (138.5, 90.0), (90.0, 40.0)] {
        let h = hit_test(&d, Point::new(x, y), SELECTING).unwrap();
        assert_eq!((h.leaf, h.kind, h.top_object(None)), (clip, HitKind::Outline, g), "at {x}, {y}");
    }
    let h = hit_test(&d, Point::new(90.0, 90.0), SELECTING).unwrap();
    assert_eq!((h.leaf, h.top_object(None)), (art, g));
    // Beyond the tolerance outside it, the clipped art is not there to hit.
    assert!(hit_test(&d, Point::new(150.0, 90.0), SELECTING).is_none());
}

/// A clipping path's stroke is drawn over the art it clips and its fill behind it, so a click takes
/// the clipping path on its stroke and the art elsewhere, whether the clipping path is the first
/// member or the last, in a clip group, a clipping layer and a dynamic symbol's art. Looking for a
/// fill still finds the art's.
#[test]
fn a_clipping_paths_stroke_is_hit_before_the_art_it_clips() {
    let (on_stroke, inside) = (Point::new(125.0, 90.0), Point::new(90.0, 90.0));
    for (layer, last) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("layer {layer}, the clipping path last {last}");
        let (mut d, holder, clip, art) = masked_square(layer);
        let paint = || Paint::solid(Color::BLACK);
        // 40 pt wide: 20 pt of it lie inside the clipping path.
        d.node_mut(clip).unwrap().appearance = Appearance::basic(paint(), paint(), 40.0).into();
        if last {
            d.node_mut(holder).unwrap().children_mut().unwrap().reverse();
        }
        for opt in [HitOptions::default(), SELECTING] {
            let at = |p: Point| hit_test(&d, p, opt).map(|h| (h.leaf, h.kind));
            assert_eq!(at(on_stroke), Some((clip, HitKind::Stroke)), "{case}");
            assert_eq!(at(inside), Some((art, HitKind::Fill)), "{case}");
            let listed = objects_at(&d, on_stroke, opt, None);
            assert_eq!(listed, objects_at_repeated(&d, on_stroke, opt, None), "{case}");
            assert_eq!(listed, if layer { vec![clip, art] } else { vec![holder] }, "{case}");
        }
        assert_eq!(hit_test_visible(&d, on_stroke, HitOptions::default()).map(|h| h.leaf), Some(clip), "{case}");
        assert_eq!(hit_test_fill(&d, on_stroke, HitOptions::default()).map(|h| h.leaf), Some(art), "{case}");
        if !layer {
            let at = d.node(holder).unwrap().clipping_path_index().unwrap() as u32;
            let root = Node::group(d.alloc_id(), vec![Arc::new(d.node(holder).unwrap().clone())]);
            let mut s = Document::new(200.0, 200.0);
            s.symbols.push(crate::Symbol { dynamic: true, name: "Clipped".into(), art: Arc::new(root) });
            let inst = s.alloc_id();
            let kind = NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: craft_geom::Affine::IDENTITY };
            s.insert(s.default_layer(), 0, Node::new(inst, kind)).unwrap();
            let part = |p: Point| symbol_part_at(&s, s.node(inst).unwrap(), p, HitOptions::default());
            assert_eq!(part(on_stroke), Some(vec![0, at]), "{case}: in a symbol");
            assert_eq!(part(inside), Some(vec![0, 1 - at]), "{case}: in a symbol");
        }
        // Locked, it is passed over, and the Unlock submenu lists it once.
        d.node_mut(clip).unwrap().locked = true;
        assert_eq!(hit_test(&d, on_stroke, HitOptions::default()).map(|h| h.leaf), Some(art), "{case}: locked");
        assert_eq!(locked_objects_at(&d, on_stroke, HitOptions::default()), vec![clip], "{case}: locked");
        // Without a stroke that paints, the art is hit.
        d.node_mut(clip).unwrap().locked = false;
        d.node_mut(clip).unwrap().appearance = Appearance::basic(paint(), Paint::None, 40.0).into();
        assert_eq!(hit_test(&d, on_stroke, HitOptions::default()).map(|h| h.leaf), Some(art), "{case}: filled only");
    }
}

/// A clipping path's stroke that a geometry effect moves is hit before the clipped art where it is
/// drawn, and not where the path's own outline runs. A stroke at 0% opacity among the pieces the
/// path's effects draw is passed over.
#[test]
fn a_clipping_paths_moved_stroke_is_hit_where_it_is_drawn() {
    set_drawn_art(shifted_art);
    let symbols = Document::new(300.0, 300.0);
    let symbols = symbols.symbol_boxes();
    let paint = || Paint::solid(Color::BLACK);
    let rect = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let mut clip = Node::path(NodeId(9001), rect, Appearance::basic(Paint::None, paint(), 20.0));
    clip.set_clipping_path(true);
    let hit = |clip: &Node, x: f64| clip_stroke_hit(clip, Point::new(x, 50.0), HitOptions::default(), &symbols, &|c| !c.locked, &mut |_| true);
    assert_eq!((hit(&clip, 5.0), hit(&clip, 195.0)), (Some(vec![]), None), "without an effect");
    clip.appearance.effects.push(effect("test.shift"));
    assert_eq!((hit(&clip, 5.0), hit(&clip, 195.0)), (None, Some(vec![])), "moved 100 pt");

    let piece = vec![(0, clip.id)];
    let mut pieces = Node::group(NodeId(9002), vec![Arc::new(clip.clone())]);
    pieces.extras_mut().clip_pieces = true;
    assert_eq!((hit(&pieces, 5.0), hit(&pieces, 195.0)), (None, Some(piece.clone())), "a moved piece");
    Arc::make_mut(&mut pieces.children_mut().unwrap()[0]).appearance.effects.clear();
    assert_eq!((hit(&pieces, 5.0), hit(&pieces, 195.0)), (Some(piece), None), "a piece");
    Arc::make_mut(&mut pieces.children_mut().unwrap()[0]).locked = true;
    assert_eq!(hit(&pieces, 5.0), None, "a locked piece");
    // With an effect of the group's own, its art is tested, where the piece keeps its lock.
    pieces.appearance.effects.push(effect("test.shift"));
    assert_eq!(hit(&pieces, 195.0), None, "a locked piece that the group's effect moves");
    Arc::make_mut(&mut pieces.children_mut().unwrap()[0]).locked = false;
    assert_eq!((hit(&pieces, 5.0), hit(&pieces, 195.0)), (None, Some(vec![])), "the same piece unlocked");
    pieces.appearance.effects.clear();
    for item in &mut Arc::make_mut(&mut pieces.children_mut().unwrap()[0]).appearance.items {
        if let AppearanceItem::Stroke(stroke) = item {
            stroke.opacity = 0.0;
        }
    }
    assert_eq!(hit(&pieces, 5.0), None, "a piece at 0% opacity");
}

/// The document of [`masked_square`] with `effects` on the clipping layer, or with `layer` unset on
/// the clip group.
fn masked_square_with(layer: bool, effects: &[&str]) -> (Document, NodeId, NodeId, NodeId) {
    set_drawn_art(shifted_art);
    let (mut d, top, clip, art) = masked_square(layer);
    d.node_mut(top).unwrap().appearance.effects.extend(effects.iter().map(|id| effect(id)));
    (d, top, clip, art)
}

/// A clipping layer whose Pathfinder effect combines the clipping path with the other members, with
/// a second effect that moves the result, is hit where the result is drawn: the clipping path
/// neither at its own place nor where it leaves a piece without paint. Outline view and hidden
/// effects leave its outline where it is stored.
#[test]
fn a_clipping_layers_combined_result_is_hit_where_it_is_drawn() {
    let (mut d, l, clip, art) = masked_square_with(true, &["pathfinder.divide", "test.shift"]);
    // The clipping path's own left edge, where nothing is drawn, and its right edge, under the moved art.
    let (empty, covered) = (Point::new(40.0, 90.0), Point::new(140.0, 90.0));
    assert_eq!(hit_test(&d, empty, SELECTING).map(|h| h.leaf), None, "the stored outline");
    assert!(objects_at(&d, empty, SELECTING, None).is_empty(), "the objects at the stored outline");
    assert_eq!(hit_test(&d, covered, SELECTING).map(|h| h.leaf), Some(art), "the drawn art over the stored outline");
    // Past the clipping path's own right edge, the art is drawn too.
    assert_eq!(hit_test(&d, Point::new(290.0, 90.0), SELECTING).map(|h| h.leaf), Some(art), "the drawn art");
    for leaves in [false, true] {
        assert!(marquee(&d, Rect::new(30.0, 80.0, 50.0, 100.0), None, leaves).is_empty(), "a marquee over the stored outline");
    }
    let outline = HitOptions { outline: true, ..SELECTING };
    assert_eq!(hit_test(&d, empty, outline).map(|h| (h.leaf, h.kind)), Some((clip, HitKind::Outline)), "Outline view");
    d.node_mut(l).unwrap().appearance.effects.iter_mut().for_each(|e| e.visible = false);
    assert_eq!(hit_test(&d, empty, SELECTING).map(|h| (h.leaf, h.kind)), Some((clip, HitKind::Outline)), "hidden effects");
}

/// A Pathfinder effect that leaves only a piece of a clipping layer's clipping path draws that piece
/// alone: with paint it is hit where it is drawn, without paint nothing is, and the members that the
/// effect removes are not hit at their own places.
#[test]
fn a_clipping_path_left_alone_by_an_effect_is_hit_only_where_it_paints() {
    let (mut d, _, clip, _) = masked_square_with(true, &["pathfinder.subtract", "test.shift"]);
    let hit = |d: &Document, x: f64| hit_test(d, Point::new(x, 90.0), SELECTING).map(|h| h.leaf);
    for x in [40.0, 90.0, 140.0, 190.0, 240.0] {
        assert_eq!(hit(&d, x), None, "without paint, at x {x}");
    }
    for leaves in [false, true] {
        assert!(marquee(&d, Rect::new(0.0, 0.0, 300.0, 200.0), None, leaves).is_empty(), "a marquee over all of it");
    }
    d.node_mut(clip).unwrap().appearance = Appearance::default_art().into();
    for (x, want) in [(40.0, None), (90.0, None), (190.0, Some(clip)), (240.0, Some(clip))] {
        assert_eq!(hit(&d, x), want, "with paint, at x {x}");
    }
    assert_eq!(marquee(&d, Rect::new(230.0, 80.0, 250.0, 100.0), None, true), [clip], "a marquee across its drawn edge");
}

/// A piece of the clipping path that the clipping layer paints with a fill of its own shows, so its
/// outline is hit where it is drawn. Moving the fill partly or entirely off the piece leaves its
/// exposed outline unselectable.
#[test]
fn a_piece_of_a_clipping_path_that_the_layer_paints_is_hit_on_its_outline() {
    let (mut d, l, clip, _) = masked_square_with(true, &["pathfinder.subtract", "test.shift"]);
    let hit = |d: &Document, x: f64| hit_test(d, Point::new(x, 90.0), SELECTING).map(|h| h.leaf);
    d.node_mut(l).unwrap().appearance.items = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
    assert_eq!([40.0, 140.0, 240.0].map(|x| hit(&d, x)), [None, Some(clip), Some(clip)], "under the layer's fill");
    d.node_mut(l).unwrap().appearance.items[0].effects_mut().push(effect("test.nudge"));
    assert_eq!(hit(&d, 140.0), None, "at the exposed edge of a piece partly covered by the layer's fill");
    d.node_mut(l).unwrap().appearance.items[0].effects_mut()[0] = effect("test.shift");
    assert_eq!([40.0, 140.0, 240.0].map(|x| hit(&d, x)), [None; 3], "beside the layer's fill");
    d.node_mut(l).unwrap().appearance.items[0].effects_mut()[0] = effect("test.diamond");
    assert!(hit_test(&d, Point::new(140.0, 50.0), SELECTING).is_none(), "at the exposed edge inside the fill's bounds");
}

/// A stroke of the clipping layer's own that is wide enough to paint the whole outline of a piece of
/// the clipping path keeps that outline selectable, also when the path that the stroke follows is
/// smaller than the piece or crosses it, and when the stroke is dashed. One that leaves a part of the
/// outline exposed, or that draws nothing, does not.
#[test]
fn a_piece_of_a_clipping_path_under_a_wide_stroke_of_the_layer_is_hit_on_its_outline() {
    let (mut d, l, clip, _) = masked_square_with(true, &["pathfinder.subtract", "test.shift"]);
    // The inset path runs 5 pt inside the piece. The diamond leaves its corners 35 pt away.
    for (id, width, opacity, hit) in [
        ("test.inset", 12.0, 1.0, Some(clip)),
        ("test.inset", 8.0, 1.0, None),
        ("test.inset", 12.0, 0.0, None),
        ("test.diamond", 80.0, 1.0, Some(clip)),
        ("test.diamond", 60.0, 1.0, None),
    ] {
        for dash in [None, Some(crate::Dash { pattern: vec![1.0, 90.0], ..Default::default() })] {
            let what = format!("{id}, a {width} pt stroke at opacity {opacity}, dashed {}", dash.is_some());
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
            let stroke = look.stroke_mut().unwrap();
            (stroke.opacity, stroke.dash, stroke.effects) = (opacity, dash, vec![effect(id)]);
            d.node_mut(l).unwrap().appearance.items = look.items;
            for y in [50.0, 90.0] {
                assert_eq!(hit_test(&d, Point::new(140.0, y), SELECTING).map(|h| h.leaf), hit, "{what}, at y {y}");
            }
        }
    }
}

/// A Pathfinder effect that combines the clipping path with the layer's members leaves no selection
/// hidden by the clipping path, even when a second effect shifts the result. Trap keeps clipping,
/// so a press outside the clipping path picks up the hidden selection.
#[test]
fn a_combined_clipping_path_hides_no_selected_member() {
    let p = Point::new(20.0, 90.0);
    let opt = SELECTING;
    let (d, _, _, art) = masked_square_with(true, &["pathfinder.divide"]);
    assert_eq!(selected_hidden_at(&d, p, opt, &[art]), None);
    let (d, _, _, art) = masked_square_with(true, &["pathfinder.divide", "test.shift"]);
    assert_eq!(selected_hidden_at(&d, p, opt, &[art]), None);
    for id in ["pathfinder.intersect", "pathfinder.subtract"] {
        let (d, _, _, art) = masked_square_with(true, &[id]);
        assert_eq!(selected_hidden_at(&d, p, opt, &[art]), None, "{id} combines the clipping path with the members");
    }
    let (d, _, _, art) = masked_square_with(true, &["pathfinder.trap"]);
    assert_eq!(selected_hidden_at(&d, p, opt, &[art]), Some(art), "Trap keeps the clipping boundary");
}

/// A clip group's own Pathfinder effect does not run, so with a second effect that moves its art the
/// clipping path is hit on its outline where it clips as drawn. When an effect draws the group as
/// copies away from its own place, the outline of each copy is hit, and not the stored one.
#[test]
fn a_clip_groups_outline_is_hit_on_each_drawn_copy() {
    let hit = |d: &Document, x: f64| hit_test(d, Point::new(x, 90.0), SELECTING).map(|h| h.leaf);
    let (d, _, clip, art) = masked_square_with(false, &["pathfinder.divide", "test.shift"]);
    for (x, want) in [(40.0, None), (140.0, Some(clip)), (190.0, Some(art)), (240.0, Some(clip))] {
        assert_eq!(hit(&d, x), want, "moved, at x {x}");
    }
    let (d, _, clip, art) = masked_square_with(false, &["test.shift", "test.copy"]);
    for (x, want) in [(40.0, None), (140.0, Some(clip)), (290.0, Some(art)), (340.0, Some(clip))] {
        assert_eq!(hit(&d, x), want, "moved and copied, at x {x}");
    }
}

/// Outline view draws the art a clip group (or a layer with a clipping mask) holds whole, so a
/// click on that art's edge outside the clipping path hits it there, and the objects at the point
/// list it. In Preview the clipping path hides it there.
#[test]
fn outline_view_hits_clipped_art_outside_its_clipping_path() {
    // The art's left edge, outside the clipping path (40 to 140).
    let p = Point::new(0.5, 20.0);
    let outline = HitOptions { outline: true, ..SELECTING };
    for layer in [false, true] {
        let (d, top, clip, art) = masked_square(layer);
        // The object a click selects: the clip group, or the art on a clipping layer.
        let object = if layer { art } else { top };
        assert_eq!(hit_test(&d, p, outline).map(|h| h.leaf), Some(art), "outline, layer {layer}");
        assert_eq!(objects_at(&d, p, outline, None), [object], "objects at the point, layer {layer}");
        assert!(locked_objects_at(&d, p, outline).is_empty(), "nothing locked there, layer {layer}");
        assert_eq!(hit_test(&d, p, SELECTING).map(|h| h.leaf), None, "preview, layer {layer}");
        assert!(objects_at(&d, p, SELECTING, None).is_empty(), "preview objects, layer {layer}");
        // Locked, the art is listed where Outline view draws it.
        let mut locked = d.clone();
        locked.node_mut(art).unwrap().locked = true;
        assert_eq!(locked_objects_at(&locked, p, outline), [art], "locked in outline, layer {layer}");
        assert!(locked_objects_at(&locked, p, SELECTING).is_empty(), "locked in preview, layer {layer}");
        // The clipping path's own outline is still hit before the art.
        assert_eq!(hit_test(&d, Point::new(140.0, 90.0), outline).map(|h| h.leaf), Some(clip), "the mask's edge, layer {layer}");
    }
}

/// A layer whose Preview is off draws a clip group in it in outline, so the clipped art is hit
/// outside the clipping path there too.
#[test]
fn a_layer_with_preview_off_hits_clipped_art_outside_its_clipping_path() {
    let (mut d, g, _, art) = masked_square(false);
    let p = Point::new(0.5, 20.0);
    assert_eq!(hit_test(&d, p, SELECTING).map(|h| h.leaf), None, "preview");
    if let NodeKind::Layer { preview, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
        *preview = false;
    }
    assert_eq!(hit_test(&d, p, SELECTING).map(|h| h.leaf), Some(art));
    assert_eq!(objects_at(&d, p, SELECTING, None), [g]);
    let ignored = HitOptions { ignore_layer_preview: true, ..SELECTING };
    assert_eq!(hit_test(&d, p, ignored).map(|h| h.leaf), None, "Preview ignored");
    assert!(objects_at(&d, p, ignored, None).is_empty(), "Preview ignored: no objects");
    d.node_mut(art).unwrap().locked = true;
    assert_eq!(locked_objects_at(&d, p, SELECTING), [art], "locked");
    assert!(locked_objects_at(&d, p, ignored).is_empty(), "locked, Preview ignored");
}

/// A layer whose Preview is off, inside a sublayer whose Preview is on, draws a clip group in it in
/// outline too: the click reaches the clipped art outside its clipping path through both layers.
#[test]
fn a_nested_layer_with_preview_off_hits_clipped_art_outside_its_clipping_path() {
    let (mut d, g, _, art) = masked_square(false);
    let top = d.layers[0].id;
    let group = d.remove(g).unwrap();
    let mut inner = Node::layer(d.alloc_id(), "Outlined", crate::LayerColor::Preset(1));
    if let NodeKind::Layer { children, preview, .. } = &mut inner.kind {
        (*children, *preview) = (vec![group], false);
    }
    let mut outer = Node::layer(d.alloc_id(), "Shown", crate::LayerColor::Preset(2));
    if let NodeKind::Layer { children, .. } = &mut outer.kind {
        *children = vec![Arc::new(inner)];
    }
    d.insert(Some(top), 0, outer).unwrap();
    let p = Point::new(0.5, 20.0);
    assert_eq!(hit_test(&d, p, SELECTING).map(|h| h.leaf), Some(art));
    assert_eq!(objects_at(&d, p, SELECTING, None), [g]);
    assert_eq!(hit_test(&d, p, HitOptions { ignore_layer_preview: true, ..SELECTING }).map(|h| h.leaf), None, "Preview ignored");
}

/// Outline view draws a template layer in Preview, so its clip groups still hide their art
/// outside their clipping paths from a click that reaches templates.
#[test]
fn a_template_layer_keeps_its_masks_in_outline_view() {
    let (mut d, _, _, art) = masked_square(false);
    if let NodeKind::Layer { template, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
        *template = true;
    }
    let outline = HitOptions { outline: true, ..HitOptions::default() };
    assert_eq!(hit_test_visible(&d, Point::new(0.5, 20.0), outline).map(|h| h.leaf), None, "outside the clipping path");
    assert_eq!(hit_test_visible(&d, Point::new(0.5, 90.0), outline).map(|h| h.leaf), None, "outside it on the left");
    if let NodeKind::Layer { template, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
        *template = false;
    }
    assert_eq!(hit_test_visible(&d, Point::new(0.5, 20.0), outline).map(|h| h.leaf), Some(art), "not a template");
}

/// In symbol art, Outline view draws a clipping layer's art whole, so a click picks the art past
/// the clipping path and its outline is not cut; a template layer in the art keeps its mask.
#[test]
fn outline_view_picks_symbol_art_past_its_mask_except_on_a_template_layer() {
    let instance = |template: bool| {
        let mut d = Document::new(300.0, 200.0);
        let l = d.layers[0].id;
        let (mask, art) = half_clipped(&mut d);
        let mut layer = Node::layer(d.alloc_id(), "Masked", crate::LayerColor::Preset(2));
        if let NodeKind::Layer { children, template: t, .. } = &mut layer.kind {
            (*children, *t) = (vec![Arc::new(mask), Arc::new(art)], template);
        }
        layer.set_clips(true);
        let root = Node::group(d.alloc_id(), vec![Arc::new(layer)]);
        d.symbols.push(crate::Symbol { dynamic: true, name: "Clipped".into(), art: Arc::new(root) });
        let inst = d.alloc_id();
        d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
        (d, inst)
    };
    let outline = HitOptions { outline: true, ..HitOptions::default() };
    // The art's top edge past the clipping path (0 to 100).
    let past = Point::new(150.0, 0.5);
    for (template, picked, right) in [(false, Some(vec![0, 1]), 200.0), (true, None, 100.0)] {
        let (d, inst) = instance(template);
        let n = d.node(inst).unwrap();
        assert_eq!(symbol_part_at(&d, n, past, outline), picked, "template {template}");
        let o = symbol_part_outline_in_view(&d, n, &[0, 1], outline).unwrap();
        let b = craft_geom::kurbo::Shape::bounding_box(&o);
        assert!(b.x0.abs() < 1e-6 && (b.x1 - right).abs() < 1e-6, "template {template}: {b:?}");
    }
    // A click on the instance itself, in Preview, with the template layer inside a layer of the
    // art whose Preview is off: the template still draws in Preview and keeps its mask.
    let (mut d, inst) = instance(true);
    let symbol = Arc::make_mut(&mut d.symbols[0].art);
    let template = symbol.children_mut().unwrap().remove(0);
    let mut off = Node::layer(NodeId(900), "Off", crate::LayerColor::Preset(3));
    if let NodeKind::Layer { children, preview, .. } = &mut off.kind {
        (*children, *preview) = (vec![template], false);
    }
    symbol.children_mut().unwrap().push(Arc::new(off));
    let hits = |d: &Document, p: Point| hit_test(d, p, HitOptions::default()).map(|h| h.leaf);
    assert_eq!(hits(&d, Point::new(50.0, 50.0)), Some(inst), "inside the mask");
    assert_eq!(hits(&d, past), None, "past the template's mask");
}

/// Outline view draws no effects, so a click there measures a member of a clip group without
/// evaluating the geometry effects on it, hit or missed.
#[test]
fn outline_clicks_past_a_clip_group_evaluate_no_effects() {
    set_drawn_art(shifted_art);
    let (mut d, _, _, art) = masked_square(false);
    d.node_mut(art).unwrap().appearance.effects.push(effect("test.shift"));
    let evaluated = || DRAWN_EVALUATED.with(std::cell::Cell::get);
    let before = evaluated();
    let outline = HitOptions { outline: true, ..SELECTING };
    assert_eq!(hit_test(&d, Point::new(0.5, 20.0), outline).map(|h| h.leaf), Some(art), "its own outline");
    assert_eq!(hit_test(&d, Point::new(190.0, 190.0), outline).map(|h| h.leaf), None, "inside, unfilled");
    assert_eq!(hit_test(&d, Point::new(260.0, 20.0), outline).map(|h| h.leaf), None, "far past it");
    assert_eq!(evaluated(), before);
}

/// A selected object outside its clipping path is hidden by the mask in Preview only: Outline
/// view draws it, and a click there hits it.
#[test]
fn clipped_art_outside_its_clipping_path_is_hidden_in_preview_only() {
    let (d, _, _, art) = masked_square(false);
    let p = Point::new(0.5, 20.0);
    assert_eq!(selected_hidden_at(&d, p, SELECTING, &[art]), Some(art));
    assert_eq!(selected_hidden_at(&d, p, HitOptions { outline: true, ..SELECTING }, &[art]), None);
}

/// The glyph outlines of live type in evaluated art keep the clip box of a color glyph in Outline
/// view, as the canvas clips its filled layers there; type converted to outlines does not.
#[test]
fn outline_view_keeps_the_clip_box_of_live_types_color_glyph() {
    use crate::{CharStyle, TextObject};
    let mut d = Document::new(300.0, 300.0);
    let text = d.alloc_id();
    let t = TextObject::point(Point::new(250.0, 250.0), "A", CharStyle::default());
    let source = d.alloc_id();
    let blend =
        Node::new(source, NodeKind::Blend { children: vec![Arc::new(Node::new(text, NodeKind::Text(Box::new(t))))], spec: Default::default() });
    let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(40.0, 40.0, 140.0, 140.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut mask.kind {
        *clipping = true;
    }
    // A filled layer whose left edge lies outside the clip box and whose right edge inside it.
    let layer = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(39.0, 0.0, 100.0, 200.0)), Appearance::default_art());
    let glyph = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(layer)], clip: true });
    let other = d.alloc_id();
    let glyphs = |id: NodeId, converted: bool| {
        let mut g = Node::group(id, vec![Arc::new(glyph.clone())]);
        g.extras_mut().type_outlines = true;
        g.extras_mut().converted_type = converted;
        g
    };
    let outline = HitOptions { outline: true, ..SELECTING };
    // Just outside the clip box but still within the tolerance used to check reach.
    let p = Point::new(39.0, 90.0);
    let check = |d: &Document, source: &Node| {
        let symbols = d.symbol_boxes();
        let hit = |art, p| hit_live_art(source, &[art], p, outline, &symbols);
        assert_eq!(hit(glyphs(text, false), p), None, "live type");
        assert_eq!(hit(glyphs(text, false), Point::new(100.0, 90.0)), Some(HitKind::Outline), "inside the clip box");
        assert_eq!(hit(glyphs(text, true), p), Some(HitKind::Outline), "converted type");
        assert_eq!(hit(glyphs(other, false), p), Some(HitKind::Outline), "outlines of no live type");
        assert_eq!(hit(glyph.clone(), p), Some(HitKind::Outline), "a plain clip group");
        assert_eq!(hit_any(&glyphs(text, false), p, outline, &symbols), Some(HitKind::Outline), "outside the evaluated art walk");
    };
    d.symbols.push(crate::Symbol { dynamic: true, name: "Color type".into(), art: Arc::new(blend.clone()) });
    assert!(d.node(text).is_none());
    check(&d, &d.symbols[0].art);
    d.symbols.clear();
    d.insert(Some(d.layers[0].id), 0, blend).unwrap();
    check(&d, d.node(source).unwrap());
}

/// Scans of the same symbol from different live objects share the click's art limit.
#[test]
fn outline_type_id_scans_share_the_art_limit() {
    let mut d = Document::new(300.0, 300.0);
    let text = d.alloc_id();
    let t = crate::TextObject::point(Point::new(20.0, 20.0), "A", crate::CharStyle::default());
    group_symbol(&mut d, "Type", vec![Arc::new(Node::new(text, NodeKind::Text(Box::new(t))))]);
    let mut source = || {
        let id = d.alloc_id();
        Node::new(id, NodeKind::Blend { children: vec![instance_of(&mut d, "Type")], spec: Default::default() })
    };
    let first = source();
    let second = source();
    let symbols = d.symbol_boxes();
    let ids = || OUTLINE_TYPE_IDS.with_borrow(|stack| stack.last().unwrap().clone());

    with_art_limit(7, || {
        let _walk = ArtWalk::open();
        {
            let _type_ids = OutlineTypeIds::enter(&first, &symbols);
            assert!(ids().contains(&text));
            assert_eq!(ART_WALK_LEFT.get(), Some(3), "the blend, instance, symbol group and text");
        }
        let _type_ids = OutlineTypeIds::enter(&second, &symbols);
        assert!(ArtWalk::used_up());
        assert!(ids().is_empty(), "the remaining work reaches the symbol group but skips its text");
    });
}

/// Without `clip_outlines` (the tools that act on what is drawn) and for read-only sampling
/// (the eyedropper), the art is hit on the mask's edge, as before: the clipping path paints
/// nothing there.
#[test]
fn only_the_selection_tools_hit_a_clipping_path_on_its_outline() {
    let (d, _, clip, art) = masked_square(false);
    let p = Point::new(138.5, 90.0);
    assert_eq!(hit_test(&d, p, HitOptions::default()).map(|h| h.leaf), Some(art));
    assert_eq!(hit_test_visible(&d, p, HitOptions::default()).map(|h| h.leaf), Some(art));
    assert_eq!(hit_test_visible(&d, p, SELECTING).map(|h| h.leaf), Some(art));
    assert_eq!(hit_test(&d, p, SELECTING).map(|h| h.leaf), Some(clip));
    // A hidden or locked clipping path is passed over.
    for change in [|n: &mut Node| n.visible = false, |n: &mut Node| n.locked = true] {
        let mut d = d.clone();
        change(d.node_mut(clip).unwrap());
        assert_ne!(hit_test(&d, p, SELECTING).map(|h| h.leaf), Some(clip));
    }
}

/// A layer's clipping mask is hit on its outline too, and Select Behind lists what the
/// repeated hit test finds: the mask on and just outside its edge, then the art inside it;
/// well inside, the art alone (the mask paints nothing there).
#[test]
fn select_behind_takes_a_layer_masks_outline_first() {
    let (d, _, clip, art) = masked_square(true);
    for (x, want) in [(140.0, vec![clip]), (141.5, vec![clip]), (138.5, vec![clip, art]), (90.0, vec![art])] {
        let p = Point::new(x, 90.0);
        assert_eq!(objects_at(&d, p, SELECTING, None), want, "x = {x}");
        assert_eq!(objects_at_repeated(&d, p, SELECTING, None), want, "x = {x}");
    }
    // Without clip_outlines, as before.
    assert_eq!(objects_at(&d, Point::new(138.5, 90.0), HitOptions::default(), None), vec![art, clip]);
}

/// #3748: in isolation mode the selection tools hit the art that the isolated clip group (or
/// the isolated layer with a clipping mask) hides outside its mask, and the art when it is the
/// single object isolated; the mask's outline is still hit first. Outside isolation mode, and
/// for the tools that act on what is drawn, the hidden art is not hit. The Unlock submenu
/// lists the hidden art when it is locked.
#[test]
fn isolation_reaches_the_art_a_clipping_mask_hides() {
    let hidden = Point::new(170.0, 90.0);
    for layer in [false, true] {
        let (mut d, g, clip, art) = masked_square(layer);
        let isolated = HitOptions { scope: Some(g), ..SELECTING };
        assert!(hit_test(&d, hidden, SELECTING).is_none(), "layer {layer}: not isolated");
        let h = hit_test(&d, hidden, isolated);
        assert_eq!(h.map(|h| (h.leaf, h.top_object(Some(g)))), Some((art, art)), "layer {layer}");
        assert_eq!(objects_at(&d, hidden, SELECTING, Some(g)), vec![art], "layer {layer}");
        assert_eq!(hit_test(&d, Point::new(140.0, 90.0), isolated).map(|h| h.leaf), Some(clip), "layer {layer}: the outline first");
        let one = HitOptions { scope: Some(art), ..SELECTING };
        assert_eq!(hit_test(&d, hidden, one).map(|h| h.leaf), Some(art), "layer {layer}: the art isolated");
        assert!(hit_test(&d, hidden, HitOptions { scope: Some(g), ..HitOptions::default() }).is_none(), "layer {layer}: drawn art only");
        assert!(hit_test_visible(&d, hidden, isolated).is_none(), "layer {layer}: sampling");
        d.node_mut(art).unwrap().locked = true;
        assert_eq!(locked_objects_at(&d, hidden, HitOptions { scope: Some(g), ..HitOptions::default() }), vec![art], "layer {layer}");
        assert!(locked_objects_at(&d, hidden, HitOptions::default()).is_empty(), "layer {layer}: not isolated");
    }
}

/// #3748, nested clip groups: with the outer clip group isolated, a click or a marquee takes
/// the art its own mask hides, while the mask of a clip group inside it still limits that
/// group's art. With the inner clip group isolated, or its art, the inner mask does not.
#[test]
fn isolation_reaches_hidden_art_only_for_the_isolated_clip_group() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (outer, outer_clip, outer_art, inner, inner_clip, inner_art) =
        (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let mask = |id, r| {
        let mut path = Node::path(id, shapes::rectangle(r), Appearance::basic(Paint::None, Paint::None, 0.0));
        if let NodeKind::Path { clipping, .. } = &mut path.kind {
            *clipping = true;
        }
        Arc::new(path)
    };
    let art = |id, r| Arc::new(Node::path(id, shapes::rectangle(r), Appearance::default_art()));
    let inner_group = Node::new(
        inner,
        NodeKind::Group {
            children: vec![mask(inner_clip, Rect::new(60.0, 60.0, 120.0, 120.0)), art(inner_art, Rect::new(40.0, 40.0, 160.0, 160.0))],
            clip: true,
        },
    );
    let children =
        vec![mask(outer_clip, Rect::new(20.0, 20.0, 180.0, 180.0)), art(outer_art, Rect::new(190.0, 20.0, 260.0, 180.0)), Arc::new(inner_group)];
    d.insert(Some(l), 0, Node::new(outer, NodeKind::Group { children, clip: true })).unwrap();
    // `outer_hidden` is outside the outer mask, on the outer group's own art; `inner_hidden` is
    // inside the outer mask and outside the inner one, on the inner group's art.
    let (outer_hidden, inner_hidden, shown) = (Point::new(220.0, 100.0), Point::new(150.0, 100.0), Point::new(90.0, 90.0));
    let leaf = |p, scope| hit_test(&d, p, HitOptions { scope, ..SELECTING }).map(|h| h.leaf);
    assert_eq!((leaf(outer_hidden, None), leaf(inner_hidden, None)), (None, None), "not isolated");
    assert_eq!(leaf(outer_hidden, Some(outer)), Some(outer_art), "outer isolated: its own hidden art");
    assert_eq!(leaf(inner_hidden, Some(outer)), None, "outer isolated: the inner mask still clips");
    let h = hit_test(&d, shown, HitOptions { scope: Some(outer), ..SELECTING });
    assert_eq!(h.map(|h| (h.leaf, h.top_object(Some(outer)))), Some((inner_art, inner)), "outer isolated: shown art");
    assert_eq!(leaf(inner_hidden, Some(inner)), Some(inner_art), "inner isolated");
    assert_eq!(leaf(outer_hidden, Some(inner)), None, "inner isolated: the outer group's art");
    assert_eq!(leaf(inner_hidden, Some(inner_art)), Some(inner_art), "the inner art isolated");
    // These marquees cross the right edge of the outer art (outside the outer mask) and of the
    // inner art (inside the outer mask, outside the inner one).
    let (outer_edge, inner_edge) = (Rect::new(255.0, 95.0, 265.0, 105.0), Rect::new(155.0, 95.0, 165.0, 105.0));
    assert_eq!(marquee(&d, outer_edge, Some(outer), false), vec![outer_art]);
    assert!(marquee(&d, inner_edge, Some(outer), false).is_empty());
    assert!(marquee(&d, inner_edge, Some(outer), true).is_empty());
    assert_eq!(marquee(&d, inner_edge, Some(inner), false), vec![inner_art]);
    assert!(marquee(&d, inner_edge, None, false).is_empty());
    assert!(marquee(&d, outer_edge, None, false).is_empty());
}

/// Art in a sublayer is an object of its own: a click or a marquee takes it, not the
/// sublayer; hidden, locked and template sublayers block both.
#[test]
fn sublayers_are_not_objects() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let sub = d.alloc_id();
    d.insert(Some(l), 0, Node::layer(sub, "Sub", crate::LayerColor::Preset(2))).unwrap();
    let inner = d.alloc_id();
    d.insert(Some(sub), 0, Node::layer(inner, "Inner", crate::LayerColor::Preset(3))).unwrap();
    let a = d.alloc_id();
    d.insert(Some(inner), 0, Node::path(a, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art())).unwrap();
    let g = d.alloc_id();
    let b = d.alloc_id();
    let pb = Node::path(b, shapes::rectangle(Rect::new(100.0, 0.0, 150.0, 50.0)), Appearance::default_art());
    d.insert(Some(sub), 9, Node::group(g, vec![Arc::new(pb)])).unwrap();
    let h = hit_test(&d, Point::new(10.0, 10.0), HitOptions::default()).unwrap();
    assert_eq!((h.leaf, h.top_object(None), h.layers), (a, a, 3));
    let h = hit_test(&d, Point::new(110.0, 10.0), HitOptions::default()).unwrap();
    assert_eq!((h.top_object(None), h.top_object(Some(g))), (g, b));
    let all = Rect::new(-5.0, -5.0, 200.0, 200.0);
    assert_eq!(marquee(&d, all, None, false), vec![a, g]);
    assert_eq!(d.layer_containing(a), Some(inner));
    assert_eq!(d.layer_color(a), crate::LayerColor::Preset(3).rgb(), "the sublayer's own colour");
    assert_eq!(d.selectable_art(), vec![a, g]);
    for f in [
        |n: &mut Node| n.visible = false,
        |n: &mut Node| n.locked = true,
        |n: &mut Node| {
            if let NodeKind::Layer { template, .. } = &mut n.kind {
                *template = true;
            }
        },
    ] {
        let mut d2 = d.clone();
        f(d2.node_mut(inner).unwrap());
        assert!(hit_test(&d2, Point::new(10.0, 10.0), HitOptions::default()).is_none());
        assert_eq!(marquee(&d2, all, None, false), vec![g]);
        assert_eq!(d2.selectable_art(), vec![g]);
    }
    // A sublayer whose Preview is off is clicked in outline: its fill no longer hits.
    if let NodeKind::Layer { preview, .. } = &mut d.node_mut(inner).unwrap().kind {
        *preview = false;
    }
    assert!(hit_test(&d, Point::new(25.0, 25.0), HitOptions::default()).is_none());
    assert!(hit_test(&d, Point::new(0.5, 25.0), HitOptions::default()).is_some());
}

/// Object Selection by Path Only: a filled path or compound path hits on its outline only.
#[test]
fn path_only_leaves_out_fills() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let (a, c) = (d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 0, Node::path(a, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art())).unwrap();
    let inner = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 0.0, 150.0, 50.0)), Appearance::default());
    let mut compound = Node::new(c, NodeKind::Compound { children: vec![Arc::new(inner)], rule: craft_geom::FillRule::NonZero });
    compound.appearance = Appearance::default_art().into();
    d.insert(Some(l), 9, compound).unwrap();
    let path_only = HitOptions { path_only: true, ..Default::default() };
    for (id, inside, edge) in [(a, Point::new(25.0, 25.0), Point::new(0.5, 25.0)), (c, Point::new(125.0, 25.0), Point::new(100.5, 25.0))] {
        assert_eq!(hit_test(&d, inside, HitOptions::default()).map(|h| h.leaf), Some(id), "the fill hits");
        assert!(hit_test(&d, inside, path_only).is_none(), "path only: the fill of {id:?} doesn't hit");
        assert_eq!(hit_test(&d, edge, path_only).map(|h| h.leaf), Some(id), "path only: the outline does");
    }
}

/// #3291: with Object Selection by Path Only, a placed image is picked on its frame's edge, so
/// a path under it can be picked through it.
#[test]
fn path_only_picks_paths_through_images() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let (path, image) = (d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 0, Node::path(path, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::default_art())).unwrap();
    // 100×50 pixels, scaled to 100×100 and moved to (10, 10): over the whole path.
    let xf = craft_geom::Affine::translate((10.0, 10.0)) * craft_geom::Affine::scale_non_uniform(1.0, 2.0);
    let im = crate::ImageObject { key: "k".into(), width: 100, height: 50, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(l), 1, Node::new(image, NodeKind::Image(Box::new(im)))).unwrap();
    let path_only = HitOptions { path_only: true, ..Default::default() };
    let hit = |p: Point, opt| hit_test(&d, p, opt).map(|h| h.leaf);
    let (path_edge, inside, image_edge) = (Point::new(20.5, 40.0), Point::new(80.0, 80.0), Point::new(80.0, 109.5));
    assert_eq!(hit(path_edge, HitOptions::default()), Some(image), "the image covers the path");
    assert_eq!(hit(inside, HitOptions::default()), Some(image));
    assert_eq!(hit(path_edge, path_only), Some(path), "path only: the path through the image");
    assert_eq!(hit(inside, path_only), None, "path only: not inside the image");
    assert_eq!(hit(image_edge, path_only), Some(image), "path only: the image's frame");
}

#[test]
fn hit_covering_art_skips_zero_object_ancestor_and_fill_opacity() {
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let group = d.alloc_id();
    let leaf = d.alloc_id();
    let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
    let path = Node::path(leaf, shapes::rectangle(frame), Appearance::default_art());
    d.insert(Some(layer), 0, Node::group(group, vec![Arc::new(path)])).unwrap();
    let p = frame.center();
    let cover = |d: &Document| hit_test_covering_art(d, p, SELECTING).map(|h| h.leaf);

    for id in [leaf, group, layer] {
        d.node_mut(id).unwrap().opacity = 0.25;
        assert_eq!(cover(&d), Some(leaf), "partly opaque {id:?}");
        d.node_mut(id).unwrap().opacity = 0.0;
        assert_eq!(hit_test(&d, p, SELECTING).map(|h| h.leaf), Some(leaf), "editable geometry on {id:?}");
        d.node_mut(leaf).unwrap().locked = true;
        assert_eq!(cover(&d), None, "zero opacity on {id:?}");
        d.node_mut(leaf).unwrap().locked = false;
        d.node_mut(id).unwrap().opacity = 1.0;
    }

    d.node_mut(leaf).unwrap().appearance.fill_mut().unwrap().opacity = 0.0;
    assert_eq!(hit_test_fill(&d, p, SELECTING).map(|h| h.leaf), Some(leaf));
    assert_eq!(cover(&d), None, "zero fill opacity");
    d.node_mut(leaf).unwrap().appearance.fill_mut().unwrap().opacity = 0.25;
    assert_eq!(cover(&d), Some(leaf));
}

/// Art that hides what is below it: a fill, and type by its box, which [`hit_test_covering_art`]
/// passes over. Outline view hides nothing, and neither do the nodes the caller skips.
#[test]
fn hit_hiding_art_counts_type_by_its_box() {
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let (below, sheet, words) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(layer), 0, Node::path(below, shapes::rectangle(Rect::new(40.0, 80.0, 80.0, 110.0)), Appearance::default_art())).unwrap();
    d.insert(Some(layer), 1, Node::path(sheet, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art())).unwrap();
    let text = crate::TextObject::point(Point::new(50.0, 100.0), "Some words", Default::default());
    d.insert(Some(layer), 2, Node::new(words, NodeKind::Text(Box::new(text)))).unwrap();
    d.node_mut(words).unwrap().locked = true;
    let p = Point::new(60.0, 97.0);
    let hides = |opt, skip: &dyn Fn(NodeId) -> bool| hit_test_hiding_art(&d, below, p, opt, skip).map(|h| h.leaf);
    assert_eq!(hides(SELECTING, &|_| false), Some(words));
    assert_eq!(hides(HitOptions { path_only: true, type_path_only: true, ..SELECTING }, &|_| false), Some(words));
    assert_eq!(hides(SELECTING, &|id| id == words), Some(sheet));
    assert_eq!(hides(HitOptions { outline: true, ..SELECTING }, &|_| false), None);
    assert_eq!(hit_test_covering_art(&d, p, SELECTING).map(|h| h.leaf), Some(sheet));
}

/// Art that shows what is below it hides nothing, whether it is looked for or asked about again: with
/// an opacity below 100% or a blend mode other than Normal, its own, its fill's or that of a group or
/// layer around it, or with an opacity mask, its own or theirs. A group or layer that holds the object below too fades both, and an opaque fill
/// still hides under a translucent one. A template layer hides what is below it unless the view hides
/// template layers. [`hit_test_covering_art`] takes them all.
#[test]
fn art_that_shows_what_is_below_it_hides_nothing() {
    let mut blank = Document::new(200.0, 200.0);
    let below = blank.alloc_id();
    let square = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    blank.insert(Some(blank.layers[0].id), 0, square(below)).unwrap();
    let layer = blank.add_layer(Some("Above"));
    let (group, sheet) = (blank.alloc_id(), blank.alloc_id());
    blank.insert(Some(layer), 0, Node::group(group, vec![Arc::new(square(sheet))])).unwrap();
    let p = Point::new(50.0, 50.0);
    let hides = |d: &Document, sheet, below| {
        let found = hit_test_hiding_art(d, below, p, SELECTING, &|id| id == below).is_some();
        assert_eq!(still_hides(d, sheet, below, p, SELECTING), found);
        found
    };
    assert!(hides(&blank, sheet, below));
    for id in [sheet, group, layer] {
        let mut d = blank.clone();
        d.node_mut(id).unwrap().opacity = 0.5;
        assert!(!hides(&d, sheet, below), "opacity of {id:?}");
        d.node_mut(id).unwrap().opacity = 1.0;
        d.node_mut(id).unwrap().blend = BlendMode::Multiply;
        assert!(!hides(&d, sheet, below), "blend mode of {id:?}");
        assert_eq!(hit_test_covering_art(&d, p, SELECTING).map(|h| h.leaf), Some(sheet));
    }

    let mut d = blank.clone();
    d.node_mut(sheet).unwrap().appearance.fill_mut().unwrap().opacity = 0.5;
    assert!(!hides(&d, sheet, below), "a translucent fill");
    for id in [sheet, group, layer] {
        let mut d = blank.clone();
        let art = square(d.alloc_id());
        d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(crate::OpacityMask::new(art, true)));
        assert!(!hides(&d, sheet, below), "opacity mask of {id:?}");
        d.node_mut(id).unwrap().extras_mut().mask.as_mut().unwrap().disabled = true;
        assert!(hides(&d, sheet, below), "disabled opacity mask of {id:?}");
    }
    let solid = AppearanceItem::Fill(crate::FillLayer::new(blank.node(sheet).unwrap().appearance.fill_paint()));
    d.node_mut(sheet).unwrap().appearance.insert_item(0, solid);
    assert!(hides(&d, sheet, below), "an opaque fill in the same object");

    // A gradient fill whose last stop has `opacity`, and a gradient mesh whose first point has.
    let with_gradient = |opacity| {
        let mut gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
        gradient.gradient.stops.last_mut().unwrap().opacity = opacity;
        let mut d = blank.clone();
        d.node_mut(sheet).unwrap().appearance.fill_mut().unwrap().paint = Paint::Gradient(Box::new(gradient));
        d
    };
    let with_mesh = |opacity| {
        let mut mesh = crate::GradientMesh::from_surface(2, 2, &|u, v| Point::new(u * 100.0, v * 100.0), &|_, _| Color::BLACK);
        mesh.points.first_mut().unwrap().opacity = opacity;
        let mut d = blank.clone();
        d.node_mut(sheet).unwrap().kind = NodeKind::Mesh(mesh);
        d
    };
    assert!(hides(&with_gradient(1.0), sheet, below), "an opaque gradient");
    assert!(!hides(&with_gradient(0.0), sheet, below), "a gradient that fades out");
    assert!(hides(&with_mesh(1.0), sheet, below), "an opaque gradient mesh");
    assert!(!hides(&with_mesh(0.0), sheet, below), "a gradient mesh that fades out");
    // The points of a freeform gradient count, not the stops it was made from.
    for (stop, point) in [(0.0, 1.0), (1.0, 0.0)] {
        let mut d = with_gradient(stop);
        let Paint::Gradient(g) = &mut d.node_mut(sheet).unwrap().appearance.fill_mut().unwrap().paint else { panic!("a gradient") };
        g.gradient.kind = vectorcraft_color::GradientKind::Freeform;
        let faded = vectorcraft_color::FreeformPoint { opacity: point, ..vectorcraft_color::FreeformPoint::new(p, Color::BLACK) };
        g.freeform = Some(vectorcraft_color::Freeform { points: vec![faded], ..Default::default() });
        assert_eq!(hides(&d, sheet, below), point == 1.0, "a freeform point at {point}");
    }

    let mut d = blank.clone();
    if let NodeKind::Layer { template, .. } = &mut d.node_mut(layer).unwrap().kind {
        *template = true;
    }
    assert!(hides(&d, sheet, below), "a template layer");
    let hidden = HitOptions { hide_templates: true, ..SELECTING };
    assert_eq!(hit_test_hiding_art(&d, below, p, hidden, &|id| id == below).map(|h| h.leaf), None, "a hidden template layer");
    assert!(!still_hides(&d, sheet, below, p, hidden));

    // Both squares in one group.
    let mut d = blank.clone();
    let (held, over) = (d.alloc_id(), d.alloc_id());
    let both = d.alloc_id();
    d.insert(Some(layer), 1, Node::group(both, vec![Arc::new(square(held)), Arc::new(square(over))])).unwrap();
    for id in [both, layer] {
        d.node_mut(id).unwrap().opacity = 0.5;
        assert!(hides(&d, over, held), "{id:?} fades both");
        d.node_mut(id).unwrap().opacity = 1.0;
    }
}

/// The art of an opacity mask that is being edited is drawn apart from a knockout page, so a translucent
/// object of it does not erase the page's art below it. On the page it does.
#[test]
fn the_art_of_an_edited_mask_erases_nothing_on_a_knockout_page() {
    let mut d = Document::new(200.0, 200.0);
    let page = d.layers[0].id;
    let [under, over, mask] = std::array::from_fn(|_| d.alloc_id());
    let square = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    d.insert(Some(page), 0, square(under)).unwrap();
    d.insert(None, 1, Node::layer(mask, "Mask", crate::LayerColor::Preset(1))).unwrap();
    d.insert(Some(mask), 0, Node { opacity: 0.5, ..square(over) }).unwrap();
    d.page_knockout = true;
    let p = Point::new(50.0, 50.0);
    let hides = |d: &Document| {
        let found = hit_test_hiding_art(d, under, p, SELECTING, &|id| id == under).map(|h| h.leaf);
        (found, still_hides(d, over, under, p, SELECTING))
    };
    assert_eq!(hides(&d), (Some(over), true), "a layer of the page");
    d.mask_edit = Some(crate::MaskEdit { object: under, layer: mask });
    assert_eq!(hides(&d), (None, false), "the layer of the mask");
}

/// In a knockout group each element erases what the elements below it drew, so it hides them whatever
/// its own opacity and blend mode. Its fill's opacity counts, and so does its own where its opacity and
/// mask define its knockout shape. An object below the group still shows through a translucent element.
#[test]
fn an_element_of_a_knockout_group_hides_the_elements_below_it() {
    use crate::Knockout;
    let mut blank = Document::new(200.0, 200.0);
    let layer = blank.layers[0].id;
    let [under, held, inner, over, sub, both] = std::array::from_fn(|_| blank.alloc_id());
    let square = |id| Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art()));
    blank.insert(Some(layer), 0, Node::clone(&square(under))).unwrap();
    let parts = vec![square(held), Arc::new(Node::group(sub, vec![square(inner), square(over)]))];
    blank.insert(Some(layer), 1, Node::group(both, parts)).unwrap();
    let p = Point::new(50.0, 50.0);
    let hides = |d: &Document, below| {
        let found = hit_test_hiding_art(d, below, p, SELECTING, &|id| [under, held, inner].contains(&id)).is_some();
        assert_eq!(still_hides(d, over, below, p, SELECTING), found);
        found
    };
    let with = |knockout, opacity, blend| {
        let mut d = blank.clone();
        d.node_mut(both).unwrap().knockout = knockout;
        let n = d.node_mut(over).unwrap();
        (n.opacity, n.blend) = (opacity, blend);
        d
    };
    for (opacity, blend) in [(0.5, BlendMode::Normal), (0.0, BlendMode::Normal), (1.0, BlendMode::Multiply)] {
        let plain = with(Knockout::Off, opacity, blend);
        assert!(!hides(&plain, inner) && !hides(&plain, held), "no knockout, {opacity} {blend:?}");
        let mut d = with(Knockout::On, opacity, blend);
        assert!(hides(&d, inner), "in the plain group in it, {opacity} {blend:?}");
        assert!(hides(&d, held), "below that plain group, {opacity} {blend:?}");
        assert!(!hides(&d, under), "below the knockout group, {opacity} {blend:?}");
        d.node_mut(sub).unwrap().knockout = Knockout::Off;
        assert!(!hides(&d, inner), "in a group that does not knock out, {opacity} {blend:?}");
    }

    // The page as the knockout group.
    let mut d = with(Knockout::Neutral, 0.5, BlendMode::Normal);
    d.page_knockout = true;
    assert!(hides(&d, inner) && hides(&d, under), "a knockout page");
    d.pattern_edit = Some(crate::PatternEdit { pattern: "Dots".into(), layer, original: None });
    assert!(hides(&d, inner), "without its definition, the layer of a pattern is one of the page");
    d.patterns.push(crate::PatternDef::new("Dots", vec![]));
    assert!(!hides(&d, inner), "a pattern being edited is drawn without the page");
    d.pattern_edit = None;
    d.mask_edit = Some(crate::MaskEdit { object: under, layer });
    assert!(!hides(&d, inner), "the art of a mask being edited is drawn apart from the page");

    let mut d = with(Knockout::On, 0.5, BlendMode::Normal);
    d.node_mut(over).unwrap().knockout_shape = true;
    assert!(!hides(&d, inner), "the opacity defines the knockout shape");
    let mut d = with(Knockout::On, 1.0, BlendMode::Multiply);
    d.node_mut(over).unwrap().knockout_shape = true;
    assert!(hides(&d, inner), "the blend mode does not");
    let art = square(d.alloc_id());
    let mask = crate::OpacityMask { art, clip: true, invert: false, disabled: false, linked: true };
    d.node_mut(over).unwrap().extras_mut().mask = Some(Box::new(mask));
    assert!(!hides(&d, inner), "the mask defines the knockout shape");
    d.node_mut(over).unwrap().blend = BlendMode::Normal;
    assert!(!hides(&d, inner), "also in Normal mode");
    d.node_mut(over).unwrap().knockout_shape = false;
    assert!(hides(&d, inner), "the mask does not define the knockout shape");
    assert!(!hides(&d, under), "below the group the mask shows it");

    let mut d = with(Knockout::On, 1.0, BlendMode::Normal);
    let fill = |d: &mut Document, opacity, blend| {
        let fill = d.node_mut(over).unwrap().appearance.fill_mut().unwrap();
        (fill.opacity, fill.blend) = (opacity, blend);
    };
    fill(&mut d, 0.5, BlendMode::Normal);
    assert!(!hides(&d, inner), "a translucent fill erases half");
    fill(&mut d, 1.0, BlendMode::Multiply);
    assert!(hides(&d, inner), "a fill that multiplies erases by its coverage");
    assert!(!hides(&d, under), "and shows what is below the group");
}

/// Inside an element of a knockout group, a member erases by its opacity and mask, whatever its blend
/// mode. In the element that holds the object below too, blend modes count as anywhere else.
#[test]
fn a_member_of_a_knockout_element_hides_whatever_its_blend_mode() {
    use crate::Knockout;
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let [low, held, member, element, both] = std::array::from_fn(|_| d.alloc_id());
    let square = |id| Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art()));
    let mut faded = Node::group(element, vec![square(held), square(member)]);
    faded.opacity = 0.5;
    let mut knockout = Node::group(both, vec![square(low), Arc::new(faded)]);
    knockout.knockout = Knockout::On;
    d.insert(Some(layer), 0, knockout).unwrap();
    d.node_mut(element).unwrap().knockout = Knockout::Off;
    d.node_mut(member).unwrap().blend = BlendMode::Multiply;
    let p = Point::new(50.0, 50.0);
    let hides = |d: &Document, below| {
        let found = hit_test_hiding_art(d, below, p, SELECTING, &|id| [low, held].contains(&id)).is_some();
        assert_eq!(still_hides(d, member, below, p, SELECTING), found);
        found
    };
    assert!(hides(&d, low), "the member erases what is below its group");
    assert!(!hides(&d, held), "and multiplies with what is in its group");
    // A geometry effect of the knockout group that draws its art twice, once in its own place.
    set_drawn_art(shifted_art);
    let mut copied = d.clone();
    copied.node_mut(both).unwrap().appearance.effects.push(effect("test.copy"));
    let hit = |below| hit_test_hiding_art(&copied, below, p, SELECTING, &|id| [low, held].contains(&id)).map(|h| h.leaf);
    assert_eq!(hit(low), Some(member), "the art of the group's effect erases it too");
    assert_eq!(hit(held), None);
    let mut plain = d.clone();
    plain.node_mut(both).unwrap().knockout = Knockout::Off;
    assert!(!hides(&plain, low), "no knockout");
    let mut masked = d.clone();
    let art = Node::clone(&square(masked.alloc_id()));
    masked.node_mut(member).unwrap().extras_mut().mask = Some(Box::new(crate::OpacityMask::new(art, true)));
    assert!(!hides(&masked, low), "a mask in the element shows what is below");
    d.node_mut(member).unwrap().opacity = 0.5;
    assert!(!hides(&d, low), "a translucent member erases half");
}

/// An image counts as hiding art, also where its layer or a layer around that one dims its images: it
/// is drawn under white, which hides what is below it as much.
#[test]
fn a_dimmed_image_is_hiding_art() {
    let mut d = Document::new(200.0, 200.0);
    let below = d.alloc_id();
    let square = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    d.insert(Some(d.layers[0].id), 0, square(below)).unwrap();
    let outer = d.add_layer(Some("Outer"));
    let (inner, image) = (d.alloc_id(), d.alloc_id());
    let xf = Affine::IDENTITY;
    d.images.insert("k".into(), ImageBlob::new("image/png", vec![1]));
    let im = crate::ImageObject { key: "k".into(), width: 100, height: 100, xf, link: None, placement: Default::default(), pixels: None };
    let mut sublayer = d.node(outer).unwrap().clone();
    sublayer.id = inner;
    d.insert(Some(outer), 0, sublayer).unwrap();
    d.insert(Some(inner), 0, Node::new(image, NodeKind::Image(Box::new(im)))).unwrap();
    let dim = |d: &mut Document, id, percent| {
        if let NodeKind::Layer { dim_images, .. } = &mut d.node_mut(id).unwrap().kind {
            *dim_images = percent;
        }
    };
    let p = Point::new(50.0, 50.0);
    let hides = |d: &Document, id| {
        let found = hit_test_hiding_art(d, below, p, SELECTING, &|id| id == below).is_some();
        assert_eq!(still_hides(d, id, below, p, SELECTING), found);
        found
    };
    assert!(hides(&d, image));
    for layer in [inner, outer] {
        dim(&mut d, layer, Some(100));
        assert!(hides(&d, image), "shown at 100% by {layer:?}");
        dim(&mut d, layer, Some(50));
        assert!(hides(&d, image), "dimmed by {layer:?}");
        dim(&mut d, layer, None);
    }
}

/// An image covers what is below it only while it has pixels to show: not with no pixels in the
/// document, nor with ones that do not decode. Pixels that the image holds itself count too, and a fill
/// that its effects draw past its frame covers either way.
#[test]
fn an_image_without_pixels_hides_nothing() {
    set_image_paint(painted_far_away);
    set_image_decodes(|blob| blob.bytes.as_slice() != b"cut short", || 0);
    let blob = |bytes: &[u8]| ImageBlob::new("image/png", bytes.to_vec());
    let mut d = Document::new(200.0, 200.0);
    let below = d.alloc_id();
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    d.insert(Some(d.layers[0].id), 0, Node::path(below, square, Appearance::default_art())).unwrap();
    let image = d.alloc_id();
    let xf = Affine::IDENTITY;
    let im = |key: &str| crate::ImageObject { key: key.into(), width: 100, height: 100, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(d.layers[0].id), 1, Node::new(image, NodeKind::Image(Box::new(im("k"))))).unwrap();
    let covers = |d: &Document, p| {
        let found = hit_test_hiding_art(d, below, p, SELECTING, &|id| id == below).is_some();
        assert_eq!(still_hides(d, image, below, p, SELECTING), found);
        assert_eq!(hit_test_covering_art(d, p, SELECTING).is_some_and(|h| h.leaf == image), found);
        found
    };
    let p = Point::new(50.0, 50.0);
    assert!(!covers(&d, p), "no pixels");
    d.images.insert("k".into(), blob(b"cut short"));
    assert!(!covers(&d, p), "pixels that do not decode");
    d.images.insert("k".into(), blob(b"whole"));
    assert!(covers(&d, p), "pixels in the document");
    d.images.clear();
    if let NodeKind::Image(im) = &mut d.node_mut(image).unwrap().kind {
        im.pixels = Some(Arc::new(blob(b"whole")));
    }
    assert!(covers(&d, p), "pixels of its own");

    d.node_mut(image).unwrap().kind = NodeKind::Image(Box::new(im("FillAndStrokeFrame")));
    assert!(covers(&d, Point::new(110.0, 50.0)), "a fill past the frame of an image without pixels");
}

/// A mesh-warped image covers what is below its pieces, cut by clipping paths or by opacity masks. Where
/// the warp folds its lower left corner in, it covers nothing, though the frame of a piece reaches there.
#[test]
fn a_warped_image_hides_what_is_below_its_pieces() {
    let xf = Affine::scale(10.0);
    let im = crate::ImageObject { key: "k".into(), width: 10, height: 10, xf, link: None, placement: Default::default(), pixels: None };
    let fold = |p: Point| if p.x < 1.0 && p.y > 99.0 { Point::new(40.0, 60.0) } else { p };
    for masked in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        d.images.insert("k".into(), ImageBlob::new("image/png", vec![1]));
        let (below, image) = (d.alloc_id(), d.alloc_id());
        d.insert(Some(layer), 0, Node::path(below, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art())).unwrap();
        let flat = Node::new(image, NodeKind::Image(Box::new(im.clone())));
        d.insert(Some(layer), 1, crate::live::mesh_warp_image(&flat, &im, &fold, 1, false, masked)).unwrap();
        let hides = |x, y| hit_test_hiding_art(&d, below, Point::new(x, y), SELECTING, &|id| id == below).is_some();
        assert!(hides(70.0, 30.0), "the upper piece, masked {masked}");
        assert!(hides(40.0, 50.0), "the folded piece, masked {masked}");
        assert!(!hides(30.0, 50.0), "just past the folded edge, masked {masked}");
        assert!(!hides(10.0, 90.0), "past the fold, masked {masked}");
        if !masked {
            // An opacity mask added to each piece shows what is below it.
            let dark = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
            let NodeKind::Group { children, .. } = &mut d.node_mut(image).unwrap().kind else { panic!("the pieces are in a group") };
            for piece in children {
                Arc::make_mut(piece).extras_mut().mask = Some(Box::new(crate::OpacityMask::new(dark.clone(), true)));
            }
            assert!(hit_test_hiding_art(&d, below, Point::new(70.0, 30.0), SELECTING, &|id| id == below).is_none(), "a mask added to the pieces");
        }
    }
}

/// The canvas draws a template layer filled whatever its Preview option and that of a layer around it,
/// so its art covers what is below it. Another layer whose Preview is off is drawn in outline and
/// covers nothing. A plain click still takes the template layer's art in outline.
#[test]
fn a_template_layer_without_preview_hides_what_is_below_it() {
    let mut d = Document::new(200.0, 200.0);
    let below = d.alloc_id();
    let square = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    d.insert(Some(d.layers[0].id), 0, square(below)).unwrap();
    let outer = d.add_layer(Some("Outer"));
    let (inner, sheet) = (d.alloc_id(), d.alloc_id());
    let mut sublayer = d.node(outer).unwrap().clone();
    sublayer.id = inner;
    d.insert(Some(outer), 0, sublayer).unwrap();
    d.insert(Some(inner), 0, square(sheet)).unwrap();
    let with = |options: [(NodeId, bool, bool); 2]| {
        let mut d = d.clone();
        for (id, show, as_template) in options {
            if let NodeKind::Layer { preview, template, .. } = &mut d.node_mut(id).unwrap().kind {
                (*preview, *template) = (show, as_template);
            }
        }
        d
    };
    let p = Point::new(50.0, 50.0);
    let hides = |d: &Document, opt| {
        let found = hit_test_hiding_art(d, below, p, opt, &|id| id == below).is_some();
        assert_eq!(still_hides(d, sheet, below, p, opt), found);
        assert_eq!(hit_test_covering_art(d, p, opt).is_some_and(|h| h.leaf == sheet), found);
        found
    };
    let sub = with([(outer, true, false), (inner, false, true)]);
    assert!(hides(&sub, SELECTING), "a template sublayer");
    assert!(!hides(&sub, HitOptions { hide_templates: true, ..SELECTING }), "a hidden template sublayer");
    assert_eq!(hit_test_visible(&sub, p, SELECTING).map(|h| h.leaf), Some(below), "a click takes its art in outline");
    assert!(hides(&with([(outer, false, true), (inner, true, false)]), SELECTING), "a template layer");
    assert!(hides(&with([(outer, false, false), (inner, false, true)]), SELECTING), "a template sublayer of a layer in outline");
    assert!(!hides(&with([(outer, true, false), (inner, false, false)]), SELECTING), "a sublayer in outline");
    assert!(!hides(&with([(outer, false, true), (inner, false, false)]), SELECTING), "a sublayer in outline of a template layer");
}

/// Whether art hides another point is told from that art alone: by its fill, inside the masks that
/// hold it.
#[test]
fn still_hides_follows_the_fill_and_its_masks() {
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let (clip, sheet) = (d.alloc_id(), d.alloc_id());
    let bottom = d.add_layer(Some("Bottom"));
    let below = d.alloc_id();
    d.insert(Some(bottom), 0, Node::path(below, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art())).unwrap();
    let mut mask = Node::path(clip, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut mask.kind {
        *clipping = true;
    }
    d.insert(Some(layer), 0, mask).unwrap();
    d.insert(Some(layer), 1, Node::path(sheet, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 80.0)), Appearance::default_art())).unwrap();
    let points = [Point::new(20.0, 20.0), Point::new(70.0, 20.0), Point::new(20.0, 90.0)];
    let hides = |d: &Document| points.map(|p| still_hides(d, sheet, below, p, SELECTING));
    assert_eq!(hides(&d), [true, true, false]);
    d.node_mut(layer).unwrap().set_clips(true);
    assert_eq!(hides(&d), [true, false, false], "a mask cuts it");
    assert!(!still_hides(&d, sheet, below, points[0], HitOptions { outline: true, ..SELECTING }));
}

/// A click reaches an object under any number of others, not one it misses, nor a locked one.
#[test]
fn click_reaches_an_object_under_others() {
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let (group, low) = (d.alloc_id(), d.alloc_id());
    let sheet = |id, x| Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), Appearance::default_art());
    d.insert(Some(layer), 0, Node::group(group, vec![Arc::new(sheet(low, 0.0))])).unwrap();
    let mut beside = low;
    for i in 1..=300 {
        beside = d.alloc_id();
        d.insert(Some(layer), i, sheet(beside, 20.0)).unwrap();
    }
    let p = Point::new(30.0, 25.0);
    assert!(click_reaches(&d, low, p, SELECTING) && click_reaches(&d, beside, p, SELECTING));
    assert!(!click_reaches(&d, beside, Point::new(10.0, 25.0), SELECTING), "the click misses it");
    d.node_mut(group).unwrap().locked = true;
    assert!(!click_reaches(&d, low, p, SELECTING), "in a locked group");
}

#[test]
fn hit_covering_art_finds_locked_paint_in_front_of_editable_art() {
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let back = d.alloc_id();
    let front = d.alloc_id();
    let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
    d.insert(Some(layer), 0, Node::path(back, shapes::rectangle(frame), Appearance::default_art())).unwrap();
    let mut locked = Node::path(front, shapes::rectangle(frame), Appearance::default_art());
    locked.locked = true;
    d.insert(Some(layer), 1, locked).unwrap();

    let p = frame.center();
    let opt = HitOptions { path_only: true, ..SELECTING };
    assert_eq!(hit_test_covering_art(&d, p, opt).map(|h| h.leaf), Some(front));
    assert_eq!(hit_test_fill(&d, p, SELECTING).map(|h| h.leaf), Some(back));
    d.node_mut(front).unwrap().opacity = 0.0;
    assert_eq!(hit_test_covering_art(&d, p, opt).map(|h| h.leaf), Some(back));
}

#[test]
fn hit_covering_art_checks_symbol_ancestors_before_falling_through() {
    set_image_paint(painted_far_away);
    set_instance_reshapes(reshapes_when_painted);
    let mut d = Document::new(400.0, 200.0);
    let layer = d.layers[0].id;
    let instance = d.alloc_id();
    let frame = Rect::new(300.0, 0.0, 320.0, 20.0);
    let mut art = Node::group(NodeId(0), vec![Arc::new(Node::path(NodeId(1), shapes::rectangle(frame), Appearance::default_art()))]);
    art.opacity = 0.25;
    let symbol = "FillAndStrokeSymbol".to_string();
    d.symbols.push(crate::Symbol { dynamic: false, name: symbol.clone(), art: Arc::new(art) });
    let node = Node::new(instance, NodeKind::SymbolInstance { symbol, xf: craft_geom::Affine::IDENTITY });
    d.insert(Some(layer), 0, node).unwrap();
    let p = frame.center();
    let cover = |d: &Document| hit_test_covering_art(d, p, SELECTING).map(|h| h.leaf);
    assert_eq!(cover(&d), Some(instance));

    Arc::make_mut(&mut d.symbols[0].art).opacity = 0.0;
    assert_eq!(hit_test_fill(&d, p, SELECTING).map(|h| h.leaf), Some(instance), "ordinary picking retains the symbol fill");
    assert_eq!(cover(&d), None, "the flattened fill cannot restore coverage");

    let reshaped = painted_instance_of(&mut d, "FillAndStrokeSymbol");
    let id = reshaped.id;
    d.insert(Some(layer), 1, Arc::unwrap_or_clone(reshaped)).unwrap();
    assert_eq!(cover(&d), None, "the row-effect walk also respects ancestor opacity");
    Arc::make_mut(&mut d.symbols[0].art).opacity = 0.25;
    assert_eq!(cover(&d), Some(id), "paint from the front instance covers the point");
}

/// Shapes that a symbol instance's fill effect draws past its walked art, such as a reshaped live
/// object, cover a point unless an object in the art, or in a symbol it places, is transparent.
#[test]
fn hit_covering_art_tests_painted_instance_shapes_past_the_walked_art() {
    set_image_paint(painted_far_away);
    set_instance_reshapes(reshapes_when_painted);
    let mut d = Document::new(400.0, 200.0);
    let layer = d.layers[0].id;
    let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    d.symbols.push(crate::Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(square.clone()) });
    let inner = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: craft_geom::Affine::IDENTITY });
    let art = Node::group(NodeId(2), vec![Arc::new(square), Arc::new(inner)]);
    d.symbols.push(crate::Symbol { dynamic: false, name: "Painted cover".into(), art: Arc::new(art) });
    let instance = painted_instance_of(&mut d, "Painted cover");
    let id = instance.id;
    d.insert(Some(layer), 0, Arc::unwrap_or_clone(instance)).unwrap();
    let p = Point::new(310.0, 10.0);
    let cover = |d: &Document| hit_test_covering_art(d, p, SELECTING).map(|h| h.leaf);

    assert_eq!(cover(&d), Some(id), "the painted shape past the art covers the point");
    Arc::make_mut(&mut d.symbols[0].art).opacity = 0.0;
    assert_eq!(cover(&d), None, "a transparent object in a nested symbol");
    Arc::make_mut(&mut d.symbols[0].art).opacity = 1.0;
    let hide_square = |d: &mut Document, hide: bool| {
        Arc::make_mut(&mut Arc::make_mut(&mut d.symbols[1].art).children_mut().unwrap()[0]).visible = !hide;
    };
    hide_square(&mut d, true);
    assert_eq!(cover(&d), None, "a hidden object in the art");
    hide_square(&mut d, false);
    Arc::make_mut(&mut d.symbols[1].art).visible = false;
    assert_eq!(cover(&d), Some(id), "an instance draws its symbol's art whatever the root's visibility");
    Arc::make_mut(&mut d.symbols[1].art).visible = true;

    // A second instance of the same symbol is looked into with its own overrides.
    let mut faded = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: craft_geom::Affine::IDENTITY });
    faded.extras_mut().symbol_overrides = vec![crate::SymbolOverride { opacity: Some(0.0), ..Default::default() }];
    Arc::make_mut(&mut d.symbols[1].art).children_mut().unwrap().push(Arc::new(faded));
    assert_eq!(cover(&d), None, "an override that makes a second instance transparent");
    Arc::make_mut(&mut d.symbols[1].art).children_mut().unwrap().pop();
    assert_eq!(cover(&d), Some(id));

    // Art too large to look through is treated as hiding something.
    let many =
        (0..4100u64).map(|i| Arc::new(Node::path(NodeId(10 + i), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art())));
    Arc::make_mut(&mut d.symbols[1].art).children_mut().unwrap().extend(many);
    assert_eq!(cover(&d), None, "art past the scan limit");
}

#[test]
fn hit_covering_art_keeps_type_frame_fill_in_type_path_only_mode() {
    use crate::{CharStyle, TextKind, TextObject};

    let mut d = Document::new(400.0, 400.0);
    let frame = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0));
    let mut t = TextObject::point(Point::new(100.0, 100.0), "", CharStyle::default());
    t.kind = TextKind::Area { frame };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let frame = t.type_path_outline().unwrap().bounds().unwrap();
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let opt = HitOptions { type_path_only: true, ..SELECTING };

    assert_eq!(hit_test_covering_art(&d, frame.center(), opt).map(|h| h.leaf), Some(id));
    assert_eq!(hit_test(&d, frame.center(), opt).map(|h| h.leaf), None, "ordinary picking uses the edge");
    let outside = Point::new(frame.x1 + 4.0, frame.y1 + 4.0);
    assert_eq!(hit_test_covering_art(&d, outside, opt).map(|h| h.leaf), None);
}

#[test]
fn hit_covering_art_uses_the_affine_image_frame_without_tolerance() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    // Shear a 40 pt square so its left edge runs from (20, 20) to (60, 60).
    let xf = craft_geom::Affine::new([1.0, 0.0, 1.0, 1.0, 20.0, 20.0]);
    let im = crate::ImageObject { key: "sheared".into(), width: 40, height: 40, xf, link: None, placement: Default::default(), pixels: None };
    d.images.insert("sheared".into(), ImageBlob::new("image/png", vec![1]));
    d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    let opt = HitOptions::default();
    let cover = |d: &Document, p| hit_test_covering_art(d, p, opt).map(|h| h.leaf);
    let inside = Point::new(60.0, 40.0);
    let corner = Point::new(25.0, 55.0);
    let near_edge = Point::new(39.0, 40.0);
    assert_eq!(cover(&d, inside), Some(id), "inside the sheared frame");
    assert_eq!([cover(&d, corner), cover(&d, near_edge)], [None, None], "empty corner and just outside the edge");
    assert_eq!(hit_test(&d, corner, opt).map(|h| h.leaf), Some(id), "ordinary clicks still use the bounds");
    d.node_mut(id).unwrap().opacity = 0.0;
    assert_eq!(cover(&d, inside), None, "zero object opacity also applies to intrinsic image frames");
}

#[test]
fn hit_covering_art_finds_image_effect_fills_beyond_the_frame() {
    set_image_paint(painted_far_away);
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let im = crate::ImageObject {
        key: "FillAndStrokeFrame".into(),
        width: 100,
        height: 100,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    let opt = HitOptions::default();
    let fill = Point::new(110.0, 50.0);
    let stroke = Point::new(140.0, 50.0);
    assert_eq!(hit_test_covering_art(&d, fill, opt).map(|h| (h.leaf, h.kind)), Some((id, HitKind::Fill)));
    assert!(hit_test_covering_art(&d, stroke, opt).is_none(), "the stroke alone does not cover the point");
    d.node_mut(id).unwrap().appearance = Appearance::default_art().into();
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().opacity = 0.0;
    assert_eq!(hit_test_fill(&d, fill, opt).map(|h| h.leaf), Some(id));
    assert_eq!(hit_test_covering_art(&d, fill, opt).map(|h| h.leaf), None, "a transparent image fill does not cover outside the frame");

    // A path below the image: a gradient fill of the image hides it, but not one that fades out.
    let below = d.alloc_id();
    d.insert(Some(l), 0, Node::path(below, shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 150.0)), Appearance::default_art())).unwrap();
    for (opacity, hides) in [(1.0, true), (0.0, false)] {
        let mut gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
        gradient.gradient.stops.last_mut().unwrap().opacity = opacity;
        let row = d.node_mut(id).unwrap().appearance.fill_mut().unwrap();
        (row.opacity, row.paint) = (1.0, Paint::Gradient(Box::new(gradient)));
        assert_eq!(hit_test_hiding_art(&d, below, fill, opt, &|id| id == below).is_some(), hides, "a last stop at {opacity}");
    }
}

/// #6437: in outline mode an image is drawn as its frame and a gradient mesh as its mesh lines,
/// so a click inside them, on the outline of a path behind, picks that path, and a click on the
/// frame or a mesh line picks the image or the mesh. In Preview they cover the path as before,
/// and an image whose pixels show in outline mode (Show Images in Outline Mode) still does.
#[test]
fn outline_mode_picks_paths_through_images_and_meshes() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let (path, image, under, mesh) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 0, Node::path(path, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::default_art())).unwrap();
    let xf = craft_geom::Affine::translate((10.0, 10.0));
    let im = crate::ImageObject { key: "k".into(), width: 80, height: 80, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(l), 1, Node::new(image, NodeKind::Image(Box::new(im)))).unwrap();
    d.insert(Some(l), 2, Node::path(under, shapes::rectangle(Rect::new(120.0, 120.0, 160.0, 160.0)), Appearance::default_art())).unwrap();
    let area = shapes::rectangle(Rect::new(110.0, 110.0, 190.0, 190.0));
    let m = crate::GradientMesh::for_path_with(&area, 2, 2, &|_| (Color::BLACK, 1.0)).unwrap();
    d.insert(Some(l), 3, Node::new(mesh, NodeKind::Mesh(m))).unwrap();
    let outline = HitOptions { outline: true, ..Default::default() };
    let hit = |d: &Document, p: Point, opt| hit_test(d, p, opt).map(|h| h.leaf);
    // The image: the path's edge and the inside, then the frame.
    let (path_edge, inside, frame) = (Point::new(20.5, 40.0), Point::new(80.0, 80.0), Point::new(89.5, 50.0));
    assert_eq!(hit(&d, path_edge, HitOptions::default()), Some(image), "Preview: the image covers the path");
    assert_eq!(hit(&d, inside, HitOptions::default()), Some(image));
    assert_eq!(hit(&d, path_edge, outline), Some(path), "outline: the path through the image");
    assert_eq!(hit(&d, inside, outline), None, "outline: not inside the image");
    assert_eq!(hit(&d, frame, outline), Some(image), "outline: the image's frame");
    // The mesh: the path's edge and the inside, then its edge and a mesh line inside it.
    let (under_edge, inside, edge, line) = (Point::new(120.5, 130.0), Point::new(130.0, 170.0), Point::new(189.5, 130.0), Point::new(150.0, 170.0));
    assert_eq!(hit(&d, under_edge, HitOptions::default()), Some(mesh), "Preview: the mesh covers the path");
    assert_eq!(hit(&d, inside, HitOptions::default()), Some(mesh));
    assert_eq!(hit(&d, under_edge, outline), Some(under), "outline: the path through the mesh");
    assert_eq!(hit(&d, inside, outline), None, "outline: not between the mesh lines");
    assert_eq!(hit(&d, edge, outline), Some(mesh), "outline: the mesh's edge");
    assert_eq!(hit(&d, line, outline), Some(mesh), "outline: a mesh line");
    // Show Images in Outline Mode: the image's pixels are drawn, and it covers the path again.
    d.setup.outline_images = true;
    assert_eq!(hit(&d, path_edge, outline), Some(image));
}

/// Type Object Selection by Path Only: point type is picked on its baseline, area type on its
/// frame and type on a path on its path, no longer anywhere in its bounds.
#[test]
fn type_path_only_picks_type_on_its_path() {
    use crate::{CharStyle, TextKind, TextObject};
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mut add = |t: TextObject| {
        let id = d.alloc_id();
        d.insert(Some(l), 9, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        id
    };
    // Point type at (10, 100), 20 pt: its glyphs rise above the baseline, its layout is 60 wide.
    let mut point = TextObject::point(Point::new(10.0, 100.0), "Hello", CharStyle { size: 20.0, ..CharStyle::default() });
    point.cached_bounds = Some(Rect::new(0.0, -16.0, 60.0, 4.0));
    let point = add(point);
    let mut area = TextObject::point(Point::new(200.0, 200.0), "Area", CharStyle::default());
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)) };
    let area = add(area);
    let mut on_path = TextObject::point(Point::new(10.0, 300.0), "Path", CharStyle::default());
    on_path.kind = TextKind::OnPath { path: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 40.0)), start: 0.0, end: None };
    let on_path = add(on_path);
    let path_only = HitOptions { type_path_only: true, ..Default::default() };
    let hit = |p: Point, opt: HitOptions| hit_test(&d, p, opt).map(|h| (h.leaf, h.kind));
    // Off: anywhere in the bounds.
    assert_eq!(hit(Point::new(40.0, 90.0), HitOptions::default()), Some((point, HitKind::Bounds)));
    assert_eq!(hit(Point::new(250.0, 225.0), HitOptions::default()), Some((area, HitKind::Bounds)));
    assert_eq!(hit(Point::new(60.0, 320.0), HitOptions::default()), Some((on_path, HitKind::Bounds)));
    // On: the glyphs and the inside of the frame or path no longer pick the type.
    assert_eq!(hit(Point::new(40.0, 90.0), path_only), None, "point type: among its glyphs");
    assert_eq!(hit(Point::new(250.0, 225.0), path_only), None, "area type: inside its frame");
    assert_eq!(hit(Point::new(60.0, 320.0), path_only), None, "type on a path: inside its path");
    // The baseline (within the tolerance, across the layout's width), frame and path do.
    assert_eq!(hit(Point::new(40.0, 101.5), path_only), Some((point, HitKind::Outline)), "point type: its baseline");
    assert_eq!(hit(Point::new(75.0, 100.0), path_only), None, "point type: past the end of its layout");
    assert_eq!(hit(Point::new(250.0, 200.5), path_only), Some((area, HitKind::Outline)), "area type: its frame");
    assert_eq!(hit(Point::new(60.0, 339.5), path_only), Some((on_path, HitKind::Outline)), "type on a path: its path");
}

/// Area type is hit on its frame's edge and where its lines are laid out, not in the empty rest of
/// its frame: a click there reaches the art behind, in Preview and in Outline mode (#7274). The
/// Type tool still finds the type anywhere inside its frame.
#[test]
fn area_type_passes_clicks_through_its_empty_frame() {
    use crate::{CharStyle, TextKind, TextObject};
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    // A filled square behind the type, its edge at x = 150 inside the frame.
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(150.0, 150.0, 350.0, 350.0)), Appearance::default_art());
    let square_id = square.id;
    d.insert(Some(l), 9, square).unwrap();
    // Area type at (100, 100): a 200 × 200 frame with one 80 wide line at its top.
    let mut area = TextObject::point(Point::new(100.0, 100.0), "Area", CharStyle { size: 20.0, ..CharStyle::default() });
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)) };
    area.cached_bounds = Some(Rect::new(0.0, 0.0, 80.0, 24.0));
    area.cached_baselines = vec![(Point::new(0.0, 18.0), Point::new(80.0, 18.0))];
    let area_id = d.alloc_id();
    d.insert(Some(l), 9, Node::new(area_id, NodeKind::Text(Box::new(area)))).unwrap();
    let outline = HitOptions { outline: true, ..Default::default() };
    for (opt, mode) in [(HitOptions::default(), "preview"), (outline, "outline")] {
        let hit = |p: Point| hit_test(&d, p, opt).map(|h| h.leaf);
        assert_eq!(hit(Point::new(140.0, 110.0)), Some(area_id), "{mode}: on the line of type");
        assert_eq!(hit(Point::new(200.0, 100.5)), Some(area_id), "{mode}: on the frame's top edge");
        assert_eq!(hit(Point::new(299.0, 250.0)), Some(area_id), "{mode}: on the frame's right edge");
        assert_eq!(hit(Point::new(220.0, 130.0)), None, "{mode}: the empty frame, nothing behind");
        assert_eq!(hit(Point::new(120.0, 250.0)), None, "{mode}: the empty frame, nothing behind");
        assert_eq!(hit(Point::new(150.0, 250.0)), Some(square_id), "{mode}: the square's edge behind the empty frame");
    }
    assert_eq!(hit_test(&d, Point::new(250.0, 250.0), HitOptions::default()).map(|h| h.leaf), Some(square_id), "the square's fill");
    // The Type tool: anywhere inside the frame.
    let typing = HitOptions { area_type_interior: true, ..Default::default() };
    assert_eq!(hit_test(&d, Point::new(250.0, 250.0), typing).map(|h| h.leaf), Some(area_id), "type tool: inside the frame");
}

/// Area type 200 wide and 100 high, or type on a 200 pt path along its top, placed by `xf`. Its one
/// line is laid out 20 above that edge and 80 wide, and its letters are 4 to 60 across.
fn type_with_letters_outside(on_path: bool, xf: craft_geom::Affine) -> crate::TextObject {
    let mut t = crate::TextObject::point(Point::ZERO, "Tall", crate::CharStyle { size: 20.0, ..Default::default() });
    t.kind = if on_path {
        let line = BezPath::from_vec(vec![craft_geom::PathEl::MoveTo(Point::ZERO), craft_geom::PathEl::LineTo(Point::new(200.0, 0.0))]);
        crate::TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None }
    } else {
        crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)) }
    };
    t.xf = xf;
    let lines = Rect::new(0.0, -20.0, 80.0, 20.0);
    t.cached_bounds = Some(lines);
    t.cached_ink = Some((lines, Some(Rect::new(4.0, -20.0, 60.0, 16.0))));
    t
}

/// A document with `t` inside a group.
fn doc_with_grouped_type(t: crate::TextObject) -> (Document, NodeId) {
    let mut d = Document::new(400.0, 400.0);
    let (id, group) = (d.alloc_id(), d.alloc_id());
    let text = Node::new(id, NodeKind::Text(Box::new(t)));
    d.insert(Some(d.layers[0].id), 0, Node::group(group, vec![Arc::new(text)])).unwrap();
    (d, id)
}

/// Letters that stand out of area type's frame, or away from the path of type on a path, take
/// clicks, marquees and drags along a path as the letters inside the frame do, also in turned type.
/// The blank rest of their line outside the frame takes none, and with Type Object Selection by
/// Path Only the letters take none either.
#[test]
fn letters_outside_the_frame_or_away_from_the_path_are_picked() {
    use craft_geom::Affine;
    let moved = Affine::translate((200.0, 200.0));
    for on_path in [false, true] {
        for xf in [moved, moved * Affine::rotate(std::f64::consts::FRAC_PI_2)] {
            let case = format!("on a path: {on_path}, {xf:?}");
            let (d, id) = doc_with_grouped_type(type_with_letters_outside(on_path, xf));
            let (letters, blank, above) = (xf * Point::new(30.0, -14.0), xf * Point::new(70.0, -14.0), xf * Point::new(30.0, -30.0));
            let path_only = HitOptions { type_path_only: true, ..Default::default() };
            for outline in [false, true] {
                let hit = |p| hit_test(&d, p, HitOptions { outline, ..Default::default() }).map(|h| (h.leaf, h.kind));
                assert_eq!(hit(letters), Some((id, HitKind::Bounds)), "{case}: on the letters");
                assert_eq!(hit(blank), None, "{case}: past the letters");
                assert_eq!(hit(above), None, "{case}: above the letters");
            }
            assert_eq!(hit_test(&d, letters, path_only).map(|h| h.leaf), None, "{case}: by path only");

            let around = |p: Point| Rect::from_center_size(p, (4.0, 4.0));
            assert_eq!(marquee(&d, around(letters), None, true), [id], "{case}: marquee on the letters");
            assert!(marquee(&d, around(blank), None, true).is_empty(), "{case}: marquee past the letters");
            let drag = [xf * Point::new(20.0, -14.0), xf * Point::new(40.0, -14.0)];
            assert_eq!(touched_by_path(&d, &drag, PathTouchOptions::default()), [id], "{case}: drag over the letters");
            assert!(touched_by_path(&d, &drag, PathTouchOptions { type_path_only: true, ..Default::default() }).is_empty(), "{case}: by path only");
            let drag = [xf * Point::new(68.0, -14.0), xf * Point::new(74.0, -14.0)];
            assert!(touched_by_path(&d, &drag, PathTouchOptions::default()).is_empty(), "{case}: drag past the letters");
        }
    }
}

/// Letters outside the frame or away from the path hide what is below them, as a click there takes
/// the type, also in the art of a symbol. The blank canvas beside and above them hides nothing.
#[test]
fn letters_outside_the_frame_hide_what_is_below_them() {
    let place = craft_geom::Affine::translate((200.0, 200.0));
    for (on_path, in_symbol) in [(false, false), (true, false), (false, true), (true, true)] {
        let type_ = type_with_letters_outside(on_path, place);
        let (mut d, id) = if in_symbol {
            let mut d = Document::new(400.0, 400.0);
            let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(type_))));
            // The instance's box reaches past the letters, up to this square.
            let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(390.0, 150.0, 400.0, 160.0)), Appearance::default_art());
            group_symbol(&mut d, "Type", vec![text, Arc::new(square)]);
            let instance = instance_of(&mut d, "Type");
            let id = instance.id;
            d.insert(Some(d.layers[0].id), 0, (*instance).clone()).unwrap();
            (d, id)
        } else {
            doc_with_grouped_type(type_)
        };
        let below = d.alloc_id();
        let square = Node::path(below, shapes::rectangle(Rect::new(180.0, 160.0, 380.0, 190.0)), Appearance::default_art());
        d.insert(Some(d.layers[0].id), 0, square).unwrap();
        for (at, hides) in [(Point::new(30.0, -14.0), true), (Point::new(70.0, -14.0), false), (Point::new(30.0, -30.0), false)] {
            let found = hit_test_hiding_art(&d, below, place * at, SELECTING, &|n| n == below).map(|h| h.leaf);
            assert_eq!(found, hides.then_some(id), "on a path: {on_path}, in a symbol: {in_symbol}, at {at:?}");
        }
    }
}

/// The quick box of type whose lines stand above its frame holds the strokes that an inline graphic
/// in them paints past the room the line has for it, as it does for a line in the frame.
#[test]
fn the_reach_of_letters_outside_the_frame_holds_the_strokes_of_inline_graphics() {
    let mut d = Document::new(100.0, 100.0);
    d.unknown.insert(crate::SYMBOL_SIZES.into(), serde_json::json!({ "Square": [4.0, 4.0] }));
    let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 6.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), stroke);
    group_symbol(&mut d, "Square", vec![Arc::new(square)]);
    let bounds = d.symbol_art_bounds("Square");
    let style = crate::CharStyle { size: bounds.unwrap().height(), ..Default::default() };
    let mut t = type_with_letters_outside(false, craft_geom::Affine::IDENTITY);
    t.runs = vec![crate::TextRun::inline(crate::InlineArt { bounds, ..crate::InlineArt::new("Square") }, style)];
    let symbols = d.symbol_boxes();
    let past = symbols.inline_outset(&t);
    assert!(past > 2.0, "setup: the stroke paints {past} past the room");
    let reach = Node::new(NodeId(900), NodeKind::Text(Box::new(t))).reach_bounds_with(&symbols).unwrap();
    assert!(reach.y0 <= -20.0 - past + 1e-6, "{reach:?}");
}

/// Ink that stands out of the laid-out lines inside the frame's upright box, here above type turned
/// by 45 degrees, is picked by a click and by a drag along a path.
#[test]
fn ink_past_the_laid_out_lines_is_picked_inside_the_box_of_a_turned_frame() {
    let place = craft_geom::Affine::translate((200.0, 200.0)) * craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_4);
    let mut t = type_with_letters_outside(false, place);
    let (lines, ink) = (Rect::new(0.0, 0.0, 80.0, 20.0), Rect::new(4.0, -26.0, 60.0, 16.0));
    t.cached_bounds = Some(lines);
    t.cached_ink = Some((lines, Some(ink)));
    let (d, id) = doc_with_grouped_type(t);
    let drag = [place * Point::new(40.0, -20.0), place * Point::new(50.0, -20.0)];
    assert!(drag.iter().all(|p| d.node(id).unwrap().geometric_bounds().unwrap().contains(*p)), "setup: inside the frame's box");
    assert_eq!(hit_test(&d, drag[0], HitOptions::default()).map(|h| h.leaf), Some(id));
    assert_eq!(touched_by_path(&d, &drag, PathTouchOptions::default()), [id]);
}

/// Letters above the frames of area type take clicks, marquees and drags along a path in a blend's
/// key and in a Repeat's copies.
#[test]
fn letters_outside_the_frame_are_picked_in_blends_and_repeats() {
    let place = craft_geom::Affine::translate((100.0, 100.0));
    let letters = place * Point::new(30.0, -14.0);
    let text = |id| Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(type_with_letters_outside(false, place)))));
    let mut far = (*text(901)).clone();
    far.transform(craft_geom::Affine::translate((0.0, 200.0)), false);
    let blend = NodeKind::Blend { children: vec![text(900), Arc::new(far)], spec: Default::default() };
    let kind = crate::pattern::RepeatKind::Mirror { angle: 90.0, center: Point::new(320.0, 0.0) };
    let mirror = NodeKind::Repeat(crate::pattern::RepeatSpec { kind, source: vec![text(902)] });
    for (kind, what) in [(blend, "blend"), (mirror, "repeat")] {
        let mut d = Document::new(800.0, 800.0);
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, kind)).unwrap();
        let hit = |p| hit_test(&d, p, HitOptions::default());
        assert!(hit(letters).is_some(), "{what}: on the letters");
        let above = letters - craft_geom::Vec2::new(0.0, 16.0);
        assert!(hit(above).is_none(), "{what}: above them");
        for outline in [false, true] {
            let touched = |p| marquee_in_view(&d, Rect::from_center_size(p, (4.0, 4.0)), None, true, outline, false);
            assert!(!touched(letters).is_empty(), "{what}: marquee on the letters, outline {outline}");
            assert!(touched(above).is_empty(), "{what}: marquee above them, outline {outline}");
        }
        let drag = [letters, letters + craft_geom::Vec2::new(8.0, 0.0)];
        assert!(!touched_by_path(&d, &drag, PathTouchOptions::default()).is_empty(), "{what}: drag over the letters");
    }
}

/// A Repeater that draws its copies larger than the source draws their letters farther above the
/// frames, where they take clicks, also when the Repeater is a blend's key.
#[test]
fn letters_outside_the_frame_are_clicked_in_the_scaled_copies_of_a_repeater() {
    let mut d = Document::new(1000.0, 1000.0);
    let place = craft_geom::Affine::translate((100.0, 100.0));
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(type_with_letters_outside(false, place))));
    let boundary = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(490.0, 490.0, 510.0, 510.0)), Appearance::default());
    // One cell three times the size of the 200 by 100 frame.
    let mut grid = crate::repeater::RepeaterGrid::for_source(Rect::new(0.0, 0.0, 600.0, 300.0));
    grid.clipped = false;
    let kind = crate::pattern::RepeatKind::Repeater(Box::new(grid));
    let spec = crate::pattern::RepeatSpec { kind, source: vec![Arc::new(text), Arc::new(boundary)] };
    let mut placed = vec![];
    for copy in spec.expand(Some(&d)) {
        copy.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                placed.push(t.xf);
            }
        });
    }
    let [copy] = placed[..] else { panic!("one copy: {placed:?}") };
    assert!(copy.as_coeffs()[0] > 2.0, "setup: the copy is larger than the source");
    let repeater = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
    let mut far = repeater.clone();
    far.id = d.alloc_id();
    far.transform(craft_geom::Affine::translate((0.0, 900.0)), false);
    let keys = NodeKind::Blend { children: vec![Arc::new(repeater.clone()), Arc::new(far)], spec: Default::default() };
    let blend = Node::new(d.alloc_id(), keys);
    for (node, what) in [(repeater, "repeater"), (blend, "blend of repeaters")] {
        let mut d = d.clone();
        d.insert(Some(d.layers[0].id), 0, node).unwrap();
        assert!(hit_test(&d, copy * Point::new(30.0, -18.0), HitOptions::default()).is_some(), "{what}: on the letters");
        assert!(hit_test(&d, copy * Point::new(30.0, -30.0), HitOptions::default()).is_none(), "{what}: above them");
    }
}

/// In Outline view the box of the letters above a frame in a symbol's art selects the instance
/// neither by a click nor by a marquee outside the instance's box, where clipped art still reaches.
#[test]
fn a_marquee_on_letters_in_outlined_symbol_art_agrees_with_a_click() {
    let place = craft_geom::Affine::translate((100.0, 100.0));
    let mut d = Document::new(400.0, 400.0);
    let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(type_with_letters_outside(false, place)))));
    let rect = |d: &mut Document, r| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default_art()));
    let mask = rect(&mut d, Rect::new(100.0, 100.0, 120.0, 120.0));
    let clipped = rect(&mut d, Rect::new(90.0, 20.0, 310.0, 190.0));
    let mut clip = Node::group(d.alloc_id(), vec![mask, clipped]);
    clip.set_clips(true);
    group_symbol(&mut d, "Type", vec![Arc::new(clip), text]);
    let instance = instance_of(&mut d, "Type");
    let id = instance.id;
    d.insert(Some(d.layers[0].id), 0, (*instance).clone()).unwrap();

    let around = |p: Point| Rect::from_center_size(p, (4.0, 4.0));
    let (letters, edge) = (place * Point::new(30.0, -14.0), Point::new(200.0, 20.0));
    assert_eq!(marquee_in_view(&d, around(edge), None, true, true, false), [id], "setup: the clipped art is reached");
    assert_eq!(hit_test(&d, letters, HitOptions { outline: true, ..Default::default() }).map(|h| h.leaf), None);
    assert!(marquee_in_view(&d, around(letters), None, true, true, false).is_empty());
}

/// A bar that the ink reaches past the laid-out lines (an underline below the descent, here a bar
/// above them) is picked by a drag along a path as by a click.
#[test]
fn a_drag_over_ink_past_the_laid_out_lines_picks_the_type() {
    let place = craft_geom::Affine::translate((200.0, 200.0));
    let mut t = type_with_letters_outside(false, place);
    t.cached_ink = t.cached_bounds.map(|b| (b, Some(Rect::new(4.0, -26.0, 60.0, 16.0))));
    let (d, id) = doc_with_grouped_type(t);
    let drag = [place * Point::new(20.0, -24.0), place * Point::new(40.0, -24.0)];
    assert_eq!(hit_test(&d, drag[0], HitOptions::default()).map(|h| h.leaf), Some(id));
    assert_eq!(touched_by_path(&d, &drag, PathTouchOptions::default()), [id]);
}

/// The letters outside the frame of type turned by 45 degrees are picked by a marquee on them, not
/// by one in a corner of the upright box around them.
#[test]
fn a_marquee_follows_the_letters_of_turned_type() {
    let place = craft_geom::Affine::translate((200.0, 200.0)) * craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_4);
    let mut t = type_with_letters_outside(false, place);
    let lines = Rect::new(0.0, -120.0, 120.0, 20.0);
    t.cached_bounds = Some(lines);
    t.cached_ink = Some((lines, Some(lines)));
    let (d, id) = doc_with_grouped_type(t);
    let upright = place.transform_rect_bbox(lines);
    let (on, corner) = (place * Point::new(60.0, -100.0), Point::new(upright.x1 - 5.0, upright.y0 + 5.0));
    let around = |p: Point| Rect::from_center_size(p, (4.0, 4.0));
    assert!(!d.node(id).unwrap().geometric_bounds().unwrap().overlaps(around(corner)), "setup: outside the frame's box");
    assert_eq!(marquee(&d, around(on), None, true), [id], "on the letters");
    assert!(marquee(&d, around(corner), None, true).is_empty(), "beside them");
}

/// A contour gradient that paints `distance` past the outline it fills.
fn outward_contour(distance: f64) -> Paint {
    use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};
    let ramp = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let contour = Some(ContourGradient { distance, direction: ContourDirection::Outward, ..Default::default() });
    Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(ramp) }))
}

/// The letters outside a frame take clicks as far as their strokes and contour fills paint. Where the
/// ink was not measured the laid-out line stands for it, and type that draws nothing takes no clicks
/// there.
#[test]
fn letters_outside_the_frame_follow_their_strokes_and_the_measured_ink() {
    let place = craft_geom::Affine::translate((200.0, 200.0));
    let picked = |t: crate::TextObject, p: Point| {
        let (d, _) = doc_with_grouped_type(t);
        hit_test(&d, place * p, HitOptions::default()).is_some()
    };
    let plain = type_with_letters_outside(false, place);
    let mut stroked = plain.clone();
    stroked.runs[0].style.stroke = Paint::solid(Color::BLACK);
    stroked.runs[0].style.stroke_width = 20.0;
    let on_stroke = Point::new(30.0, -28.0);
    assert!(!picked(plain.clone(), on_stroke), "no stroke");
    assert!(picked(stroked.clone(), on_stroke), "on the stroke above the letters");
    let mut halo = plain.clone();
    halo.runs[0].style.fill = outward_contour(10.0);
    assert!(picked(halo, on_stroke), "on the contour fill above the letters");

    // Type three times as tall: its strokes are 30 pt high above the letters and 10 pt wide beside them.
    let stretch = craft_geom::Affine::scale_non_uniform(1.0, 3.0);
    stroked.xf = place * stretch;
    assert!(picked(stroked.clone(), stretch * on_stroke), "on the stroke of tall type");
    assert!(!picked(stroked, stretch * Point::new(76.0, -14.0)), "past the stroke beside tall type");

    let (letters, blank) = (Point::new(30.0, -14.0), Point::new(70.0, -14.0));
    let unmeasured = crate::TextObject { cached_ink: None, ..plain.clone() };
    assert!(picked(unmeasured, blank), "the laid-out line");
    let draws_nothing = crate::TextObject { cached_ink: plain.cached_bounds.map(|b| (b, None)), ..plain.clone() };
    assert!(!picked(draws_nothing, letters), "blanks alone");
    let not_laid_out = crate::TextObject { cached_bounds: None, ..plain };
    assert!(!picked(not_laid_out, letters), "not laid out");
}

/// Outside a symbol instance's box its art is hit only where it paints, so the box of the letters
/// outside a frame is not enough there. Type in perspective is hit within its bounds alone.
#[test]
fn the_box_of_letters_outside_the_frame_is_not_hit_in_symbol_art_or_perspective() {
    use craft_geom::{Affine, Homography};
    let symbols_of = Document::new(400.0, 400.0);
    let symbols = symbols_of.symbol_boxes();
    let place = Affine::translate((200.0, 200.0));
    let mut n = Node::new(NodeId(900), NodeKind::Text(Box::new(type_with_letters_outside(false, place))));
    let letters = place * Point::new(30.0, -14.0);
    let outline = HitOptions { outline: true, ..Default::default() };
    assert_eq!(hit_any(&n, letters, outline, &symbols), Some(HitKind::Bounds));
    {
        let _art_only = ArtOnly::set();
        assert_eq!(hit_any(&n, letters, outline, &symbols), None, "symbol art");
    }
    let projection = Some(Homography::from_affine(Affine::IDENTITY).to_array());
    n.extras_mut().perspective = Some(Box::new(crate::PerspectiveAttachment { projection, ..crate::PerspectiveAttachment::new("left", 0.0) }));
    assert_eq!(hit_any(&n, letters, outline, &symbols), None, "in perspective");
}

/// Type Object Selection by Path Only with the layout's baselines: every line's for point type,
/// area type's besides its frame, a vertical column's centre line, and type in perspective
/// where it is drawn.
#[test]
fn type_path_only_picks_every_baseline() {
    use crate::{CharStyle, PerspectiveAttachment, TextKind, TextObject};
    use craft_geom::{Affine, Homography};
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mut add = |t: TextObject, perspective: Option<Affine>| {
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        n.extras_mut().perspective = perspective.map(|a| {
            Box::new(PerspectiveAttachment { projection: Some(Homography::from_affine(a).to_array()), ..PerspectiveAttachment::new("left", 0.0) })
        });
        let id = n.id;
        d.insert(Some(l), 9, n).unwrap();
        id
    };
    let style = CharStyle { size: 20.0, ..CharStyle::default() };
    // Two lines of point type at (10, 100), 24 pt apart.
    let mut point = TextObject::point(
        Point::new(10.0, 100.0),
        "Hello
world",
        style.clone(),
    );
    point.cached_bounds = Some(Rect::new(0.0, -16.0, 60.0, 28.0));
    point.cached_baselines = vec![(Point::ZERO, Point::new(60.0, 0.0)), (Point::new(0.0, 24.0), Point::new(50.0, 24.0))];
    let point = add(point, None);
    // Area type: a line inside its frame.
    let mut area = TextObject::point(Point::new(200.0, 50.0), "Area", style.clone());
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)) };
    area.cached_baselines = vec![(Point::new(0.0, 16.0), Point::new(40.0, 16.0))];
    let area = add(area, None);
    // Vertical point type at (300, 200) with no baselines cached: down its first column.
    let mut vertical = TextObject::point(Point::new(300.0, 200.0), "Tate", style.clone());
    vertical.vertical = true;
    vertical.cached_bounds = Some(Rect::new(-10.0, 0.0, 10.0, 80.0));
    let vertical = add(vertical, None);
    // Point type drawn 100 to the right of where it is laid out.
    let mut moved = TextObject::point(Point::new(10.0, 350.0), "Moved", style);
    moved.cached_bounds = Some(Rect::new(0.0, -16.0, 60.0, 4.0));
    let moved = add(moved, Some(Affine::translate((100.0, 0.0))));
    let path_only = HitOptions { type_path_only: true, ..Default::default() };
    let hit = |p: Point| hit_test(&d, p, path_only).map(|h| h.leaf);
    assert_eq!(hit(Point::new(40.0, 100.0)), Some(point), "the first line's baseline");
    assert_eq!(hit(Point::new(40.0, 125.0)), Some(point), "the second line's");
    assert_eq!(hit(Point::new(40.0, 112.0)), None, "between the lines");
    assert_eq!(hit(Point::new(65.0, 124.0)), None, "past the end of the shorter second line");
    assert_eq!(hit(Point::new(220.0, 66.0)), Some(area), "area type: a line's baseline");
    assert_eq!(hit(Point::new(220.0, 80.0)), None, "area type: inside the frame, off the baselines");
    assert_eq!(hit(Point::new(299.0, 260.0)), Some(vertical), "vertical type: down the column");
    assert_eq!(hit(Point::new(306.0, 260.0)), None, "vertical type: beside it");
    assert_eq!(hit(Point::new(140.0, 351.0)), Some(moved), "in perspective: where it is drawn");
    assert_eq!(hit(Point::new(40.0, 351.0)), None, "in perspective: not where it is laid out");
}

/// `objects_at`: every object under the point, topmost first; a group counts once.
#[test]
fn objects_at_lists_the_stack() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let rect = |d: &mut Document, x: f64| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), Appearance::default_art());
    let a = rect(&mut d, 0.0);
    let (b, c) = (rect(&mut d, 10.0), rect(&mut d, 20.0));
    let (a_id, b_id, c_id, g) = (a.id, b.id, c.id, d.alloc_id());
    d.insert(Some(l), 0, a).unwrap();
    d.insert(Some(l), 9, Node::group(g, vec![Arc::new(b), Arc::new(c)])).unwrap();
    let far = rect(&mut d, 120.0);
    d.insert(Some(l), 9, far).unwrap();
    let at = |x: f64, scope| objects_at(&d, Point::new(x, 25.0), HitOptions::default(), scope);
    assert_eq!(at(30.0, None), vec![g, a_id]);
    assert_eq!(at(30.0, Some(g)), [c_id, b_id], "isolated: the group's own objects");
    // Isolated, the art around the group is locked: clicks pass through it (#833).
    assert!(at(5.0, Some(g)).is_empty());
    assert!(at(130.0, Some(g)).is_empty());
    assert!(hit_test(&d, Point::new(5.0, 25.0), HitOptions { scope: Some(g), ..HitOptions::default() }).is_none());
    assert_eq!(at(5.0, None), vec![a_id]);
    assert!(at(90.0, None).is_empty());
}

/// Many overlapping paths: Select Behind must list each exactly once, front to back.
/// This is quadratic with repeated full-document hit tests, but linear in tree size with
/// the per-object walk.
#[test]
fn objects_at_large_overlapping_stack() {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let mut ids = Vec::new();
    for _ in 0..256 {
        let id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art())).unwrap();
        ids.push(id);
    }
    ids.reverse();
    assert_eq!(objects_at(&d, Point::new(25.0, 25.0), HitOptions::default(), None), ids);
}

/// Match the original skip-and-retest algorithm for normal groups, sublayers, clipping,
/// invisibility, and path/outline-only settings.
#[test]
fn objects_at_one_pass_matches_repeated_hits() {
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let add = |d: &mut Document, parent, bounds| {
        let id = d.alloc_id();
        d.insert(Some(parent), usize::MAX, Node::path(id, shapes::rectangle(bounds), Appearance::default_art())).unwrap();
        id
    };
    add(&mut d, layer, Rect::new(0.0, 0.0, 60.0, 60.0));
    let sub = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::layer(sub, "Sublayer", crate::LayerColor::Preset(2))).unwrap();
    add(&mut d, sub, Rect::new(0.0, 0.0, 60.0, 60.0));
    let group = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::group(group, Vec::new())).unwrap();
    add(&mut d, group, Rect::new(0.0, 0.0, 60.0, 60.0));
    add(&mut d, group, Rect::new(5.0, 5.0, 60.0, 60.0));
    let clip = d.alloc_id();
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(5.0, 5.0, 45.0, 45.0)), Appearance::default_art());
    let content = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), Appearance::default_art());
    let mut clipping = Node::group(clip, vec![Arc::new(mask), Arc::new(content)]);
    clipping.set_clips(true);
    d.insert(Some(layer), usize::MAX, clipping).unwrap();
    for (point, opt) in [
        (Point::new(25.0, 25.0), HitOptions::default()),
        (Point::new(3.0, 25.0), HitOptions::default()),
        (Point::new(25.0, 25.0), HitOptions { outline: true, ..Default::default() }),
        (Point::new(6.0, 25.0), HitOptions { path_only: true, ..Default::default() }),
        (Point::new(100.0, 100.0), HitOptions::default()),
    ] {
        assert_eq!(objects_at(&d, point, opt, None), objects_at_repeated(&d, point, opt, None), "point={point:?}, opt={opt:?}");
    }
    if let NodeKind::Layer { preview, .. } = &mut d.node_mut(sub).unwrap().kind {
        *preview = false;
    }
    let p = Point::new(25.0, 25.0);
    let opt = HitOptions::default();
    assert_eq!(objects_at(&d, p, opt, None), objects_at_repeated(&d, p, opt, None));
    d.node_mut(group).unwrap().locked = true;
    assert_eq!(objects_at(&d, p, opt, None), objects_at_repeated(&d, p, opt, None));
}

/// Documents built at random (nested groups, sublayers, clipping groups, compound paths, blends
/// of nothing, hidden and locked objects, outline layers): Select Behind lists the same objects
/// in the same order as the hit test repeated over what is left.
#[test]
fn objects_at_matches_repeated_hits_on_random_documents() {
    let mut seed = 0x9e37_79b9_u32;
    let mut next = move |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % n
    };
    fn fill(d: &mut Document, parent: NodeId, depth: u32, next: &mut impl FnMut(u32) -> u32) {
        for _ in 0..2 + next(4) {
            let id = d.alloc_id();
            let (x, y) = (f64::from(next(60)), f64::from(next(60)));
            let rect = Rect::new(x, y, x + 10.0 + f64::from(next(50)), y + 10.0 + f64::from(next(50)));
            let appearance = if next(4) == 0 { Appearance::default() } else { Appearance::default_art() };
            let mut n = match next(if depth < 3 { 8 } else { 4 }) {
                4 | 5 => Node::group(id, Vec::new()),
                6 => Node::layer(id, "Sublayer", crate::LayerColor::Preset(2)),
                7 => {
                    let mut g = Node::group(id, Vec::new());
                    g.set_clips(true);
                    g
                }
                _ => Node::path(id, shapes::rectangle(rect), appearance),
            };
            n.visible = next(8) != 0;
            n.locked = next(8) == 0;
            if let NodeKind::Layer { preview, .. } = &mut n.kind {
                *preview = next(3) != 0;
            }
            let container = n.is_container();
            // A sublayer belongs in a layer; in a group it is a group like another to the hit test.
            d.insert(Some(parent), usize::MAX, n).unwrap();
            if container {
                fill(d, id, depth + 1, next);
            }
        }
    }
    for round in 0..200 {
        let mut d = Document::new(120.0, 120.0);
        let layer = d.layers[0].id;
        fill(&mut d, layer, 0, &mut next);
        // A clipping mask on the layer, or on a sublayer, now and then.
        let sublayers: Vec<NodeId> = d.layers[0].children().into_iter().flatten().filter(|n| n.is_layer()).map(|n| n.id).collect();
        for id in std::iter::once(layer).chain(sublayers) {
            if next(3) == 0 {
                d.node_mut(id).unwrap().set_clips(true);
            }
        }
        for _ in 0..12 {
            let p = Point::new(f64::from(next(120)), f64::from(next(120)));
            let opt = HitOptions { outline: next(5) == 0, path_only: next(5) == 0, clip_outlines: next(2) == 0, ..Default::default() };
            assert_eq!(objects_at(&d, p, opt, None), objects_at_repeated(&d, p, opt, None), "round {round}, {p:?}, {opt:?}");
            assert_eq!(leaf_chains(leaves_at(&d, p, opt)), leaf_chains(leaves_at_repeated(&d, p, opt)), "leaves: round {round}, {p:?}, {opt:?}");
            // Isolated in a group of the document, now and then.
            let groups: Vec<NodeId> =
                d.layers[0].children().into_iter().flatten().filter(|n| n.is_container() && !n.is_layer()).map(|n| n.id).collect();
            if let Some(&g) = groups.first().filter(|_| next(3) == 0) {
                let opt = HitOptions { scope: Some(g), ..opt };
                assert_eq!(leaf_chains(leaves_at(&d, p, opt)), leaf_chains(leaves_at_repeated(&d, p, opt)), "isolated: round {round}, {p:?}");
            }
        }
    }
}

/// A hit's leaf, ancestry, kind, layer count and edited envelope.
type LeafChain = (NodeId, Vec<NodeId>, HitKind, usize, Option<NodeId>);

/// Each hit's [`LeafChain`], to compare two lists.
fn leaf_chains(hits: Vec<Hit>) -> Vec<LeafChain> {
    hits.into_iter().map(|h| (h.leaf, h.ancestry, h.kind, h.layers, h.contents_of)).collect()
}

/// Select Behind steps through the members of groups one by one, front to back, in one traversal
/// for a large stack, as the hit test repeated over what is left finds them.
#[test]
fn leaves_at_lists_group_members_one_by_one() {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let square = |d: &mut Document| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
    let below = square(&mut d);
    let below_id = below.id;
    d.insert(Some(layer), usize::MAX, below).unwrap();
    let members: Vec<Node> = (0..300).map(|_| square(&mut d)).collect();
    let mut ids: Vec<NodeId> = members.iter().map(|n| n.id).collect();
    let g = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::group(g, members.into_iter().map(Arc::new).collect())).unwrap();
    ids.reverse();
    ids.push(below_id);
    let p = Point::new(25.0, 25.0);
    let hits = leaves_at(&d, p, HitOptions::default());
    assert_eq!(hits.len(), MAX_LEAVES_AT, "the list stops at its limit");
    assert_eq!(hits.iter().map(|h| h.leaf).collect::<Vec<_>>(), ids[..MAX_LEAVES_AT], "the group's members, topmost first");
    assert!(hits.iter().all(|h| h.ancestry.contains(&g)));
    assert_eq!(leaf_chains(hits), leaf_chains(leaves_at_repeated(&d, p, HitOptions::default())));
    // Hidden past the limit, the object below the group comes after the members that are left.
    for id in &ids[3..300] {
        d.node_mut(*id).unwrap().visible = false;
    }
    let shown: Vec<NodeId> = leaves_at(&d, p, HitOptions::default()).iter().map(|h| h.leaf).collect();
    assert_eq!(shown, [ids[0], ids[1], ids[2], below_id]);
    let isolated = leaves_at(&d, p, HitOptions { scope: Some(g), ..Default::default() });
    assert!(!isolated.iter().any(|h| h.leaf == below_id), "isolated: only the group's members");
}

/// [`objects_at_repeated_after`] with each found object looked up in the ordered list itself: the
/// reference the tests below hold the set lookup to, and the base that `select_behind_isolation_timing` times.
fn objects_at_repeated_after_by_list(doc: &Document, p: Point, opt: HitOptions, scope: Option<NodeId>, mut tops: Vec<NodeId>) -> Vec<NodeId> {
    while let Some(top) = hit_test_skipping(doc, p, opt, &|id| tops.contains(&id), true).map(|h| h.top_object(scope)) {
        if tops.contains(&top) {
            break;
        }
        tops.push(top);
    }
    tops
}

/// A layer holding a group of `count` overlapping 50 × 50 squares, member `i` at x = 5 × (`i` mod
/// 10), with a square at x = 0 below the group and above it, and one at x = 100 above it: the
/// document, the group and its members, topmost first.
fn isolated_stack(count: u32) -> (Document, NodeId, Vec<NodeId>) {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let square = |d: &mut Document, x: f64| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), Appearance::default_art());
    let below = square(&mut d, 0.0);
    d.insert(Some(l), usize::MAX, below).unwrap();
    let members: Vec<Node> = (0..count).map(|i| square(&mut d, f64::from(i % 10) * 5.0)).collect();
    let mut ids: Vec<NodeId> = members.iter().map(|n| n.id).collect();
    let g = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::group(g, members.into_iter().map(Arc::new).collect())).unwrap();
    for x in [0.0, 100.0] {
        let above = square(&mut d, x);
        d.insert(Some(l), usize::MAX, above).unwrap();
    }
    ids.reverse();
    (d, g, ids)
}

/// Select Behind in an isolated group of 40 overlapping squares, with art around the group above
/// and below them: each member once, front to back, over 41 rounds of hit tests, and nothing where
/// only the art around the group lies.
#[test]
fn select_behind_in_isolation_lists_a_large_stack_once() {
    let (d, g, ids) = isolated_stack(40);
    let at = |x: f64, scope| objects_at(&d, Point::new(x, 25.0), HitOptions::default(), scope);
    assert_eq!(at(47.5, Some(g)), ids);
    assert_eq!(at(47.5, Some(g)).iter().collect::<HashSet<_>>().len(), 40, "no object twice");
    assert_eq!(at(47.5, None).len(), 3, "not isolated: the square above, the group and the square below");
    // At x = 17.5 only the members at x = 0 to 20 are hit (the one at 20 on its stroke, within
    // the tolerance): `ids[k]` is member 39 - k.
    let left: Vec<NodeId> = ids.iter().enumerate().filter(|(k, _)| (39 - k) % 10 <= 4).map(|(_, id)| *id).collect();
    assert_eq!(left.len(), 20);
    assert_eq!(at(17.5, Some(g)), left);
    assert!(at(125.0, Some(g)).is_empty(), "only the square around the group");
    assert_eq!(at(125.0, None).len(), 1);
    let isolated = HitOptions { scope: Some(g), ..HitOptions::default() };
    let p = Point::new(47.5, 25.0);
    assert_eq!(objects_at_repeated_after(&d, p, isolated, Some(g), ids[..15].to_vec()), ids, "the objects passed in stay first");
    let (d, g, clip, art) = masked_square(false);
    let isolated = HitOptions { scope: Some(g), ..SELECTING };
    for p in [Point::new(140.0, 90.0), Point::new(170.0, 90.0), Point::new(100.0, 90.0)] {
        let want = objects_at_repeated_after_by_list(&d, p, isolated, Some(g), vec![]);
        assert_eq!(objects_at(&d, p, SELECTING, Some(g)), want, "clip group isolated, {p:?}");
    }
    assert_eq!(objects_at(&d, Point::new(170.0, 90.0), SELECTING, Some(g)), vec![art], "the art its mask hides");
    assert!(objects_at(&d, Point::new(140.0, 90.0), SELECTING, Some(g)).contains(&clip), "the mask on its outline");
}

/// Documents built at random (nested groups, clipping groups, envelopes in Edit Contents, hidden
/// and locked objects), each object in turn isolated, and each list started with some of the
/// objects already found: the set lookup returns what the ordered-list lookup returns, field for
/// field.
#[test]
fn select_behind_in_isolation_matches_the_list_lookup_on_random_documents() {
    let mut seed = 0x2545_f491_u32;
    let mut next = move |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % n
    };
    fn fill(d: &mut Document, parent: NodeId, depth: u32, next: &mut impl FnMut(u32) -> u32) {
        for _ in 0..2 + next(5) {
            let id = d.alloc_id();
            let rect = |next: &mut dyn FnMut(u32) -> u32| {
                let (x, y) = (f64::from(next(60)), f64::from(next(60)));
                Rect::new(x, y, x + 10.0 + f64::from(next(50)), y + 10.0 + f64::from(next(50)))
            };
            let mut n = match next(if depth < 3 { 9 } else { 4 }) {
                4 | 5 => Node::group(id, Vec::new()),
                6 => {
                    let mut g = Node::group(id, Vec::new());
                    g.set_clips(true);
                    g
                }
                7 => {
                    let content =
                        (0..2).map(|_| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(rect(next)), Appearance::default_art()))).collect();
                    Node::new(
                        id,
                        NodeKind::Envelope {
                            content,
                            kind: Box::new(crate::live::EnvelopeKind::Warp {
                                style: "arc".to_string(),
                                bend: 0.0,
                                h: 0.0,
                                v: 0.0,
                                horizontal: true,
                                version: 0,
                            }),
                            fidelity: 100.0,
                            editing: next(2) == 0,
                            options: Default::default(),
                            frame: Box::new(craft_geom::Affine::IDENTITY),
                        },
                    )
                }
                _ => Node::path(id, shapes::rectangle(rect(next)), if next(4) == 0 { Appearance::default() } else { Appearance::default_art() }),
            };
            n.visible = next(8) != 0;
            n.locked = next(8) == 0;
            let group = matches!(n.kind, NodeKind::Group { .. });
            d.insert(Some(parent), usize::MAX, n).unwrap();
            if group {
                fill(d, id, depth + 1, next);
            }
        }
    }
    let mut compared = 0;
    for round in 0..60 {
        let mut d = Document::new(120.0, 120.0);
        let layer = d.layers[0].id;
        fill(&mut d, layer, 0, &mut next);
        let mut scopes = vec![None];
        d.walk(|n| {
            if n.id != layer {
                scopes.push(Some(n.id));
            }
        });
        for _ in 0..6 {
            let p = Point::new(f64::from(next(120)), f64::from(next(120)));
            let opt = HitOptions { outline: next(5) == 0, path_only: next(5) == 0, clip_outlines: next(2) == 0, ..Default::default() };
            for &scope in &scopes {
                let opt = HitOptions { scope, ..opt };
                let want = objects_at_repeated_after_by_list(&d, p, opt, scope, vec![]);
                let context = format!("round {round}, {p:?}, {opt:?}");
                assert_eq!(objects_at_repeated_after(&d, p, opt, scope, vec![]), want, "{context}");
                if scope.is_some() {
                    assert_eq!(objects_at(&d, p, opt, scope), want, "{context}");
                }
                for found in 1..want.len() {
                    let start = want[..found].to_vec();
                    assert_eq!(objects_at_repeated_after(&d, p, opt, scope, start.clone()), want, "{context}, {found} found");
                    assert_eq!(objects_at_repeated_after_by_list(&d, p, opt, scope, start), want, "{context}, {found} found");
                }
                compared += usize::from(!want.is_empty());
            }
        }
    }
    assert!(compared > 500, "only {compared} non-empty lists compared");
}

/// Times Select Behind in an isolated group of 200 and of 1,000 overlapping squares, the set lookup
/// against the ordered-list lookup, alternating the two in one process:
/// `cargo test --release -p vectorcraft-doc --lib -- --ignored --nocapture select_behind_isolation_timing`.
#[test]
#[ignore = "a timing, not a check"]
fn select_behind_isolation_timing() {
    /// This thread's CPU time in nanoseconds on Linux; the elapsed time since `start` elsewhere.
    fn clock(start: std::time::Instant) -> u128 {
        let cpu = std::fs::read_to_string("/proc/thread-self/schedstat").ok();
        cpu.and_then(|s| s.split_whitespace().next()?.parse().ok()).unwrap_or_else(|| start.elapsed().as_nanos())
    }
    type Lookup = fn(&Document, Point, HitOptions, Option<NodeId>, Vec<NodeId>) -> Vec<NodeId>;
    let start = std::time::Instant::now();
    println!("clock: {}", if std::fs::metadata("/proc/thread-self/schedstat").is_ok() { "thread CPU time" } else { "wall clock" });
    let p = Point::new(47.5, 25.0);
    for count in [200, 1_000] {
        let (d, g, ids) = isolated_stack(count);
        let opt = HitOptions { scope: Some(g), ..HitOptions::default() };
        assert_eq!(objects_at_repeated_after(&d, p, opt, Some(g), vec![]), ids);
        assert_eq!(objects_at_repeated_after_by_list(&d, p, opt, Some(g), vec![]), ids);
        // The time per call of `f`: batches of calls double until one takes at least 100 ms.
        let per_call = |f: Lookup| {
            let mut calls = 1u32;
            loop {
                let t = clock(start);
                for _ in 0..calls {
                    std::hint::black_box(f(&d, std::hint::black_box(p), opt, Some(g), vec![]));
                }
                let spent = clock(start) - t;
                if spent >= 100_000_000 || calls >= 1 << 20 {
                    return (spent as f64 / f64::from(calls), calls);
                }
                calls *= 2;
            }
        };
        let (mut old, mut new) = (vec![], vec![]);
        for _ in 0..7 {
            old.push(per_call(objects_at_repeated_after_by_list));
            new.push(per_call(objects_at_repeated_after));
        }
        old.sort_by(|a, b| a.0.total_cmp(&b.0));
        new.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (o, n) = (old[3], new[3]);
        println!(
            "{count} objects: list lookup {:.2} ms per call ({} calls), set lookup {:.2} ms per call ({} calls), median of 7 runs",
            o.0 / 1e6,
            o.1,
            n.0 / 1e6,
            n.1
        );
    }
}

/// Select Behind finds a symbol instance by its symbol's art, as a click does: art from
/// (100, 60) to (140, 80), outside the 20 × 20 square around the origin, drawn where it lies by
/// one instance and 100 pt lower by an instance in a group.
#[test]
fn objects_at_finds_symbol_instances_by_their_art() {
    let mut d = Document::new(200.0, 200.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 60.0, 140.0, 80.0)), Appearance::default_art());
    d.symbols.push(crate::Symbol { dynamic: false, name: "Far".into(), art: Arc::new(art) });
    let (layer, top, inner, group) = (d.layers[0].id, d.alloc_id(), d.alloc_id(), d.alloc_id());
    let instance = |id, dy: f64| Node::new(id, NodeKind::SymbolInstance { symbol: "Far".into(), xf: craft_geom::Affine::translate((0.0, dy)) });
    d.insert(Some(layer), 0, instance(top, 0.0)).unwrap();
    d.insert(Some(layer), 1, Node::group(group, vec![Arc::new(instance(inner, 100.0))])).unwrap();
    let opt = HitOptions::default();
    for (x, y, want) in [(120.0, 70.0, vec![top]), (120.0, 170.0, vec![group]), (0.0, 0.0, vec![]), (0.0, 100.0, vec![])] {
        let p = Point::new(x, y);
        assert_eq!(objects_at(&d, p, opt, None), want, "{p:?}");
        assert_eq!(objects_at_repeated(&d, p, opt, None), want, "{p:?}");
    }
}

/// Edit Contents can expose descendants of a top-level group: preserve the original
/// selection order by falling back to the general hit traversal.
#[test]
fn objects_at_edit_contents_uses_general_order() {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let inner = |id| Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art()));
    let (a, b) = (d.alloc_id(), d.alloc_id());
    let e = Node::new(
        d.alloc_id(),
        NodeKind::Envelope {
            content: vec![inner(a), inner(b)],
            kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".to_string(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 100.0,
            editing: true,
            options: Default::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        },
    );
    d.insert(Some(layer), usize::MAX, e).unwrap();
    let p = Point::new(25.0, 25.0);
    let opt = HitOptions::default();
    assert_eq!(objects_at(&d, p, opt, None), objects_at_repeated(&d, p, opt, None));
    assert_eq!(objects_at(&d, p, opt, None), vec![b, a]);
}

/// Select Behind keeps one limit of symbol art to walk when it falls back to the general
/// traversal, for an envelope in Edit Contents and for a root that is not a layer: the fallback
/// walks no more art than what the first pass left, and keeps what the first pass found.
#[test]
fn select_behind_keeps_one_art_limit_when_it_falls_back() {
    // 60 instances of `Clipped` with the rectangle hidden, which a click at (150, 50) walks the art
    // of and misses: each walk takes 3 objects of the 100.
    let stack = |d: &mut Document, count: usize| {
        let l = d.layers[0].id;
        for _ in 0..count {
            let inst = instance_of(d, "Clipped");
            d.insert(Some(l), usize::MAX, Arc::unwrap_or_clone(inst)).unwrap();
        }
    };
    // An envelope in Edit Contents at the bottom of the layer, its contents under (150, 50).
    let envelope = |d: &mut Document| {
        let inner = |id| Arc::new(Node::path(id, shapes::rectangle(Rect::new(120.0, 20.0, 180.0, 80.0)), Appearance::default_art()));
        let (a, b) = (d.alloc_id(), d.alloc_id());
        let e = Node::new(
            d.alloc_id(),
            NodeKind::Envelope {
                content: vec![inner(a), inner(b)],
                kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".to_string(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 100.0,
                editing: true,
                options: Default::default(),
                frame: Box::new(craft_geom::Affine::IDENTITY),
            },
        );
        let l = d.layers[0].id;
        d.insert(Some(l), 0, e).unwrap();
        (a, b)
    };
    let p = Point::new(150.0, 50.0);
    let mut d = Document::new(600.0, 400.0);
    clipped_symbol(&mut d, false);
    let (a, b) = envelope(&mut d);
    stack(&mut d, 60);
    let (behind, _, arts) = with_art_limit(100, || objects_at(&d, p, HitOptions::default(), None));
    assert_eq!(behind, vec![b, a]);
    assert!(arts <= 34, "envelope in Edit Contents: {arts} instances' art walked");
    // An instance that the first pass hits by its art, the limit then used up, stays in the list:
    // `Shown` is `Clipped` with its rectangle shown, below 32 instances of `Clipped`.
    let mut d = Document::new(600.0, 400.0);
    clipped_symbol(&mut d, false);
    let (a, b) = envelope(&mut d);
    let (mut mask, art) = half_clipped(&mut d);
    mask.appearance.effects.push(test_move());
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    group_symbol(&mut d, "Shown", vec![Arc::new(clip)]);
    let hit = instance_of(&mut d, "Shown");
    let hit_id = hit.id;
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, Arc::unwrap_or_clone(hit)).unwrap();
    stack(&mut d, 32);
    let (behind, _, arts) = with_art_limit(100, || objects_at(&d, p, HitOptions::default(), None));
    assert_eq!(behind, vec![hit_id, b, a], "hit before the fallback");
    assert!(arts <= 34, "hit before the fallback: {arts} instances' art walked");
    // A root that is not a layer, below the layer.
    let mut d = Document::new(600.0, 400.0);
    clipped_symbol(&mut d, false);
    stack(&mut d, 60);
    let root = Arc::new(Node::group(d.alloc_id(), vec![]));
    d.layers.insert(0, root);
    let (behind, _, arts) = with_art_limit(100, || objects_at(&d, p, HitOptions::default(), None));
    assert!(behind.is_empty());
    assert!(arts <= 34, "root that is not a layer: {arts} instances' art walked");
}

/// [`leaves_at`] falls back to repeated hit tests at a clip group, after the hits its single
/// traversal found above it: an instance hit by its art, with the limit of symbol art then used
/// up, stays in the list.
#[test]
fn leaves_at_keeps_the_hits_above_a_clip_group_it_falls_back_at() {
    let p = Point::new(150.0, 50.0);
    let mut d = Document::new(600.0, 400.0);
    clipped_symbol(&mut d, false);
    // A clip group at the bottom of the layer, its art under (150, 50).
    let square = |id| Arc::new(Node::path(id, shapes::rectangle(Rect::new(120.0, 20.0, 180.0, 80.0)), Appearance::default_art()));
    let (mask, art) = (d.alloc_id(), d.alloc_id());
    let mut clip_group = Node::group(d.alloc_id(), vec![square(mask), square(art)]);
    clip_group.set_clips(true);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, clip_group).unwrap();
    let (mut shown_mask, shown_art) = half_clipped(&mut d);
    shown_mask.appearance.effects.push(test_move());
    let mut shown = Node::group(d.alloc_id(), vec![Arc::new(shown_mask), Arc::new(shown_art)]);
    shown.set_clips(true);
    group_symbol(&mut d, "Shown", vec![Arc::new(shown)]);
    let hit = instance_of(&mut d, "Shown");
    let hit_id = hit.id;
    d.insert(Some(l), usize::MAX, Arc::unwrap_or_clone(hit)).unwrap();
    for _ in 0..32 {
        let inst = instance_of(&mut d, "Clipped");
        d.insert(Some(l), usize::MAX, Arc::unwrap_or_clone(inst)).unwrap();
    }
    let (hits, _, arts) = with_art_limit(100, || leaves_at(&d, p, HitOptions::default()));
    let leaves: Vec<NodeId> = hits.iter().map(|h| h.leaf).collect();
    assert_eq!(leaves.first(), Some(&hit_id), "hit before the fallback: {leaves:?}");
    assert!(leaves.contains(&art), "the clipped art after it: {leaves:?}");
    assert!(arts <= 34, "{arts} instances' art walked");
}

#[test]
fn locked_and_hidden_skip() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let a = d.alloc_id();
    d.insert(Some(l), 0, Node::path(a, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art())).unwrap();
    d.node_mut(a).unwrap().locked = true;
    assert!(hit_test(&d, Point::new(10.0, 10.0), HitOptions::default()).is_none());
    d.node_mut(a).unwrap().locked = false;
    d.node_mut(l).unwrap().visible = false;
    assert!(hit_test(&d, Point::new(10.0, 10.0), HitOptions::default()).is_none());
}

/// Insert `n` locked at the top of `parent`.
fn insert_locked(d: &mut Document, parent: NodeId, mut n: Node) -> NodeId {
    let id = n.id;
    n.locked = true;
    d.insert(Some(parent), usize::MAX, n).unwrap();
    id
}

/// `locked_objects_at`: the locked objects under the point, topmost first. A locked group is
/// listed rather than its contents, and a locked object in an unlocked group is listed itself.
/// Hidden objects, locked layers and the art outside an isolated group are left out.
#[test]
fn locked_objects_at_lists_the_locked_stack() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let rect = |d: &mut Document, x: f64| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), Appearance::default_art());
    let (a, b) = (rect(&mut d, 0.0), rect(&mut d, 10.0));
    let (a, b) = (insert_locked(&mut d, l, a), insert_locked(&mut d, l, b));
    let (mut inner, locked_group) = (rect(&mut d, 20.0), d.alloc_id());
    inner.locked = true;
    let inner_id = inner.id;
    let mut g = Node::group(locked_group, vec![Arc::new(inner)]);
    g.locked = true;
    d.insert(Some(l), usize::MAX, g).unwrap();
    let open_group = d.alloc_id();
    let mut child = rect(&mut d, 25.0);
    child.locked = true;
    let child_id = child.id;
    let free = rect(&mut d, 25.0);
    d.insert(Some(l), usize::MAX, Node::group(open_group, vec![Arc::new(child), Arc::new(free)])).unwrap();
    let at = |d: &Document, x: f64, scope| locked_objects_at(d, Point::new(x, 25.0), HitOptions { scope, ..HitOptions::default() });
    assert_eq!(at(&d, 30.0, None), [child_id, locked_group, b, a]);
    assert!(!at(&d, 30.0, None).contains(&inner_id), "the locked group stands for what it holds");
    assert_eq!(at(&d, 5.0, None), [a]);
    assert!(at(&d, 150.0, None).is_empty());
    // Isolated, only the group's own objects are looked at.
    assert_eq!(at(&d, 30.0, Some(open_group)), [child_id]);
    // A hidden object is left out, and nothing on a locked or hidden layer is listed.
    d.node_mut(b).unwrap().visible = false;
    assert_eq!(at(&d, 30.0, None), [child_id, locked_group, a]);
    d.node_mut(l).unwrap().locked = true;
    assert!(at(&d, 30.0, None).is_empty());
    d.node_mut(l).unwrap().locked = false;
    d.node_mut(l).unwrap().visible = false;
    assert!(at(&d, 30.0, None).is_empty());
}

/// `locked_objects_at` lists at most `MAX_LOCKED_AT` objects, the topmost ones.
#[test]
fn locked_objects_at_stops_at_its_limit() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let ids: Vec<NodeId> = (0..MAX_LOCKED_AT + 5)
        .map(|_| {
            let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
            insert_locked(&mut d, l, n)
        })
        .collect();
    let found = locked_objects_at(&d, Point::new(25.0, 25.0), HitOptions::default());
    assert_eq!(found, ids.iter().rev().take(MAX_LOCKED_AT).copied().collect::<Vec<_>>());
}

#[test]
fn visible_sampling_reads_locked_art_and_layers_but_excludes_hidden_art() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let a = d.alloc_id();
    d.insert(Some(l), 0, Node::path(a, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art())).unwrap();
    let p = Point::new(10.0, 10.0);
    for lock in [a, l] {
        d.node_mut(lock).unwrap().locked = true;
        assert!(hit_test(&d, p, HitOptions::default()).is_none());
        assert_eq!(hit_test_visible(&d, p, HitOptions::default()).unwrap().leaf, a);
        assert!(d.node(lock).unwrap().locked);
        d.node_mut(lock).unwrap().locked = false;
    }
    d.node_mut(a).unwrap().visible = false;
    assert!(hit_test_visible(&d, p, HitOptions::default()).is_none());
    d.node_mut(a).unwrap().visible = true;
    d.node_mut(l).unwrap().visible = false;
    assert!(hit_test_visible(&d, p, HitOptions::default()).is_none());
}

/// Deterministic xorshift in 0..1.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % 1_000_000) as f64 / 1_000_000.0
    }
}

/// A closed blob of `n` smooth anchors round `c` (radius about `r`), turning either way, with
/// handles long enough that its control points reach past its curves.
fn blob(rng: &mut Rng, c: Point, r: f64, n: usize, clockwise: bool) -> craft_geom::SubPath {
    use craft_geom::{Anchor, Vec2};
    let anchors = (0..n)
        .map(|i| {
            let k = if clockwise { i as f64 } else { (n - i) as f64 };
            let a = k / n as f64 * std::f64::consts::TAU;
            let rr = r * (0.6 + 0.8 * rng.next());
            let p = c + Vec2::new(a.cos(), a.sin()) * rr;
            let t = Vec2::new(-a.sin(), a.cos()) * (if clockwise { 1.0 } else { -1.0 }) * rr * (0.2 + 1.3 * rng.next());
            Anchor::smooth(p, p + t)
        })
        .collect();
    craft_geom::SubPath::new(anchors, true)
}

/// A document with one compound path of `members` blobs (some of them holes), its id and the
/// members' paths.
fn compound_doc(members: usize, rule: craft_geom::FillRule, appearance: Appearance) -> (Document, NodeId, Vec<craft_geom::PathData>) {
    let mut d = Document::new(800.0, 800.0);
    let l = d.layers[0].id;
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut paths = vec![];
    let mut children = vec![];
    for i in 0..members {
        let c = Point::new(20.0 + rng.next() * 600.0, 20.0 + rng.next() * 600.0);
        let r = 3.0 + rng.next() * 9.0;
        let pd = craft_geom::PathData::single(blob(&mut rng, c, r, 3 + i % 4, i % 3 != 0));
        children.push(Arc::new(Node::path(d.alloc_id(), pd.clone(), Appearance::default())));
        paths.push(pd);
    }
    let id = d.alloc_id();
    let mut compound = Node::new(id, NodeKind::Compound { children, rule });
    compound.appearance = appearance.into();
    d.insert(Some(l), 0, compound).unwrap();
    (d, id, paths)
}

/// What a click on compound path `n` gave before compound paths were culled by their control
/// points and their members near the click: the whole path assembled (`full`), culled by its
/// reach measured along the curves.
fn compound_hit_before(n: &Node, full: &craft_geom::BezPath, p: Point, opt: HitOptions) -> Option<HitKind> {
    let NodeKind::Compound { rule, .. } = &n.kind else { return None };
    if !n.reach_bounds().is_none_or(|b| b.inflate(opt.tol, opt.tol).contains(p)) {
        return None;
    }
    if !opt.outline && n.appearance.stroke_hit(full, *rule, p, opt.tol) {
        return Some(HitKind::Stroke);
    }
    if stroke_contains(full, 0.0, opt.tol, p) {
        return Some(HitKind::Outline);
    }
    (!opt.outline && !opt.path_only && fill_contains(full, *rule, p)).then_some(HitKind::Fill)
}

/// The points a test clicks for `paths`: random ones over them and past them, and, for some
/// members, their anchors, points just over the tolerance from them, and the corners and edge
/// midpoints of their control and curve boxes, on them and grown by the tolerance.
fn probe_points(paths: &[craft_geom::PathData], tol: f64, random: usize, every: usize) -> Vec<Point> {
    let all = paths.iter().filter_map(craft_geom::PathData::control_bounds).reduce(|a, b| a.union(b)).unwrap().inflate(30.0, 30.0);
    let mut rng = Rng(7);
    let mut pts: Vec<Point> = (0..random).map(|_| Point::new(all.x0 + rng.next() * all.width(), all.y0 + rng.next() * all.height())).collect();
    for pd in paths.iter().step_by(every) {
        for a in pd.subpaths.iter().flat_map(|sp| &sp.anchors) {
            pts.extend([a.p, Point::new(a.p.x + tol, a.p.y), Point::new(a.p.x, a.p.y - tol), Point::new(a.p.x + tol * 1.0001, a.p.y)]);
        }
        for b in [pd.control_bounds().unwrap(), pd.bounds().unwrap()] {
            for b in [b, b.inflate(tol, tol)] {
                let (cx, cy) = (b.center().x, b.center().y);
                pts.extend(
                    [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1), (cx, b.y0), (cx, b.y1), (b.x0, cy), (b.x1, cy)]
                        .map(|(x, y)| Point::new(x, y)),
                );
            }
        }
    }
    pts
}

/// A compound path of thousands of members hits exactly as it did when it was assembled
/// whole for every click: at random points, on and next to anchors, and on the edges of the
/// members' boxes (control points' and curves', with and without the tolerance), for both fill
/// rules, in outline mode and with Object Selection by Path Only.
#[test]
fn culled_compound_hits_as_the_whole_path() {
    use craft_geom::FillRule;
    for (rule, opt) in [
        (FillRule::NonZero, HitOptions::default()),
        (FillRule::EvenOdd, HitOptions { tol: 0.5, ..Default::default() }),
        (FillRule::NonZero, HitOptions { outline: true, tol: 1.0, ..Default::default() }),
        (FillRule::EvenOdd, HitOptions { path_only: true, ..Default::default() }),
    ] {
        let (d, id, paths) = compound_doc(2000, rule, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let n = d.node(id).unwrap();
        let full = n.stroke_path().unwrap();
        // The whole path's box grown by the tolerance. Before, a point on its far edges (right
        // and bottom: `Rect::contains` leaves them out) never hit, even exactly `tol` from the
        // outline; now it hits there as on the near edges. Those points are clicked too, and
        // checked against the distance alone.
        let far = craft_geom::Shape::bounding_box(&full).inflate(opt.tol, opt.tol);
        let mut pts = probe_points(&paths, opt.tol, 200, 120);
        let rightmost = paths.iter().filter_map(craft_geom::PathData::bounds).max_by(|a, b| a.x1.total_cmp(&b.x1)).unwrap();
        pts.push(Point::new(far.x1, rightmost.center().y));
        let (mut hits, mut kinds) = (0, HashSet::new());
        for p in pts {
            let before = compound_hit_before(n, &full, p, opt);
            let now = hit_test(&d, p, opt);
            if p.x == far.x1 || p.y == far.y1 {
                let outline = craft_geom::hit::distance_to_outline(&full, p) <= opt.tol;
                assert_eq!(now.is_some(), outline || before.is_some(), "{rule:?} {opt:?} on the far edge at {p:?}");
                continue;
            }
            assert_eq!(now.as_ref().map(|h| (h.leaf, h.kind)), before.map(|k| (id, k)), "{rule:?} {opt:?} at {p:?}");
            hits += usize::from(before.is_some());
            kinds.extend(before.map(|k| format!("{k:?}")));
        }
        // The points reach both hits and misses, and the outline as well as the fill.
        assert!(hits > 100, "{rule:?} {opt:?}: {hits} hits");
        assert!(kinds.contains("Outline"), "{rule:?} {opt:?}: {kinds:?}");
    }
}

/// A wide stroke paints far past a path's control points: clicks on it there still hit, for a
/// path and for a compound path (whose strokes are measured along all of it), exactly as when
/// they were culled by their reach measured along the curves.
#[test]
fn wide_strokes_hit_past_the_control_points() {
    use craft_geom::{Anchor, PathData, SubPath};
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 40.0);
    // A zigzag 10 pt high whose 40 pt stroke reaches 20 pt (more at its mitred turns) past it.
    let zig = PathData::single(SubPath::new(
        [(100.0, 100.0), (110.0, 110.0), (120.0, 100.0), (130.0, 110.0)].map(|(x, y)| Anchor::corner(Point::new(x, y))).to_vec(),
        false,
    ));
    let path = d.alloc_id();
    d.insert(Some(l), 0, Node::path(path, zig.clone(), stroke.clone())).unwrap();
    // A compound path of two small rings with the same stroke, further along.
    let mut rng = Rng(3);
    let members: Vec<Arc<Node>> = [Point::new(250.0, 250.0), Point::new(262.0, 250.0)]
        .into_iter()
        .map(|c| Arc::new(Node::path(d.alloc_id(), PathData::single(blob(&mut rng, c, 4.0, 4, true)), Appearance::default())))
        .collect();
    let compound = d.alloc_id();
    let mut node = Node::new(compound, NodeKind::Compound { children: members, rule: craft_geom::FillRule::NonZero });
    node.appearance = stroke.into();
    d.insert(Some(l), 9, node).unwrap();
    let symbols = d.symbol_boxes();
    let opt = HitOptions::default();
    for id in [path, compound] {
        let n = d.node(id).unwrap();
        let full = n.stroke_path().unwrap();
        let control = match &n.kind {
            NodeKind::Path { path, .. } => path.control_bounds().unwrap(),
            _ => n.children().unwrap().iter().filter_map(|m| m.path_data()?.control_bounds()).reduce(|a, b| a.union(b)).unwrap(),
        };
        let (mut outside, mut checked) = (0, 0);
        let area = control.inflate(40.0, 40.0);
        for i in 0..=80 {
            for j in 0..=80 {
                let p = Point::new(area.x0 + area.width() * f64::from(i) / 80.0, area.y0 + area.height() * f64::from(j) / 80.0);
                let before = match &n.kind {
                    NodeKind::Path { .. } => n
                        .reach_bounds_with(&symbols)
                        .is_none_or(|b| b.inflate(opt.tol, opt.tol).contains(p))
                        .then(|| hit_leaf(n, p, opt, &symbols))
                        .flatten(),
                    _ => compound_hit_before(n, &full, p, opt),
                };
                let now = hit_test(&d, p, opt).filter(|h| h.leaf == id).map(|h| h.kind);
                assert_eq!(now, before, "{id:?} at {p:?}");
                checked += 1;
                outside += usize::from(before == Some(HitKind::Stroke) && !control.contains(p));
            }
        }
        assert!(outside > 50, "{id:?}: {outside} of {checked} points hit the stroke outside the control points' box");
    }
}

/// The box a click is culled by holds the object's reach for paths and compound paths (it is
/// measured by their control points, which hold their curves, and grown by the same stroke reach),
/// so culling by it never turns away a click the reach let through. (Up to rounding: where a curve's
/// extreme is an anchor, the two boxes measure the same point in different ways.)
#[test]
fn cull_box_holds_the_reach_of_paths_and_compound_paths() {
    const E: f64 = 1e-9;
    let holds =
        |outer: Rect, inner: Rect| outer.x0 - E <= inner.x0 && outer.y0 - E <= inner.y0 && inner.x1 <= outer.x1 + E && inner.y1 <= outer.y1 + E;
    let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 12.0);
    let (mut d, id, _) = compound_doc(200, craft_geom::FillRule::NonZero, stroke.clone());
    let path_id = d.alloc_id();
    let symbols = d.symbol_boxes();
    let n = d.node(id).unwrap();
    let mut checked = 0;
    for node in std::iter::once(n).chain(n.children().unwrap().iter().map(|m| &**m)) {
        let (cull, reach) = (cull_reach(node, &symbols).unwrap(), node.reach_bounds_with(&symbols).unwrap());
        assert!(holds(cull, reach), "{:?}: {cull:?} does not hold {reach:?}", node.id);
        checked += 1;
    }
    // A stroked plain path, its handles reaching past its curves.
    let mut rng = Rng(11);
    let path = Node::path(path_id, craft_geom::PathData::single(blob(&mut rng, Point::new(50.0, 50.0), 20.0, 5, true)), stroke);
    let (cull, reach) = (cull_reach(&path, &symbols).unwrap(), path.reach_bounds_with(&symbols).unwrap());
    assert!(holds(cull, reach), "{cull:?} does not hold {reach:?}");
    assert_eq!(checked, 201);
}

/// In a dynamic symbol's art, a layer with a clipping mask clips its objects as a clip group does:
/// Direct Selection picks an object only where the mask shows it, and outlines it there.
#[test]
fn an_object_a_clipping_layer_in_symbol_art_hides_is_not_picked_there() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let (mask, art) = half_clipped(&mut d);
    let mut layer = Node::layer(d.alloc_id(), "Masked", crate::LayerColor::Preset(2));
    if let NodeKind::Layer { children, .. } = &mut layer.kind {
        *children = vec![Arc::new(mask), Arc::new(art)];
    }
    layer.set_clips(true);
    let root = Node::group(d.alloc_id(), vec![Arc::new(layer)]);
    d.symbols.push(crate::Symbol { dynamic: true, name: "Clipped".into(), art: Arc::new(root) });
    let inst = d.alloc_id();
    d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    let n = d.node(inst).unwrap();
    let opt = HitOptions::default();
    assert_eq!(symbol_part_at(&d, n, Point::new(50.0, 50.0), opt), Some(vec![0, 1]), "where the mask shows the art");
    assert_eq!(symbol_part_at(&d, n, Point::new(150.0, 50.0), opt), None, "where the mask hides it");
    let b = craft_geom::kurbo::Shape::bounding_box(&symbol_part_outline(&d, n, &[0, 1]).unwrap());
    assert!((b.x1 - 100.0).abs() < 1e-6, "the outline is cut to the mask: {b:?}");
    // Its outline inside the group around the layer is cut too.
    let b = craft_geom::kurbo::Shape::bounding_box(&symbol_part_outline(&d, n, &[0]).unwrap());
    assert!((b.x1 - 100.0).abs() < 1e-6, "the layer's outline is cut to the mask: {b:?}");
}

/// In a dynamic symbol's art, the outline of a clipped object is cut to the shapes that clip it,
/// without a symbol instance in the clipping path, and a clipping path of such an instance alone
/// leaves no outline.
#[test]
fn a_symbol_parts_outline_leaves_an_instance_in_its_clipping_path_out() {
    for square in [true, false] {
        let mut d = Document::new(300.0, 200.0);
        let l = d.layers[0].id;
        let (mask, art) = half_clipped(&mut d);
        let xf = craft_geom::Affine::translate((150.0, 50.0));
        let far = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf });
        let members = [square.then_some(mask), Some(far)].into_iter().flatten().map(Arc::new).collect();
        let mask = Node::group(d.alloc_id(), members);
        let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
        clip.set_clips(true);
        let root = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
        d.symbols.push(crate::Symbol { dynamic: true, name: "Clipped".into(), art: Arc::new(root) });
        let inst = d.alloc_id();
        d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
        let outline = symbol_part_outline(&d, d.node(inst).unwrap(), &[0, 1]).unwrap();
        if square {
            let b = craft_geom::kurbo::Shape::bounding_box(&outline);
            assert!((b.x1 - 100.0).abs() < 1e-6, "the outline is cut to the square: {b:?}");
        } else {
            assert!(outline.elements().is_empty(), "nothing is drawn, so nothing is outlined");
        }
    }
}

/// In a dynamic symbol's art, an object in a clipping layer whose clipping path has a live effect
/// is picked and outlined in the region the effect gives the clipping path. In Outline view, and
/// when Preview is off for the layer in the art or for the layer the instance is on, the plain
/// clipping path counts, as the canvas draws it. An effect that leaves no region leaves no outline.
#[test]
fn a_symbol_part_follows_the_region_its_clipping_layers_effects_give_it() {
    set_clip_region(moved_clip_region);
    // The instance of a symbol whose art is a clipping layer; `preview` is the Preview of that
    // layer and of the document layer the instance is on.
    let instance = |effect: &str, preview: [bool; 2]| {
        let mut d = Document::new(300.0, 200.0);
        if let NodeKind::Layer { preview: p, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
            *p = preview[1];
        }
        let l = d.layers[0].id;
        let (mut mask, art) = half_clipped(&mut d);
        mask.appearance.effects.push(crate::Effect { id: effect.into(), ..test_move() });
        let mut layer = Node::layer(d.alloc_id(), "Masked", crate::LayerColor::Preset(2));
        if let NodeKind::Layer { children, preview: p, .. } = &mut layer.kind {
            (*children, *p) = (vec![Arc::new(mask), Arc::new(art)], preview[0]);
        }
        layer.set_clips(true);
        let root = Node::group(d.alloc_id(), vec![Arc::new(layer)]);
        d.symbols.push(crate::Symbol { dynamic: true, name: "Clipped".into(), art: Arc::new(root) });
        let inst = d.alloc_id();
        d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
        (d, inst)
    };
    let outline_box = |d: &Document, inst: NodeId, opt: HitOptions| {
        let o = symbol_part_outline_in_view(d, d.node(inst).unwrap(), &[0, 1], opt).unwrap();
        craft_geom::kurbo::Shape::bounding_box(&o)
    };
    let opt = HitOptions::default();
    let (d, inst) = instance("test.move", [true, true]);
    let n = d.node(inst).unwrap();
    assert_eq!(symbol_part_at(&d, n, Point::new(150.0, 50.0), opt), Some(vec![0, 1]), "in the moved region");
    assert_eq!(symbol_part_at(&d, n, Point::new(50.0, 50.0), opt), None, "where the clipping path was");
    let b = outline_box(&d, inst, opt);
    assert!((b.x0 - 100.0).abs() < 1e-6 && (b.x1 - 200.0).abs() < 1e-6, "the outline is cut to the moved region: {b:?}");
    let b = outline_box(&d, inst, HitOptions { outline: true, ..opt });
    assert!(b.x0.abs() < 1e-6 && (b.x1 - 200.0).abs() < 1e-6, "in Outline view, the whole art: {b:?}");
    // With Preview off, the canvas draws the whole art in outline: its top edge counts past the
    // clipping path too.
    for (preview, what) in [([false, true], "the layer in the art"), ([true, false], "the layer the instance is on")] {
        let (d, inst) = instance("test.move", preview);
        let n = d.node(inst).unwrap();
        assert_eq!(symbol_part_at(&d, n, Point::new(50.0, 0.5), opt), Some(vec![0, 1]), "on the edge the canvas draws, Preview off for {what}");
        assert_eq!(symbol_part_at(&d, n, Point::new(150.0, 0.5), opt), Some(vec![0, 1]), "past the plain clipping path, Preview off for {what}");
        assert_eq!(symbol_part_at(&d, n, Point::new(150.0, 50.0), opt), None, "inside the unfilled outline, Preview off for {what}");
        let b = outline_box(&d, inst, opt);
        assert!(b.x0.abs() < 1e-6 && (b.x1 - 200.0).abs() < 1e-6, "Preview off for {what}: the whole art: {b:?}");
    }
    // An effect that leaves the clipping path no region hides the art: no pick and no outline.
    let (d, inst) = instance("test.empty", [true, true]);
    let n = d.node(inst).unwrap();
    assert_eq!(symbol_part_at(&d, n, Point::new(50.0, 50.0), opt), None);
    assert!(symbol_part_outline(&d, n, &[0, 1]).unwrap().elements().is_empty(), "nothing is drawn, so nothing is outlined");
}

fn assert_preview_off_symbol_contours(d: &mut Document, g: NodeId, inst: NodeId, opt: HitOptions, edge: Rect, past: Rect) {
    let at = |d: &Document, x: f64, y: f64, opt: HitOptions| hit_test(d, Point::new(x, y), opt).map(|h| h.leaf);
    if let NodeKind::Layer { preview, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
        *preview = false;
    }
    assert_eq!(at(d, 150.0, 50.0, opt), None, "Preview off");
    assert_eq!(at(d, 150.0, 0.0, opt), Some(inst), "Preview off exposes the contour");
    assert_eq!(marquee(d, edge, None, false), [g], "Preview off");
    assert_eq!(marquee_in_view(d, edge, None, true, false, false), [inst]);
    assert!(marquee(d, past, None, false).is_empty());
}

/// A symbol instance whose art holds a clip group or a clipping layer with a live effect that moves
/// its clipping path is clicked, and touched by a marquee, where the moved region shows the art past
/// the art's box: inside a group, nested in another symbol's art, moved and scaled. In Outline view
/// and below a layer whose Preview is off, queries follow the drawn contours. Where the art is
/// hidden or no region is left, only the box counts.
#[test]
fn a_symbol_instance_is_hit_where_a_moved_clipping_path_in_its_art_shows_the_art() {
    use craft_geom::Affine;
    set_clip_region(moved_clip_region);
    // `effect` on the clipping path of a clip group (a clipping layer with `layer`), whose art is
    // shown when `shown`; `xf` places the instance, which with `nest` shows a symbol whose art holds
    // an instance of the clipped symbol. The instance is in a group: the group, the instance.
    let build = |effect: &str, xf: Affine, nest: bool, shown: bool, layer: bool| {
        let mut d = Document::new(600.0, 400.0);
        let l = d.layers[0].id;
        let (mut mask, mut art) = half_clipped(&mut d);
        mask.appearance.effects.push(crate::Effect { id: effect.into(), ..test_move() });
        art.visible = shown;
        let mut clip = if layer {
            let mut layer = Node::layer(d.alloc_id(), "Masked", crate::LayerColor::Preset(2));
            if let NodeKind::Layer { children, .. } = &mut layer.kind {
                *children = vec![Arc::new(mask), Arc::new(art)];
            }
            layer
        } else {
            Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)])
        };
        clip.set_clips(true);
        let root = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
        d.symbols.push(crate::Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(root) });
        let mut symbol = "Clipped";
        if nest {
            let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::IDENTITY });
            let root = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
            d.symbols.push(crate::Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(root) });
            symbol = "Outer";
        }
        let (g, inst) = (d.alloc_id(), d.alloc_id());
        let instance = Node::new(inst, NodeKind::SymbolInstance { symbol: symbol.into(), xf });
        d.insert(Some(l), 0, Node::group(g, vec![Arc::new(instance)])).unwrap();
        (d, g, inst)
    };
    let opt = HitOptions::default();
    let outline = HitOptions { outline: true, ..opt };
    let at = |d: &Document, x: f64, y: f64, opt: HitOptions| hit_test(d, Point::new(x, y), opt).map(|h| h.leaf);
    // Across the art's top edge in the moved region, and past the art's right end.
    let (edge, past) = (Rect::new(140.0, -5.0, 160.0, 5.0), Rect::new(240.0, -5.0, 260.0, 5.0));
    for layer in [false, true] {
        let (d, g, inst) = build("test.move", Affine::IDENTITY, false, true, layer);
        assert_eq!(at(&d, 150.0, 50.0, opt), Some(inst), "in the moved region, layer {layer}");
        assert_eq!(hit_test(&d, Point::new(150.0, 50.0), opt).map(|h| h.top_object(None)), Some(g));
        assert_eq!(at(&d, 50.0, 50.0, opt), Some(inst), "in the box");
        assert_eq!(at(&d, 250.0, 50.0, opt), None, "past the art");
        assert_eq!(at(&d, 150.0, 150.0, opt), None, "below the art");
        assert_eq!(at(&d, 150.0, 50.0, outline), None, "Outline view draws the plain clipping path");
        assert_eq!(marquee(&d, edge, None, false), [g], "layer {layer}");
        assert_eq!(marquee(&d, edge, None, true), [inst], "layer {layer}");
        assert!(marquee(&d, past, None, false).is_empty());
        assert_eq!(at(&d, 150.0, 0.0, outline), Some(inst), "Outline draws the exposed contour");
        assert_eq!(marquee_in_view(&d, edge, None, false, true, false), [g], "Outline view");
        assert_eq!(marquee_in_view(&d, edge, None, true, true, false), [inst]);
        assert!(marquee_in_view(&d, past, None, false, true, false).is_empty());
    }
    // Preview off for the layer the instance is on.
    let (mut d, g, inst) = build("test.move", Affine::IDENTITY, false, true, false);
    assert_preview_off_symbol_contours(&mut d, g, inst, opt, edge, past);
    // Moved, scaled (the region moves 100 pt from the placed clipping path) and nested.
    let (d, _, inst) = build("test.move", Affine::translate((10.0, 20.0)), false, true, false);
    assert_eq!(at(&d, 160.0, 70.0, opt), Some(inst), "moved");
    let (d, _, inst) = build("test.move", Affine::scale(2.0), false, true, false);
    assert_eq!(at(&d, 250.0, 100.0, opt), Some(inst), "scaled");
    assert_eq!(at(&d, 350.0, 100.0, opt), None, "scaled, past the region");
    let (d, g, inst) = build("test.move", Affine::IDENTITY, true, true, false);
    assert_eq!(at(&d, 150.0, 50.0, opt), Some(inst), "nested");
    assert_eq!(marquee(&d, edge, None, false), [g], "nested");
    assert_eq!(at(&d, 150.0, 50.0, outline), None, "nested Outline interior");
    assert_eq!(at(&d, 150.0, 0.0, outline), Some(inst), "nested Outline contour");
    assert_eq!(marquee_in_view(&d, edge, None, false, true, false), [g], "nested Outline");
    assert!(marquee_in_view(&d, past, None, false, true, false).is_empty());
    // Hidden art, and an effect that leaves no region: clicks find only the box. The marquee still
    // touches the moved clipping path on the edge of its region, as in a clip group, unless no
    // region is left.
    for (effect, shown) in [("test.move", false), ("test.empty", true)] {
        let (d, g, inst) = build(effect, Affine::IDENTITY, false, shown, false);
        assert_eq!(at(&d, 150.0, 50.0, opt), None, "{effect}, shown {shown}");
        assert_eq!(at(&d, 50.0, 50.0, opt), Some(inst), "{effect}, shown {shown}: in the box");
        let touched: &[NodeId] = if shown { &[] } else { &[g] };
        assert_eq!(marquee(&d, edge, None, false), touched, "{effect}, shown {shown}");
    }
}

/// A click on the stroke of a symbol's art where it paints past the instance's box selects the
/// instance; past the stroke, and in Outline view, it does not.
#[test]
fn a_symbol_instance_is_hit_on_the_stroke_of_its_art_past_its_box() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    // A 20 pt stroke reaches 10 pt past the 0..100 square.
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 20.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look);
    let art = Node::group(d.alloc_id(), vec![Arc::new(square)]);
    d.symbols.push(crate::Symbol { dynamic: false, name: "Stroked".into(), art: Arc::new(art) });
    let inst = d.alloc_id();
    let xf = craft_geom::Affine::IDENTITY;
    d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Stroked".into(), xf })).unwrap();
    let at = |x: f64, opt: HitOptions| hit_test(&d, Point::new(x, 50.0), opt).map(|h| h.leaf);
    assert_eq!(at(108.0, HitOptions::default()), Some(inst), "on the stroke past the box");
    assert_eq!(at(50.0, HitOptions::default()), Some(inst), "in the box");
    assert_eq!(at(116.0, HitOptions::default()), None, "past the stroke");
    assert_eq!(at(108.0, HitOptions { outline: true, ..HitOptions::default() }), None, "Outline view");
}

/// A symbol's art on a layer of the symbol whose Preview is off is hit in outline, unless the
/// click sets [`HitOptions::ignore_layer_preview`]: then the stroke past the instance's box hits.
#[test]
fn ignore_layer_preview_reaches_symbol_art_on_a_preview_off_layer() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    // A 20 pt stroke reaches 10 pt past the 0..100 square.
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 20.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look);
    let mut layer = Node::layer(d.alloc_id(), "Art", crate::LayerColor::Preset(2));
    if let NodeKind::Layer { children, preview, .. } = &mut layer.kind {
        *children = vec![Arc::new(square)];
        *preview = false;
    }
    let art = Node::group(d.alloc_id(), vec![Arc::new(layer)]);
    d.symbols.push(crate::Symbol { dynamic: false, name: "Stroked".into(), art: Arc::new(art) });
    let inst = d.alloc_id();
    let xf = craft_geom::Affine::IDENTITY;
    d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Stroked".into(), xf })).unwrap();
    let at = |x: f64, opt: HitOptions| hit_test(&d, Point::new(x, 50.0), opt).map(|h| h.leaf);
    let painted = HitOptions { ignore_layer_preview: true, ..HitOptions::default() };
    assert_eq!(at(108.0, HitOptions::default()), None, "Preview off: in outline");
    assert_eq!(at(108.0, painted), Some(inst), "ignore_layer_preview: on the stroke past the box");
    assert_eq!(at(116.0, painted), None, "past the stroke");
}

/// Outside a symbol instance's box, an instance nested in its art counts where its own art is, not
/// anywhere in its box: a click or a marquee on empty space in the nested box, where a moved
/// clipping path shows the art past the outer box, selects nothing, and on art drawn there it
/// selects the outer instance.
#[test]
fn a_nested_symbol_instances_box_past_the_outer_box_is_not_a_hit() {
    set_clip_region(moved_clip_region);
    // `Two` draws squares at the corners of 0..200 × 0..100, and with `middle` one at 140..160 ×
    // 40..60. The outer symbol clips an instance of it to 0..100 × 0..100, which `test.move` moves
    // to 100..200: the outer box is 0..100, the nested box 0..200.
    let build = |middle: bool| {
        let mut d = Document::new(600.0, 400.0);
        let l = d.layers[0].id;
        let square = |d: &mut Document, r: Rect| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default_art()));
        let mut squares = vec![square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0)), square(&mut d, Rect::new(190.0, 90.0, 200.0, 100.0))];
        if middle {
            squares.push(square(&mut d, Rect::new(140.0, 40.0, 160.0, 60.0)));
        }
        group_symbol(&mut d, "Two", squares);
        let (mut mask, _) = half_clipped(&mut d);
        mask.appearance.effects.push(test_move());
        let nested = instance_of(&mut d, "Two");
        let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), nested]);
        clip.set_clips(true);
        group_symbol(&mut d, "Outer", vec![Arc::new(clip)]);
        let inst = d.alloc_id();
        d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Outer".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
        (d, inst)
    };
    let at = |d: &Document, x: f64, y: f64| hit_test(d, Point::new(x, y), HitOptions::default()).map(|h| h.leaf);
    let inside = Rect::new(145.0, 45.0, 155.0, 55.0);
    let (d, inst) = build(false);
    assert_eq!(at(&d, 150.0, 50.0), None, "empty space in the nested box");
    assert!(marquee(&d, inside, None, false).is_empty(), "marquee on empty space in the nested box");
    assert_eq!(at(&d, 195.0, 95.0), Some(inst), "on the nested art past the outer box");
    assert_eq!(at(&d, 50.0, 50.0), Some(inst), "in the outer box");
    let (d, inst) = build(true);
    assert_eq!(at(&d, 150.0, 50.0), Some(inst), "on the nested art");
    // Across the middle square's left edge.
    assert_eq!(marquee(&d, Rect::new(135.0, 45.0, 145.0, 55.0), None, false), [inst], "marquee on the nested art");
}

/// Adds the symbol `Clipped`: a clip group whose clipping path's region `test.move` moves to
/// 100..200 × 0..100, past the 0..100 box, over a 0..200 × 0..100 rectangle shown when `shown`.
/// A click at (150, 50) hits an instance of it on the rectangle, or, with the rectangle hidden,
/// walks its art and finds nothing.
fn clipped_symbol(d: &mut Document, shown: bool) {
    set_clip_region(moved_clip_region);
    let (mut mask, mut art) = half_clipped(d);
    mask.appearance.effects.push(test_move());
    art.visible = shown;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    let root = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
    d.symbols.push(crate::Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(root) });
}

/// A symbol named `name` whose art is a group of `members`.
fn group_symbol(d: &mut Document, name: &str, members: Vec<Arc<Node>>) {
    let root = Node::group(d.alloc_id(), members);
    d.symbols.push(crate::Symbol { dynamic: false, name: name.into(), art: Arc::new(root) });
}

/// An instance of the symbol named `symbol`, not moved.
fn instance_of(d: &mut Document, symbol: &str) -> Arc<Node> {
    Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY }))
}

/// 30 small squares at the origin, which a click at (150, 50) passes by.
fn far_squares(d: &mut Document) -> Vec<Arc<Node>> {
    (0..30).map(|_| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art()))).collect()
}

/// Runs `f` with [`ArtWalk`] allowing `limit` objects, and returns its result with how many
/// leaves [`hit_leaf`] tested and how many instances' art was walked meanwhile.
fn with_art_limit<R>(limit: u64, f: impl FnOnce() -> R) -> (R, usize, usize) {
    ART_WALK_LIMIT.with(|c| c.set(Some(limit)));
    LEAVES_TESTED.with(|c| c.set(0));
    ARTS_WALKED.with(|c| c.set(0));
    let r = f();
    ART_WALK_LIMIT.with(|c| c.set(None));
    (r, LEAVES_TESTED.with(std::cell::Cell::get), ARTS_WALKED.with(std::cell::Cell::get))
}

/// One click visits at most the art walk's limit of objects in a chain of nested symbol
/// instances, though each level's art alone is well within it. A click on the art of an
/// instance nested in another is still found.
#[test]
fn a_click_walks_a_chain_of_nested_symbol_instances_within_one_limit() {
    // Level 0 is `Clipped`; each level above holds an instance of the level below and 30 squares:
    // 32 objects to visit at each level.
    let chain = |shown: bool| {
        let mut d = Document::new(600.0, 400.0);
        let l = d.layers[0].id;
        clipped_symbol(&mut d, shown);
        for level in 1..12 {
            let below = if level == 1 { "Clipped".to_string() } else { format!("Level {}", level - 1) };
            let mut members = vec![instance_of(&mut d, &below)];
            members.extend(far_squares(&mut d));
            group_symbol(&mut d, &format!("Level {level}"), members);
        }
        let inst = instance_of(&mut d, "Level 11");
        let id = inst.id;
        d.insert(Some(l), 0, Arc::unwrap_or_clone(inst)).unwrap();
        (d, id)
    };
    let at = |d: &Document, x: f64| hit_test(d, Point::new(x, 50.0), HitOptions::default()).map(|h| h.leaf);
    // Without one limit for the click, the miss walks the art of all 12 levels.
    let (d, inst) = chain(false);
    let (hit, _, arts) = with_art_limit(100, || at(&d, 150.0));
    assert_eq!(hit, None);
    assert!(arts <= 4, "{arts} levels walked");
    assert_eq!(with_art_limit(100, || at(&d, 50.0)).0, Some(inst), "in the box");
    // Past the limit, a click that the art would take finds only the box.
    let (d, inst) = chain(true);
    assert_eq!(with_art_limit(100, || at(&d, 150.0)).0, None, "past the limit");
    assert_eq!(at(&d, 150.0), Some(inst), "within the limit");
    // Two levels: a click on the inner instance's art is found within the limit.
    let mut d = Document::new(600.0, 400.0);
    let l = d.layers[0].id;
    clipped_symbol(&mut d, true);
    let inner = instance_of(&mut d, "Clipped");
    group_symbol(&mut d, "Outer", vec![inner]);
    let inst = instance_of(&mut d, "Outer");
    let id = inst.id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(inst)).unwrap();
    assert_eq!(with_art_limit(100, || at(&d, 150.0)).0, Some(id), "nested");
}

/// One click, and one marquee, visit at most the art walk's limit of objects in art that repeats
/// one nested instance many times, though the art of each instance alone is well within it. A
/// click on one of the nested instances' art is still found.
#[test]
fn a_click_and_a_marquee_walk_repeated_nested_symbol_instances_within_one_limit() {
    // 50 instances of `Clipped` in one symbol's art, its rectangle shown when `shown`.
    let repeated = |shown: bool| {
        let mut d = Document::new(600.0, 400.0);
        let l = d.layers[0].id;
        clipped_symbol(&mut d, shown);
        let members = (0..50).map(|_| instance_of(&mut d, "Clipped")).collect();
        group_symbol(&mut d, "Repeated", members);
        let inst = instance_of(&mut d, "Repeated");
        let id = inst.id;
        d.insert(Some(l), 0, Arc::unwrap_or_clone(inst)).unwrap();
        (d, id)
    };
    let (d, inst) = repeated(false);
    // Without one limit for the click, the miss walks the art of all 51 instances. The outer art
    // takes 1 object of the 100, and each nested instance with its art 4.
    let (hit, _, arts) = with_art_limit(100, || hit_test(&d, Point::new(150.0, 50.0), HitOptions::default()).map(|h| h.leaf));
    assert_eq!(hit, None);
    assert!(arts <= 26, "{arts} instances' art walked");
    // Select Behind over 60 instances of `Clipped` on the layer shares one limit too: each walk
    // takes 3 objects of the 100.
    let mut stack = Document::new(600.0, 400.0);
    let l = stack.layers[0].id;
    clipped_symbol(&mut stack, false);
    for _ in 0..60 {
        let inst = instance_of(&mut stack, "Clipped");
        stack.insert(Some(l), 0, Arc::unwrap_or_clone(inst)).unwrap();
    }
    let (behind, _, arts) = with_art_limit(100, || objects_at(&stack, Point::new(150.0, 50.0), HitOptions::default(), None));
    assert!(behind.is_empty());
    assert!(arts <= 34, "Select Behind: {arts} instances' art walked");
    // Without one limit for the marquee, it places the art of all 51 instances, inside the moved
    // region (within each instance's reach and outside its box). Placing the outer art takes 51
    // objects of the 100, and each nested art 4.
    let inside = Rect::new(140.0, 40.0, 160.0, 60.0);
    let (touched, _, arts) = with_art_limit(100, || marquee(&d, inside, None, false));
    assert!(touched.is_empty());
    assert!(arts <= 14, "{arts} instances' art placed");
    assert_eq!(with_art_limit(100, || marquee(&d, Rect::new(40.0, 40.0, 60.0, 60.0), None, false)).0, [inst], "in the box");
    // A click and a marquee on the nested instances' art are found within the limit.
    let (d, inst) = repeated(true);
    assert_eq!(with_art_limit(100, || hit_test(&d, Point::new(150.0, 50.0), HitOptions::default()).map(|h| h.leaf)).0, Some(inst), "click");
    let edge = Rect::new(140.0, -5.0, 160.0, 5.0);
    assert_eq!(with_art_limit(100, || marquee(&d, edge, None, false)).0, [inst], "marquee across the art's edge");
}

/// The members of an Intertwine group in symbol art count toward the art walk's limit of objects
/// for a click, as the members of a plain group do. A click on a member's path past the instance's
/// box is still found within the limit.
#[test]
fn a_click_counts_the_members_of_an_intertwine_group_in_symbol_art_toward_one_limit() {
    set_clip_region(moved_clip_region);
    // A clip group whose clipping region `test.move` moves to 100..200 × 0..100, past the 0..100
    // box, over an Intertwine group of 200 squares at 140..160 × 40..60.
    let mut d = Document::new(600.0, 400.0);
    let l = d.layers[0].id;
    let (mut mask, _) = half_clipped(&mut d);
    mask.appearance.effects.push(test_move());
    let squares = (0..200)
        .map(|_| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(140.0, 40.0, 160.0, 60.0)), Appearance::default_art())))
        .collect();
    let woven = Arc::new(Node::new(d.alloc_id(), NodeKind::Intertwine { children: squares }));
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), woven]);
    clip.set_clips(true);
    group_symbol(&mut d, "Woven", vec![Arc::new(clip)]);
    let inst = instance_of(&mut d, "Woven");
    let id = inst.id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(inst)).unwrap();
    let opt = HitOptions { path_only: true, ..HitOptions::default() };
    let at = |x: f64| hit_test(&d, Point::new(x, 50.0), opt).map(|h| h.leaf);
    // Inside the squares and away from their paths, every member is tested and none is hit.
    let (hit, leaves, _) = with_art_limit(100, || at(150.0));
    assert_eq!(hit, None);
    assert!(leaves <= 100, "{leaves} leaves tested");
    assert_eq!(with_art_limit(100, || at(140.0)).0, Some(id), "on the squares' paths");
}

/// Whether a symbol instance's fill or stroke effects reshape its art, for these tests: when
/// [`painted_far_away`] gives it shapes.
fn reshapes_when_painted(n: &Node) -> bool {
    !painted_far_away(None, n).is_empty()
}

/// An instance of the symbol named `symbol`, not moved, whose fill has a geometry effect:
/// [`reshapes_when_painted`] holds for it when the name starts with "Painted", so a part pick and a
/// part outline walk its art as drawn with its fill's effects ([`InstanceArt::drawn`]).
fn painted_instance_of(d: &mut Document, symbol: &str) -> Arc<Node> {
    let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY });
    n.appearance = Appearance::default_art().into();
    let offset = crate::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 10}), visible: true };
    n.appearance.items[0].effects_mut().push(offset);
    Arc::new(n)
}

/// Five levels of symbols: "Painted 0" is a 1 pt square, and each level above holds 8 instances
/// of the level below whose fills have a geometry effect. Returns the id of an instance of
/// "Painted 4" on the layer.
fn painted_chain(d: &mut Document) -> NodeId {
    let l = d.layers[0].id;
    let dot = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art());
    d.symbols.push(crate::Symbol { dynamic: false, name: "Painted 0".into(), art: Arc::new(dot) });
    for level in 1..5 {
        let members = (0..8).map(|_| painted_instance_of(d, &format!("Painted {}", level - 1))).collect();
        group_symbol(d, &format!("Painted {level}"), members);
    }
    let inst = instance_of(d, "Painted 4");
    let id = inst.id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(inst)).unwrap();
    id
}

/// The outline of a part of a dynamic symbol's instance visits at most the art walk's limit of
/// objects, though the part is an instance whose art, drawn with its fill's effects, nests
/// instances 3 levels deep, 8 at each level. Within the limit every square is outlined.
#[test]
fn a_parts_outline_walks_nested_reshaped_symbol_instances_within_one_limit() {
    set_image_paint(painted_far_away);
    set_instance_reshapes(reshapes_when_painted);
    let mut d = Document::new(600.0, 400.0);
    let id = painted_chain(&mut d);
    let n = d.node(id).unwrap();
    let squares = |o: &BezPath| o.elements().iter().filter(|e| matches!(e, craft_geom::kurbo::PathEl::MoveTo(_))).count();
    // Part [0] is an instance of "Painted 3": 8 × 8 × 8 squares.
    assert_eq!(squares(&symbol_part_outline(&d, n, &[0]).unwrap()), 512, "within the limit");
    let (outline, _, arts) = with_art_limit(100, || symbol_part_outline(&d, n, &[0]).unwrap());
    assert!(squares(&outline) < 100, "{} squares outlined", squares(&outline));
    assert!(arts < 100, "{arts} instances' art walked");
}

/// A part pick in a dynamic symbol's instance visits at most the art walk's limit of objects of
/// nested instances whose art, drawn with their fills' effects, is walked: in a chain of nested
/// instances, and in instances whose clip groups the click misses, where only the clip group
/// itself is tested. A click on the clipped art of a nested instance is still found.
#[test]
fn a_part_pick_walks_nested_reshaped_symbol_instances_within_one_limit() {
    set_image_paint(painted_far_away);
    set_instance_reshapes(reshapes_when_painted);
    let mut d = Document::new(600.0, 400.0);
    let id = painted_chain(&mut d);
    let opt = HitOptions::default();
    let (hit, _, arts) = with_art_limit(100, || symbol_part_at(&d, d.node(id).unwrap(), Point::new(150.0, 50.0), opt));
    assert_eq!(hit, None);
    assert!(arts <= 40, "chain: {arts} instances' art walked");
    // 30 instances of a clip group whose 10 pt clipping path holds 40 squares: 42 objects each.
    let mut d = Document::new(600.0, 400.0);
    let l = d.layers[0].id;
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    let mut members = vec![Arc::new(mask)];
    members.extend((0..40).map(|_| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art()))));
    let mut clip = Node::group(d.alloc_id(), members);
    clip.set_clips(true);
    d.symbols.push(crate::Symbol { dynamic: false, name: "Painted clip".into(), art: Arc::new(clip) });
    let members = (0..30).map(|_| painted_instance_of(&mut d, "Painted clip")).collect();
    group_symbol(&mut d, "Clips", members);
    let inst = instance_of(&mut d, "Clips");
    let id = inst.id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(inst)).unwrap();
    let n = d.node(id).unwrap();
    let (hit, _, arts) = with_art_limit(300, || symbol_part_at(&d, n, Point::new(150.0, 50.0), opt));
    assert_eq!(hit, None);
    assert!(arts <= 8, "clip groups: {arts} instances' art walked");
    assert_eq!(with_art_limit(300, || symbol_part_at(&d, n, Point::new(2.0, 2.0), opt)).0, Some(vec![29]), "the clipped art");
}

/// The outline of a part of a dynamic symbol's instance leaves out the hidden objects in the art of
/// an instance nested in the part whose fill's effects reshape it, as a part pick passes over them.
#[test]
fn a_parts_outline_leaves_out_hidden_art_of_nested_reshaped_symbol_instances() {
    use craft_geom::kurbo::Shape;
    set_image_paint(painted_far_away);
    set_instance_reshapes(reshapes_when_painted);
    let mut d = Document::new(600.0, 400.0);
    let l = d.layers[0].id;
    let shown = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art());
    let mut hidden = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 50.0, 60.0, 60.0)), Appearance::default_art());
    hidden.visible = false;
    group_symbol(&mut d, "Painted hidden", vec![Arc::new(shown), Arc::new(hidden)]);
    let member = painted_instance_of(&mut d, "Painted hidden");
    group_symbol(&mut d, "Hides", vec![member]);
    let inst = instance_of(&mut d, "Hides");
    let id = inst.id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(inst)).unwrap();
    let n = d.node(id).unwrap();
    assert_eq!(symbol_part_at(&d, n, Point::new(55.0, 55.0), HitOptions::default()), None, "the hidden square is not picked");
    let outline = symbol_part_outline(&d, n, &[0]).unwrap();
    let squares = outline.elements().iter().filter(|e| matches!(e, craft_geom::kurbo::PathEl::MoveTo(_))).count();
    assert_eq!(squares, 1, "only the shown square is outlined");
    assert!(outline.bounding_box().x1 <= 1.0, "the outline reaches {:?}", outline.bounding_box());
}

/// In a dynamic symbol's art that placing through its 9-slice guides could make more than
/// [`crate::MAX_SYMBOL_NODES`] objects of, Direct Selection picks and outlines nothing, as the
/// canvas draws nothing of it. At the art's natural size the same art is picked.
#[test]
fn symbol_art_past_the_object_limit_picks_nothing() {
    use vectorcraft_color::{Gradient, GradientPaint};
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let leaf = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art()));
    let inner = Arc::new(Node::group(d.alloc_id(), vec![leaf; 1_800]));
    let mut mask = crate::OpacityMask::new(Node::group(d.alloc_id(), vec![inner; 1_800]), true);
    mask.linked = false;
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    // Drawn in six cells, each with its own copy of the mask's 3,240,000 squares.
    let mut big = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::basic(gradient, Paint::None, 0.0));
    big.extras_mut().mask = Some(Box::new(mask));
    let plain = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 50.0, 100.0, 100.0)), Appearance::default_art());
    let root = Node::group(d.alloc_id(), vec![Arc::new(plain), Arc::new(big)]);
    d.symbols.push(crate::Symbol { dynamic: true, name: "Big".into(), art: Arc::new(root) });
    d.set_symbol_nine_slice("Big", Some(crate::SymbolNineSlice::default()));
    let scaled = d.alloc_id();
    let natural = d.alloc_id();
    let xf = craft_geom::Affine::scale_non_uniform(2.0, 1.5);
    d.insert(Some(l), 0, Node::new(scaled, NodeKind::SymbolInstance { symbol: "Big".into(), xf })).unwrap();
    d.insert(Some(l), 0, Node::new(natural, NodeKind::SymbolInstance { symbol: "Big".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    assert!(d.place_symbol_art("Big", &d.symbols[0].art, xf).is_none(), "the art is past the limit");
    let opt = HitOptions::default();
    let n = d.node(scaled).unwrap();
    assert_eq!(symbol_part_at(&d, n, Point::new(100.0, 110.0), opt), None, "the plain square");
    assert_eq!(symbol_part_at(&d, n, Point::new(100.0, 40.0), opt), None, "the masked path");
    assert!(symbol_part_outline(&d, n, &[0]).is_none());
    assert!(symbol_part_outline(&d, n, &[1]).is_none());
    let n = d.node(natural).unwrap();
    assert_eq!(symbol_part_at(&d, n, Point::new(50.0, 75.0), opt), Some(vec![0]));
    assert!(symbol_part_outline(&d, n, &[0]).is_some());
}

/// The clipping path in a 9-slice instance's art is outlined, and its fill picked, in the shape it
/// is drawn in, whatever paints it: not in the boxes of the cells it reaches.
#[test]
fn a_clipping_path_in_9_slice_art_is_picked_in_the_shape_it_clips_to() {
    use vectorcraft_color::{Gradient, GradientPaint};
    let place = |fill: Paint| {
        let mut d = Document::new(400.0, 400.0);
        let mut mask = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0));
        mask.set_clipping_path(true);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), Appearance::default_art());
        let mut clip = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(mask)]);
        clip.set_clips(true);
        let root = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
        d.symbols.push(crate::Symbol { dynamic: true, name: "Badge".into(), art: Arc::new(root) });
        d.set_symbol_nine_slice("Badge", Some(crate::SymbolNineSlice::default()));
        let xf = craft_geom::Affine::scale_non_uniform(2.0, 1.5);
        let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf });
        (d, inst)
    };
    let (plain, plain_inst) = place(Paint::solid(Color::BLACK));
    let (d, inst) = place(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
    let outline = symbol_part_outline(&d, &inst, &[0, 1]);
    assert!(outline.is_some());
    assert_eq!(outline, symbol_part_outline(&plain, &plain_inst, &[0, 1]));
    assert_eq!(symbol_part_at(&d, &inst, Point::new(20.0, 75.0), HitOptions::default()), Some(vec![0, 1]));
}

/// Picking and outlining an object of a 9-slice instance's art, and placing that art, read the
/// symbol list once for each call, however many instances the art holds.
#[test]
fn picking_in_9_slice_art_reads_the_symbol_list_once() {
    let mut d = Document::new(400.0, 400.0);
    for i in 0..2_000 {
        let dot = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art());
        d.symbols.push(crate::Symbol { dynamic: false, name: format!("Dot {i}"), art: Arc::new(dot) });
    }
    // A frame, a group of 20 squares in its top left cell, and 20 instances of the dots across
    // the guides.
    let square = |d: &mut Document, x: f64, y: f64| {
        Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 4.0, y + 4.0)), Appearance::default_art()))
    };
    let corner: Vec<_> = (0..20).map(|i| square(&mut d, f64::from(i % 5) * 4.0, f64::from(i / 5) * 4.0)).collect();
    let dot = |d: &mut Document, i: u32| {
        let xf = craft_geom::Affine::translate((f64::from(i) * 4.5 + 5.0, 48.0)) * craft_geom::Affine::scale(4.0);
        Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("Dot {i}"), xf }))
    };
    let across: Vec<_> = (0..20).map(|i| dot(&mut d, i)).collect();
    let frame = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art()));
    let mut kids = vec![frame, Arc::new(Node::group(d.alloc_id(), corner))];
    kids.extend(across);
    let root = Node::group(d.alloc_id(), kids);
    d.symbols.push(crate::Symbol { dynamic: true, name: "Panel".into(), art: Arc::new(root) });
    d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
    let xf = craft_geom::Affine::scale_non_uniform(2.0, 1.5);
    let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf });
    let art = d.symbols[2_000].art.clone();
    let symbols = d.symbols.len();
    let read = || crate::symbols::SYMBOLS_READ.with(std::cell::Cell::get);
    let reads = |f: &dyn Fn()| {
        let before = read();
        f();
        read() - before
    };
    // Picking also tests the placed art with boxes of its own, as a click outside symbols does.
    let n = reads(&|| assert_eq!(symbol_part_at(&d, &inst, Point::new(2.0, 2.0), HitOptions::default()).map(|p| p[0]), Some(1)));
    assert!(n <= 2 * symbols, "picking read {n} symbols");
    let n = reads(&|| assert!(symbol_part_outline(&d, &inst, &[2]).is_some()));
    assert!(n <= symbols, "outlining read {n} symbols");
    let n = reads(&|| assert!(d.place_symbol_art("Panel", &art, xf).is_some()));
    assert!(n <= symbols, "placing read {n} symbols");
    let n = reads(&|| assert!(d.place_symbol_art_unclipped("Panel", &art, xf).is_some()));
    assert!(n <= symbols, "placing without clips read {n} symbols");
}

/// A clip group that lies in one 9-slice cell is moved by that cell as one piece, everything in it
/// included, so an object in it is picked and outlined there even when placing that object through
/// the guides on its own would pass [`crate::MAX_SYMBOL_NODES`] objects.
#[test]
fn objects_of_a_clip_group_in_one_cell_are_placed_with_it() {
    use vectorcraft_color::{Gradient, GradientPaint};
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let leaf = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art()));
    let inner = Arc::new(Node::group(d.alloc_id(), vec![leaf; 1_800]));
    let mut mask = crate::OpacityMask::new(Node::group(d.alloc_id(), vec![inner; 1_800]), true);
    mask.linked = false;
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut big = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(gradient, Paint::None, 0.0));
    big.extras_mut().mask = Some(Box::new(mask));
    let clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(big.clone())]);
    group.set_clips(true);
    let frame = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let root = Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(group)]);
    d.symbols.push(crate::Symbol { dynamic: true, name: "Corner".into(), art: Arc::new(root) });
    d.set_symbol_nine_slice("Corner", Some(crate::SymbolNineSlice::default()));
    let inst = d.alloc_id();
    let xf = craft_geom::Affine::scale_non_uniform(2.0, 1.5);
    d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Corner".into(), xf })).unwrap();
    let m = d.symbol_slice_map("Corner", xf).unwrap();
    assert!(m.most_placed(&big, &d) > crate::MAX_SYMBOL_NODES, "the object alone is past the limit");
    assert!(d.place_symbol_art("Corner", &d.symbols[0].art, xf).is_some(), "the art is drawn");
    let n = d.node(inst).unwrap();
    assert_eq!(symbol_part_at(&d, n, Point::new(10.0, 10.0), HitOptions::default()), Some(vec![1, 1]));
    let b = craft_geom::kurbo::Shape::bounding_box(&symbol_part_outline(&d, n, &[1, 1]).unwrap());
    assert!((b.x1 - 20.0).abs() < 1e-6 && (b.y1 - 20.0).abs() < 1e-6, "cut to the clip in its corner: {b:?}");
}

/// In a dynamic symbol's art, Direct Selection does not pick a Shaper group's original shapes,
/// which the canvas does not draw: a click over an original shape whose face the group erased
/// picks nothing, and a click over the face it shows picks the face.
#[test]
fn a_shaper_groups_original_shapes_in_symbol_art_are_not_picked() {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0));
    let a = Node::path(d.alloc_id(), square(0.0), Appearance::default_art());
    let b = Node::path(d.alloc_id(), square(50.0), Appearance::default_art());
    let mut sources = Node::group(d.alloc_id(), vec![Arc::new(a), Arc::new(b)]);
    sources.name = Some(crate::shaper::SOURCES.into());
    sources.opacity = 0.0;
    let mut face = Node::path(d.alloc_id(), square(0.0), Appearance::default_art());
    face.name = Some(format!("{}0", crate::shaper::FILL_PREFIX));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(sources), Arc::new(face)]);
    group.extras_mut().shaper = Some(Box::default());
    let root = Node::group(d.alloc_id(), vec![Arc::new(group)]);
    d.symbols.push(crate::Symbol { dynamic: true, name: "Shaped".into(), art: Arc::new(root) });
    let inst = d.alloc_id();
    d.insert(Some(l), 0, Node::new(inst, NodeKind::SymbolInstance { symbol: "Shaped".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    let n = d.node(inst).unwrap();
    let opt = HitOptions::default();
    assert_eq!(symbol_part_at(&d, n, Point::new(130.0, 50.0), opt), None, "over the erased original shape");
    assert_eq!(symbol_part_at(&d, n, Point::new(50.0, 50.0), opt), Some(vec![0, 1]), "over the shown face");
}

/// A hover over empty canvas past many plain paths reads each path's effects once, and the layer's
/// once.
#[test]
fn hovers_past_plain_paths_read_each_paths_effects_once() {
    set_drawn_art(shifted_art);
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    let paths = 100;
    for i in 0..paths {
        let n = square(&mut d, (i % 10) as f64 * 60.0, (i / 10) as f64 * 60.0);
        d.insert(Some(l), 0, n).unwrap();
    }
    let reads = || OWN_EFFECTS_READ.with(std::cell::Cell::get);
    let before = reads();
    assert!(hit_test(&d, Point::new(900.0, 900.0), HitOptions::default()).is_none());
    let read = reads() - before;
    assert_eq!(read, paths + 1, "each path's effects and the layer's are read once");
    assert!(hit_at(&d, 25.0, 25.0, HitOptions::default()).is_some(), "a square is still hit");
}

/// A compound shape in a clipping path needs its area measured though nothing has an effect; one
/// that is hidden, or that a clip group clips, does not.
#[test]
fn a_compound_shape_in_a_clipping_path_needs_its_region_measured() {
    let mut d = Document::new(300.0, 300.0);
    let members = vec![Arc::new(square(&mut d, 0.0, 0.0)), Arc::new(square(&mut d, 20.0, 0.0))];
    let mut shape = Node::group(d.alloc_id(), members);
    assert!(!needs_region(&shape), "a plain group");
    shape.extras_mut().compound_shape = true;
    assert!(needs_region(&shape));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(shape.clone())]);
    assert!(needs_region(&group), "a member of a group");
    if let Some(ch) = group.children_mut() {
        Arc::make_mut(&mut ch[0]).visible = false;
    }
    assert!(!needs_region(&group), "a hidden member");
    let mask = Arc::new(square(&mut d, 0.0, 0.0));
    let mut nested = Node::group(d.alloc_id(), vec![mask, Arc::new(shape)]);
    nested.set_clips(true);
    assert!(!needs_region(&nested), "art that a clip group clips");
}

/// So does a live object that holds a compound shape or a group with a Pathfinder effect, and a Repeater
/// whose boundary's effects distort its copies, on its own or in another live object.
#[test]
fn a_live_clipping_path_that_reshapes_its_art_needs_its_region_measured() {
    let mut d = Document::new(300.0, 300.0);
    let holding = |d: &mut Document, member: Node| Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(member)] });
    let plain = square(&mut d, 0.0, 0.0);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(plain.clone())]);
    assert!(!needs_region(&holding(&mut d, group.clone())), "a plain group");
    let mut shape = group.clone();
    shape.extras_mut().compound_shape = true;
    assert!(needs_region(&holding(&mut d, shape)), "a compound shape");
    group.appearance.effects.push(crate::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    assert!(needs_region(&holding(&mut d, group)), "a Pathfinder effect");

    let mut spec = crate::RepeatSpec::repeater(vec![Arc::new(plain)], Arc::new(square(&mut d, 0.0, 0.0)));
    let repeater = Node::new(d.alloc_id(), NodeKind::Repeat(spec.clone()));
    assert!(!needs_region(&repeater), "a plain Repeater");
    let crate::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    grid.boundary_distortion = Some(Box::new(crate::repeater::BoundaryDistortion { outline: None, effects: vec![test_move()] }));
    let distorted = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
    assert!(needs_region(&distorted), "a distorted Repeater");
    assert!(needs_region(&holding(&mut d, distorted)), "a distorted Repeater in a live object");
}

/// Whether a compound clipping path, or a compound path, has a live effect is settled by the first
/// object found with one: the members after it are not read.
#[test]
fn an_effect_on_a_compound_path_is_found_without_reading_its_members() {
    set_clip_region(moved_clip_region);
    set_drawn_art(shifted_art);
    let mut d = Document::new(1000.0, 1000.0);
    let members: Vec<_> = (0..100)
        .map(|i| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(i as f64, 0.0, i as f64 + 5.0, 5.0)), Default::default())))
        .collect();
    let mut mask = Node::new(d.alloc_id(), NodeKind::Compound { children: members, rule: FillRule::NonZero });
    mask.appearance.effects.push(test_move());
    let reads = || OWN_EFFECTS_READ.with(std::cell::Cell::get);
    let before = reads();
    assert!(has_effects(&mask));
    assert_eq!(reads() - before, 1, "the clipping path's own effect ends the search");
    let symbols = d.symbol_boxes();
    let before = reads();
    assert!(draws_effects(&symbols, &mask));
    assert_eq!(reads() - before, 1, "the compound path's own effect ends the search");
}

/// The pointer resting over empty canvas past many paths reads their anchors for their culling
/// boxes on the first hover only: the next hovers use the boxes the paths keep.
#[test]
fn hovers_past_many_paths_read_their_anchors_once() {
    use craft_geom::anchors::measured_control_anchors;
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    for i in 0..100 {
        let n = square(&mut d, (i % 10) as f64 * 60.0, (i / 10) as f64 * 60.0);
        d.insert(Some(l), 0, n).unwrap();
    }
    let empty = Point::new(900.0, 900.0);
    let before = measured_control_anchors();
    assert!(hit_test(&d, empty, HitOptions::default()).is_none());
    let first = measured_control_anchors() - before;
    assert!(first >= 400, "the first hover reads every square's anchors: {first}");
    for _ in 0..3 {
        assert!(hit_test(&d, empty, HitOptions::default()).is_none());
    }
    assert_eq!(measured_control_anchors() - before, first, "later hovers read no anchor");
    assert!(hit_at(&d, 25.0, 25.0, HitOptions::default()).is_some(), "a square is still hit");
}

fn touched_in_view(doc: &Document, points: &[Point], scope: Option<NodeId>, outline: bool, skip_guides: bool) -> Vec<NodeId> {
    touched_by_path(doc, points, PathTouchOptions { scope, outline, skip_guides, ..PathTouchOptions::default() })
}

#[test]
fn touched_by_path_hits_outlines_filled_interiors_and_group_leaves() {
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let unfilled = stroked(&mut d, &[(10.0, 10.0), (90.0, 10.0), (90.0, 90.0), (10.0, 90.0)], true);
    let filled = d.alloc_id();
    d.insert(Some(l), 99, Node::path(filled, shapes::rectangle(Rect::new(110.0, 10.0, 190.0, 90.0)), Appearance::default_art())).unwrap();
    let leaf_a = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(210.0, 10.0, 250.0, 50.0)), Appearance::default_art());
    let leaf_b = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(260.0, 10.0, 300.0, 50.0)), Appearance::default_art());
    let (leaf_a_id, leaf_b_id) = (leaf_a.id, leaf_b.id);
    let grp = Node::group(d.alloc_id(), vec![Arc::new(leaf_a), Arc::new(leaf_b)]);
    d.insert(Some(l), 99, grp).unwrap();

    // Drag strictly inside unfilled misses; inside filled hits (except in Outline view).
    let inside_unfilled = [Point::new(30.0, 40.0), Point::new(70.0, 60.0)];
    assert!(touched_in_view(&d, &inside_unfilled, None, false, false).is_empty());

    let inside_filled = [Point::new(130.0, 40.0), Point::new(170.0, 60.0)];
    assert_eq!(touched_in_view(&d, &inside_filled, None, false, false), [filled]);
    assert!(touched_in_view(&d, &inside_filled, None, true, false).is_empty(), "outline ignores fill");

    // Drag across unfilled edge, filled box, and only the first leaf in the group.
    let cross = [Point::new(0.0, 30.0), Point::new(230.0, 30.0)];
    assert_eq!(touched_in_view(&d, &cross, None, false, false), [unfilled, filled, leaf_a_id]);
    assert_ne!(leaf_a_id, leaf_b_id);
}

#[test]
fn touched_by_path_keeps_compounds_whole_and_respects_guides_and_clips() {
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;

    // Donut compound path: outer 0..100, hole 30..70 (EvenOdd).
    let outer = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let hole = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)), Appearance::default_art());
    let donut = d.alloc_id();
    d.insert(Some(l), 99, Node::new(donut, NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(hole)], rule: FillRule::EvenOdd })).unwrap();

    // Guide path at x=120..160.
    let guide = d.alloc_id();
    let mut gnode = Node::path(guide, shapes::rectangle(Rect::new(120.0, 10.0, 160.0, 90.0)), Appearance::default_art());
    if let NodeKind::Path { guide: g, .. } = &mut gnode.kind {
        *g = true;
    }
    d.insert(Some(l), 99, gnode).unwrap();

    // Clipped child extending beyond mask (mask 200..250, child 200..320).
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(200.0, 0.0, 250.0, 100.0)), Appearance::default_art());
    let child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(200.0, 20.0, 320.0, 80.0)), Appearance::default_art());
    let child_id = child.id;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(child)]);
    clip.set_clips(true);
    d.insert(Some(l), 99, clip).unwrap();

    // Inside the donut hole misses; crossing the outer edge picks the compound node id.
    let in_hole = [Point::new(40.0, 40.0), Point::new(60.0, 60.0)];
    assert!(touched_in_view(&d, &in_hole, None, false, false).is_empty());
    let cross_donut = [Point::new(10.0, 50.0), Point::new(50.0, 50.0)];
    assert_eq!(touched_in_view(&d, &cross_donut, None, false, false), [donut]);

    // Guide skipped when skip_guides is true, hit when false.
    let cross_guide = [Point::new(110.0, 50.0), Point::new(170.0, 50.0)];
    assert!(touched_in_view(&d, &cross_guide, None, false, true).is_empty());
    assert_eq!(touched_in_view(&d, &cross_guide, None, false, false), [guide]);

    // Outside the clip mask misses clipped portion; crossing inside the clip mask hits child_id.
    let outside_clip = [Point::new(280.0, 10.0), Point::new(310.0, 90.0)];
    assert!(touched_in_view(&d, &outside_clip, None, false, false).is_empty());
    let inside_clip = [Point::new(220.0, 50.0), Point::new(240.0, 50.0)];
    assert_eq!(touched_in_view(&d, &inside_clip, None, false, false), [child_id]);
}

#[test]
fn touched_by_path_handles_collinear_strokes_painted_items_and_nonrect_clips() {
    set_image_paint(painted_far_away);

    // 1. Collinear overlap in both directions (drag containing segment and segment containing drag).
    let mut d = Document::new(400.0, 400.0);
    let line_id = stroked(&mut d, &[(0.0, 0.0), (100.0, 0.0)], false);
    assert_eq!(touched_in_view(&d, &[Point::new(-20.0, 0.0), Point::new(120.0, 0.0)], None, true, false), [line_id]);
    assert_eq!(touched_in_view(&d, &[Point::new(20.0, 0.0), Point::new(80.0, 0.0)], None, true, false), [line_id]);
    assert!(touched_in_view(&d, &[Point::new(-20.0, 0.0), Point::new(-5.0, 0.0)], None, true, false).is_empty());

    // 2. Full drag segment against painted stroke caps (round, butt, square).
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let make_cap = |cap: crate::LineCap| {
        let mut st = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
        st.cap = cap;
        Appearance { items: vec![AppearanceItem::Stroke(st)], ..Appearance::default() }
    };
    let round_id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(round_id, shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 0.0)), make_cap(crate::LineCap::Round))).unwrap();
    let cap_drag = [Point::new(105.0, -20.0), Point::new(105.0, 20.0)];
    assert_eq!(touched_in_view(&d, &cap_drag, None, false, false), [round_id], "crosses round cap");
    assert!(touched_in_view(&d, &[Point::new(105.0, -20.0), Point::new(105.0, -12.0)], None, false, false).is_empty());
    d.node_mut(round_id).unwrap().appearance = make_cap(crate::LineCap::Butt).into();
    assert!(touched_in_view(&d, &cap_drag, None, false, false).is_empty(), "butt cap ends at x=100");
    d.node_mut(round_id).unwrap().appearance = make_cap(crate::LineCap::Square).into();
    assert_eq!(
        touched_in_view(&d, &[Point::new(107.0, 12.0), Point::new(112.0, 7.0)], None, false, false),
        [round_id],
        "diagonal drag clips square cap corner"
    );

    // 3. Stroke-only painted shape on an Image does not hit empty interior space.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let img_id = d.alloc_id();
    let im = crate::ImageObject {
        key: "StrokeFrame".into(),
        width: 100,
        height: 100,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    d.insert(Some(l), 0, Node::new(img_id, NodeKind::Image(Box::new(im)))).unwrap();
    assert!(
        touched_in_view(&d, &[Point::new(-50.0, 40.0), Point::new(-30.0, 60.0)], None, false, false).is_empty(),
        "empty space inside enlarged stroke rectangle must not select image"
    );
    assert_eq!(
        touched_in_view(&d, &[Point::new(-101.0, 40.0), Point::new(-101.0, 60.0)], None, false, false),
        [img_id],
        "dragging inside the 4-point painted stroke selects image without crossing centerline or frame"
    );

    // 4. Non-rectangular triangular clip restricts path segments to the actual triangle, not its bounding box.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let tri_mask = Node::path(
        d.alloc_id(),
        PathData::from_bezpath(&{
            let mut bp = BezPath::new();
            bp.move_to((0.0, 0.0));
            bp.line_to((100.0, 0.0));
            bp.line_to((0.0, 100.0));
            bp.close_path();
            bp
        }),
        Appearance::default(),
    );
    let hidden_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(75.0, 75.0, 90.0, 90.0)), Appearance::default_art());
    let visible_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::default_art());
    let (mask_id, hidden_id, visible_id) = (tri_mask.id, hidden_child.id, visible_child.id);
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(tri_mask), Arc::new(hidden_child), Arc::new(visible_child)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    let exit_drag = [Point::new(10.0, 10.0), Point::new(80.0, 40.0), Point::new(80.0, 80.0)];
    let hit = touched_in_view(&d, &exit_drag, None, false, false);
    assert_eq!(hit, [mask_id, visible_id], "crosses mask hypotenuse and visible child, never hidden clipped-away child");
    assert!(!hit.contains(&hidden_id));
}

#[test]
fn touched_by_path_handles_evenodd_cancel_distorted_image_butt_entry_profile_and_reversal_bevel() {
    // 1. Two identical contours in an EvenOdd clipping mask cancel: hidden child is never selected,
    //    while dragging along/across the mask's own contour still selects the mask.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let c1 = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let c2 = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let cancel_mask = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(c1), Arc::new(c2)], rule: FillRule::EvenOdd });
    let mask_id = cancel_mask.id;
    let hidden_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 110.0, 110.0)), Appearance::default_art());
    let hidden_id = hidden_child.id;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(cancel_mask), Arc::new(hidden_child)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    let edge_drag = [Point::new(10.0, 0.0), Point::new(90.0, 0.0)];
    assert_eq!(touched_in_view(&d, &edge_drag, None, false, false), [mask_id]);
    assert!(!touched_in_view(&d, &[Point::new(-20.0, 50.0), Point::new(120.0, 50.0)], None, false, false).contains(&hidden_id));

    // 2. Distorted image is tested against its actual quadrilateral frame, not its AABB.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let img_id = d.alloc_id();
    let im = crate::ImageObject {
        key: "Plain".into(),
        width: 100,
        height: 100,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut img_node = Node::new(img_id, NodeKind::Image(Box::new(im)));
    img_node.set_image_corners([Point::new(40.0, 0.0), Point::new(60.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)]).unwrap();
    d.insert(Some(l), 0, img_node).unwrap();
    assert!(touched_in_view(&d, &[Point::new(10.0, 10.0), Point::new(20.0, 10.0)], None, false, false).is_empty());
    assert_eq!(touched_in_view(&d, &[Point::new(45.0, 10.0), Point::new(55.0, 10.0)], None, false, false), [img_id]);

    // 3. Butt-capped stroke entered through its end face with both drag endpoints outside.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mut butt = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    butt.cap = crate::LineCap::Butt;
    let butt_id = d.alloc_id();
    d.insert(
        Some(l),
        0,
        Node::path(
            butt_id,
            shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 0.0)),
            Appearance { items: vec![AppearanceItem::Stroke(butt)], ..Appearance::default() },
        ),
    )
    .unwrap();
    assert_eq!(touched_in_view(&d, &[Point::new(-20.0, 1.0), Point::new(5.0, 11.0)], None, false, false), [butt_id]);

    // 4. Width profile bulge between quarter-point samples hits; uniform narrow profile misses.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mut profiled = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    profiled.profile =
        Some(crate::WidthProfile { points: vec![(0.0, 0.1, 0.1), (0.08, 0.1, 0.1), (0.10, 2.0, 2.0), (0.12, 0.1, 0.1), (1.0, 0.1, 0.1)] });
    let prof_id = d.alloc_id();
    d.insert(
        Some(l),
        0,
        Node::path(
            prof_id,
            shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 0.0)),
            Appearance { items: vec![AppearanceItem::Stroke(profiled)], ..Appearance::default() },
        ),
    )
    .unwrap();
    let bulge_drag = [Point::new(5.0, 8.0), Point::new(15.0, 8.0)];
    assert_eq!(touched_in_view(&d, &bulge_drag, None, false, false), [prof_id]);
    let mut narrow = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    narrow.profile = Some(crate::WidthProfile { points: vec![(0.0, 0.1, 0.1), (1.0, 0.1, 0.1)] });
    d.node_mut(prof_id).unwrap().appearance = Appearance { items: vec![AppearanceItem::Stroke(narrow)], ..Appearance::default() }.into();
    assert!(touched_in_view(&d, &bulge_drag, None, false, false).is_empty());

    // 5. Zero-area 180° reversal bevel does not create an unbounded hit strip.
    let mut d = Document::new(1200.0, 1200.0);
    let l = d.layers[0].id;
    let mut bp = BezPath::new();
    bp.move_to((0.0, 0.0));
    bp.line_to((100.0, 0.0));
    bp.line_to((0.0, 0.0));
    bp.move_to((0.0, 1000.0));
    bp.line_to((10.0, 1000.0));
    let mut bevel_st = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    bevel_st.join = crate::LineJoin::Bevel;
    let rev_id = d.alloc_id();
    d.insert(
        Some(l),
        0,
        Node::path(rev_id, PathData::from_bezpath(&bp), Appearance { items: vec![AppearanceItem::Stroke(bevel_st)], ..Appearance::default() }),
    )
    .unwrap();
    assert!(touched_in_view(&d, &[Point::new(90.0, 1000.0), Point::new(110.0, 1000.0)], None, false, false).is_empty());

    // 6. Corner contact on effective clip boundary selects clipped child; sub-1e-5 gap past
    //    canceled EvenOdd contours does not leak into hidden child.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let sq_mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let corner_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0)), Appearance::default_art());
    let (sq_mask_id, corner_child_id) = (sq_mask.id, corner_child.id);
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(sq_mask), Arc::new(corner_child)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    let corner_hit = touched_in_view(&d, &[Point::new(-10.0, 10.0), Point::new(10.0, -10.0)], None, false, false);
    assert_eq!(corner_hit, [sq_mask_id, corner_child_id], "corner contact at (0,0) selects mask and clipped child");

    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let gap = 2.0_f64.powi(-18);
    let r1 = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let r2 = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let r3 = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, -20.0, 100.0, -gap)), Appearance::default());
    let gap_mask = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(r1), Arc::new(r2), Arc::new(r3)], rule: FillRule::EvenOdd });
    let gap_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, -gap * 0.5, 90.0, 50.0)), Appearance::default_art());
    let gap_child_id = gap_child.id;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(gap_mask), Arc::new(gap_child)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert!(
        !touched_in_view(&d, &[Point::new(20.0, 0.0), Point::new(80.0, 0.0)], None, false, false).contains(&gap_child_id),
        "drag along canceled y=0 edge must not jump across sub-1e-5 gap to select hidden child"
    );

    // 7. Show Images in Outline Mode off: outline-only hit on image frame, interior drag misses.
    let mut d = Document::new(400.0, 400.0);
    d.setup.outline_images = false;
    let l = d.layers[0].id;
    let img_id = d.alloc_id();
    let im = crate::ImageObject {
        key: "OutlineImg".into(),
        width: 100,
        height: 100,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    d.insert(Some(l), 0, Node::new(img_id, NodeKind::Image(Box::new(im)))).unwrap();
    assert!(touched_in_view(&d, &[Point::new(20.0, 20.0), Point::new(80.0, 80.0)], None, true, false).is_empty());
    assert_eq!(touched_in_view(&d, &[Point::new(-10.0, 50.0), Point::new(20.0, 50.0)], None, true, false), [img_id]);
    d.setup.outline_images = true;
    assert_eq!(touched_in_view(&d, &[Point::new(20.0, 20.0), Point::new(80.0, 80.0)], None, true, false), [img_id]);

    // 8. Width-profile hit strictly between knots/midpoints (0, 1, 0 at 0, 0.4, 1).
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mut taper = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    taper.profile = Some(crate::WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.4, 1.0, 1.0), (1.0, 0.0, 0.0)] });
    let taper_id = d.alloc_id();
    d.insert(
        Some(l),
        0,
        Node::path(
            taper_id,
            shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 0.0)),
            Appearance { items: vec![AppearanceItem::Stroke(taper)], ..Appearance::default() },
        ),
    )
    .unwrap();
    assert_eq!(
        touched_in_view(&d, &[Point::new(22.0, 6.87640625), Point::new(28.0, 8.49359375)], None, false, false),
        [taper_id],
        "drag grazing width-profile bulge between knots hits"
    );
    // Sub-1e-12 tangent graze at x=20 hits analytically.
    assert_eq!(
        touched_in_view(&d, &[Point::new(17.0, 5.3125 - 1e-13), Point::new(26.0, 8.125 - 1e-13)], None, false, false),
        [taper_id],
        "1e-13 tangent graze against cubic width profile hits"
    );
    // Asymmetric width profile: wide left side does not starve right-side hit detection.
    let mut asym = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    asym.profile = Some(crate::WidthProfile { points: vec![(0.0, 2.0, 0.0), (0.4, 0.0, 1.0), (1.0, 0.0, 0.0)] });
    d.node_mut(taper_id).unwrap().appearance = Appearance { items: vec![AppearanceItem::Stroke(asym)], ..Appearance::default() }.into();
    assert_eq!(
        touched_in_view(&d, &[Point::new(5.0, 1.5325), Point::new(26.0, 8.095)], None, false, false),
        [taper_id],
        "asymmetric profile hits on applicable right side"
    );

    // 9. Sharp 5e-5 rad clip triangle tip preserves its filled sector on corner contact.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let sharp_mask = Node::path(
        d.alloc_id(),
        PathData::from_bezpath(&{
            let mut bp = BezPath::new();
            bp.move_to((0.0, 0.0));
            bp.line_to((100.0, 0.0));
            bp.line_to((100.0, 0.005));
            bp.close_path();
            bp
        }),
        Appearance::default(),
    );
    let tip_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0)), Appearance::default_art());
    let (sharp_mask_id, tip_child_id) = (sharp_mask.id, tip_child.id);
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(sharp_mask), Arc::new(tip_child)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert_eq!(
        touched_in_view(&d, &[Point::new(0.0, -10.0), Point::new(0.0, 10.0)], None, false, false),
        [sharp_mask_id, tip_child_id],
        "sharp clip corner contact selects clipped child"
    );
}

#[test]
fn touched_by_path_handles_curved_and_line_curve_cusps_without_disconnected_fill_leak() {
    // 1. Curved cusp with coincident tangents (y = ±x^2) selects clipped child at tip.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let cusp_mask = Node::path(
        d.alloc_id(),
        PathData::from_bezpath(&{
            let mut bp = BezPath::new();
            bp.move_to((0.0, 0.0));
            bp.quad_to((0.5, 0.0), (1.0, 1.0));
            bp.line_to((1.0, -1.0));
            bp.quad_to((0.5, 0.0), (0.0, 0.0));
            bp.close_path();
            bp
        }),
        Appearance::default(),
    );
    let cusp_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0)), Appearance::default_art());
    let (cusp_mask_id, cusp_child_id) = (cusp_mask.id, cusp_child.id);
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(cusp_mask), Arc::new(cusp_child)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert_eq!(
        touched_in_view(&d, &[Point::new(0.0, -10.0), Point::new(0.0, 10.0)], None, false, false),
        [cusp_mask_id, cusp_child_id],
        "curved cusp tip contact selects mask and clipped child"
    );

    // 2. Line-curve cusp (y = 0 and y = 0.01 x^2 on 0..100) selects clipped child at tip.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let lc_mask = Node::path(
        d.alloc_id(),
        PathData::from_bezpath(&{
            let mut bp = BezPath::new();
            bp.move_to((0.0, 0.0));
            bp.line_to((100.0, 0.0));
            bp.line_to((100.0, 100.0));
            bp.quad_to((50.0, 0.0), (0.0, 0.0));
            bp.close_path();
            bp
        }),
        Appearance::default(),
    );
    let lc_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0)), Appearance::default_art());
    let (lc_mask_id, lc_child_id) = (lc_mask.id, lc_child.id);
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(lc_mask), Arc::new(lc_child)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert_eq!(
        touched_in_view(&d, &[Point::new(0.0, -10.0), Point::new(0.0, 10.0)], None, false, false),
        [lc_mask_id, lc_child_id],
        "line-curve cusp tip contact selects mask and clipped child"
    );

    // 3. Canceled EvenOdd zero-derivative cusps near a disconnected filled rectangle must not leak.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let make_cubic_cusp = || {
        // x = 10000 u^2, y = ±10000 u^3 (cubic Bezier control points: (0,0), (0,0), (10000/3,0), (10000,±10000)).
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        bp.curve_to((0.0, 0.0), (10_000.0 / 3.0, 0.0), (10_000.0, 10_000.0));
        bp.line_to((10_000.0, -10_000.0));
        bp.curve_to((10_000.0 / 3.0, 0.0), (0.0, 0.0), (0.0, 0.0));
        bp.close_path();
        PathData::from_bezpath(&bp)
    };
    let c1 = Node::path(d.alloc_id(), make_cubic_cusp(), Appearance::default());
    let c2 = Node::path(d.alloc_id(), make_cubic_cusp(), Appearance::default());
    let sep = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.005, -0.001, 0.015, 0.001)), Appearance::default());
    let mask = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(c1), Arc::new(c2), Arc::new(sep)], rule: FillRule::EvenOdd });
    let hidden = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-0.002, -0.002, 0.002, 0.002)), Appearance::default_art());
    let hidden_id = hidden.id;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(hidden)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert!(
        !touched_in_view(&d, &[Point::new(0.0, -10.0), Point::new(0.0, 10.0)], None, false, false).contains(&hidden_id),
        "disconnected fill past canceled zero-derivative cusps must not select hidden child at origin"
    );

    // 4. Separate filled rectangle starting 2^-38 pts from a canceled EvenOdd edge must not leak.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let gap = 2.0_f64.powi(-38);
    let r1 = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, 0.0, 0.0, 100.0)), Appearance::default());
    let r2 = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, 0.0, 0.0, 100.0)), Appearance::default());
    let near_sep = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(gap, 0.0, 10.0, 100.0)), Appearance::default());
    let gap_mask =
        Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(r1), Arc::new(r2), Arc::new(near_sep)], rule: FillRule::EvenOdd });
    let gap_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-5.0, 10.0, 0.5 * gap, 90.0)), Appearance::default_art());
    let gap_child_id = gap_child.id;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(gap_mask), Arc::new(gap_child)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert!(
        !touched_in_view(&d, &[Point::new(0.0, 20.0), Point::new(0.0, 80.0)], None, false, false).contains(&gap_child_id),
        "drag along canceled EvenOdd edge must not sample across 2^-38 gap into separate fill"
    );

    // 5. Long 10M-pt drag must not bridge a narrow 0.005-pt unfilled gap between mask rectangles.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let fill_only = || Appearance { items: vec![AppearanceItem::Fill(crate::FillLayer::new(Paint::solid(Color::BLACK)))], ..Appearance::default() };
    let left_m = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 100.0)), Appearance::default());
    let right_m = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.005, 0.0, 20.0, 100.0)), Appearance::default());
    let long_mask = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(left_m), Arc::new(right_m)], rule: FillRule::NonZero });
    let in_gap = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.001, 20.0, 10.004, 80.0)), fill_only());
    let in_gap_id = in_gap.id;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(long_mask), Arc::new(in_gap)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert!(
        !touched_in_view(&d, &[Point::new(-5_000_000.0, 50.0), Point::new(5_000_000.0, 50.0)], None, false, false).contains(&in_gap_id),
        "10M-pt drag must preserve 0.005-pt unfilled gap between clip intervals"
    );

    // 6. Drag running 5e-7 pts outside a clip mask must not be retained as boundary contact.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let rect_mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let outside_child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, 10.0, -2.5e-7, 90.0)), fill_only());
    let outside_child_id = outside_child.id;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(rect_mask), Arc::new(outside_child)]);
    clip.set_clips(true);
    d.insert(Some(l), 0, clip).unwrap();
    assert!(
        !touched_in_view(&d, &[Point::new(-5e-7, 20.0), Point::new(-5e-7, 80.0)], None, false, false).contains(&outside_child_id),
        "exterior drag 5e-7 pts outside mask must not select hidden child"
    );
}

#[test]
fn touched_by_path_handles_width_profile_step_boundaries_precisely() {
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mut step_st = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    step_st.profile = Some(crate::WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)] });
    let step_id = d.alloc_id();
    d.insert(
        Some(l),
        0,
        Node::path(
            step_id,
            shapes::line(Point::new(0.0, 0.0), Point::new(128.0, 0.0)),
            Appearance { items: vec![AppearanceItem::Stroke(step_st)], ..Appearance::default() },
        ),
    )
    .unwrap();
    assert_eq!(
        touched_in_view(&d, &[Point::new(56.0, 9.0), Point::new(72.0, 9.0)], None, false, false),
        [step_id],
        "drag crossing wide side of a width-profile step hits"
    );
    assert!(
        touched_in_view(&d, &[Point::new(50.0, 9.0), Point::new(60.0, 9.0)], None, false, false).is_empty(),
        "drag staying on zero-width side of step misses"
    );
    assert!(
        touched_in_view(&d, &[Point::new(64.0 - 2.0_f64.powi(-17), 6.0), Point::new(64.0 - 2.0_f64.powi(-18), 9.0)], None, false, false).is_empty(),
        "drag stopping just short of step on zero-width side must not snap to wide side"
    );
    assert_eq!(
        touched_in_view(&d, &[Point::new(64.0, 8.0), Point::new(64.0, 12.0)], None, false, false),
        [step_id],
        "vertical drag intersecting the rendered width-step face hits even when fa == fb"
    );
    assert!(
        touched_in_view(&d, &[Point::new(64.0, 12.0), Point::new(64.0, 15.0)], None, false, false).is_empty(),
        "vertical drag above the rendered width-step face misses"
    );

    // Distinct nearby knots (0.5 and 0.5 + 2^-24) must not be collapsed into a step at 0.5.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mut ramp_st = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    ramp_st.profile =
        Some(crate::WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 0.0, 0.0), (0.5 + 2.0_f64.powi(-24), 1.0, 1.0), (1.0, 1.0, 1.0)] });
    let ramp_id = d.alloc_id();
    d.insert(
        Some(l),
        0,
        Node::path(
            ramp_id,
            shapes::line(Point::new(0.0, 0.0), Point::new(128.0, 0.0)),
            Appearance { items: vec![AppearanceItem::Stroke(ramp_st)], ..Appearance::default() },
        ),
    )
    .unwrap();
    assert!(
        touched_in_view(&d, &[Point::new(64.0, 6.0), Point::new(64.0 + 2.0_f64.powi(-19), 9.0)], None, false, false).is_empty(),
        "distinct nearby width-profile knots must stay at their own positions instead of snapping width to 0.5"
    );
}

#[test]
fn touched_by_path_ignores_fill_areas_when_requested() {
    set_image_paint(painted_far_away);
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let ignore = PathTouchOptions { ignore_fills: true, ..PathTouchOptions::default() };
    let normal = PathTouchOptions::default();

    // 1. Filled rectangle with 10-pt stroke: interior misses, outline & stroke hit.
    let rect_id = d.alloc_id();
    let mut ap = Appearance::default_art();
    ap.items.push(AppearanceItem::Stroke(crate::StrokeLayer::new(Paint::solid(Color::BLACK), 10.0)));
    d.insert(Some(l), 0, Node::path(rect_id, shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 110.0)), ap)).unwrap();
    let interior = [Point::new(40.0, 40.0), Point::new(80.0, 80.0)];
    assert_eq!(touched_by_path(&d, &interior, normal), [rect_id], "normal mode hits filled path interior");
    assert!(touched_by_path(&d, &interior, ignore).is_empty(), "ignore_fills skips filled path interior");
    assert_eq!(
        touched_by_path(&d, &[Point::new(7.0, 40.0), Point::new(7.0, 80.0)], ignore),
        [rect_id],
        "ignore_fills still hits painted stroke outside the centerline"
    );
    assert_eq!(touched_by_path(&d, &[Point::new(0.0, 60.0), Point::new(20.0, 60.0)], ignore), [rect_id], "ignore_fills still hits path outline");

    // 2. Filled compound path: interior misses, outer or inner contour hits.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let outer = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let hole = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), Appearance::default());
    let mut comp = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(hole)], rule: FillRule::EvenOdd });
    comp.appearance = Appearance::default_art().into();
    let comp_id = comp.id;
    d.insert(Some(l), 0, comp).unwrap();
    let comp_fill_drag = [Point::new(10.0, 10.0), Point::new(30.0, 30.0)];
    assert_eq!(touched_by_path(&d, &comp_fill_drag, normal), [comp_id]);
    assert!(touched_by_path(&d, &comp_fill_drag, ignore).is_empty(), "ignore_fills skips compound fill interior");
    assert_eq!(touched_by_path(&d, &[Point::new(35.0, 50.0), Point::new(45.0, 50.0)], ignore), [comp_id], "ignore_fills hits compound contour edge");

    // 3. Image with painted fill & stroke effects: interior & painted fill miss, frame edge & painted stroke hit.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let img_id = d.alloc_id();
    let im = crate::ImageObject {
        key: "FillAndStrokeFrame".into(),
        width: 100,
        height: 100,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    d.insert(Some(l), 0, Node::new(img_id, NodeKind::Image(Box::new(im)))).unwrap();
    assert_eq!(touched_by_path(&d, &[Point::new(30.0, 30.0), Point::new(70.0, 70.0)], normal), [img_id]);
    assert_eq!(
        touched_by_path(&d, &[Point::new(-15.0, 30.0), Point::new(-10.0, 70.0)], normal),
        [img_id],
        "normal mode hits image painted fill effect"
    );
    assert!(touched_by_path(&d, &[Point::new(30.0, 30.0), Point::new(70.0, 70.0)], ignore).is_empty(), "ignore_fills skips image interior");
    assert!(
        touched_by_path(&d, &[Point::new(-15.0, 30.0), Point::new(-10.0, 70.0)], ignore).is_empty(),
        "ignore_fills skips image painted fill effect"
    );
    assert_eq!(touched_by_path(&d, &[Point::new(-5.0, 50.0), Point::new(5.0, 50.0)], ignore), [img_id], "ignore_fills hits image frame outline");
    assert_eq!(
        touched_by_path(&d, &[Point::new(-41.0, 30.0), Point::new(-41.0, 70.0)], ignore),
        [img_id],
        "ignore_fills hits image painted stroke effect"
    );

    // 4. Gradient mesh: interior misses under ignore_fills, outer outline hits.
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mesh_id = d.alloc_id();
    let area = shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 120.0));
    let mesh = crate::GradientMesh::for_path_with(&area, 2, 2, &|_| (Color::BLACK, 1.0)).unwrap();
    d.insert(Some(l), 0, Node::new(mesh_id, NodeKind::Mesh(mesh))).unwrap();
    assert_eq!(touched_by_path(&d, &[Point::new(40.0, 40.0), Point::new(90.0, 90.0)], normal), [mesh_id]);
    assert!(touched_by_path(&d, &[Point::new(40.0, 40.0), Point::new(90.0, 90.0)], ignore).is_empty(), "ignore_fills skips mesh interior");
    assert_eq!(touched_by_path(&d, &[Point::new(10.0, 70.0), Point::new(30.0, 70.0)], ignore), [mesh_id], "ignore_fills hits mesh outline");
}

#[test]
fn touched_by_path_text_respects_type_path_only_and_empty_area_frame() {
    use crate::{CharStyle, TextKind, TextObject};

    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mut add = |t: TextObject| {
        let id = d.alloc_id();
        d.insert(Some(l), 9, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        id
    };

    // Point type at (10, 100), layout bounds 0..60 x -16..4 (world 10..70 x 84..104), baseline y = 100.
    let mut point = TextObject::point(Point::new(10.0, 100.0), "Hello", CharStyle { size: 20.0, ..CharStyle::default() });
    point.cached_bounds = Some(Rect::new(0.0, -16.0, 60.0, 4.0));
    let point_id = add(point);

    // Area type at (100, 100): 200x200 frame with one laid-out line in 0..80 x 0..24 (world 100..180 x 100..124).
    let mut area = TextObject::point(Point::new(100.0, 100.0), "Area", CharStyle { size: 20.0, ..CharStyle::default() });
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)) };
    area.cached_bounds = Some(Rect::new(0.0, 0.0, 80.0, 24.0));
    area.cached_baselines = vec![(Point::new(0.0, 18.0), Point::new(80.0, 18.0))];
    let area_id = add(area);

    // Type on a path at (10, 300) with a 100x40 rectangular path.
    let mut on_path = TextObject::point(Point::new(10.0, 300.0), "Path", CharStyle::default());
    on_path.kind = TextKind::OnPath { path: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 40.0)), start: 0.0, end: None };
    let on_path_id = add(on_path);

    let normal = PathTouchOptions::default();
    let ignore = PathTouchOptions { ignore_fills: true, ..PathTouchOptions::default() };
    let path_only = PathTouchOptions { type_path_only: true, ..PathTouchOptions::default() };
    let path_only_ignore = PathTouchOptions { type_path_only: true, ignore_fills: true, ..PathTouchOptions::default() };
    let outline = PathTouchOptions { outline: true, ..PathTouchOptions::default() };

    // Point type: drag through glyphs off its baseline hits unless type_path_only is set; crossing baseline hits in all modes.
    let point_glyphs = [Point::new(20.0, 88.0), Point::new(60.0, 88.0)];
    assert_eq!(touched_by_path(&d, &point_glyphs, normal), [point_id]);
    assert_eq!(touched_by_path(&d, &point_glyphs, ignore), [point_id], "ignore_fills still hits point text glyphs");
    assert!(touched_by_path(&d, &point_glyphs, path_only).is_empty(), "type_path_only skips point text off baseline");
    assert!(touched_by_path(&d, &point_glyphs, path_only_ignore).is_empty());
    let point_baseline = [Point::new(40.0, 95.0), Point::new(40.0, 105.0)];
    assert_eq!(touched_by_path(&d, &point_baseline, path_only), [point_id]);
    assert_eq!(touched_by_path(&d, &point_baseline, path_only_ignore), [point_id]);

    // Area type: empty part of frame misses in every mode; laid-out text hits unless type_path_only; frame edge always hits.
    let area_empty = [Point::new(120.0, 220.0), Point::new(260.0, 260.0)];
    assert!(touched_by_path(&d, &area_empty, normal).is_empty(), "empty area-type frame misses");
    assert!(touched_by_path(&d, &area_empty, ignore).is_empty());
    assert!(touched_by_path(&d, &area_empty, outline).is_empty());
    assert!(touched_by_path(&d, &area_empty, path_only).is_empty());

    let area_glyphs = [Point::new(120.0, 105.0), Point::new(160.0, 105.0)];
    assert_eq!(touched_by_path(&d, &area_glyphs, normal), [area_id]);
    assert_eq!(touched_by_path(&d, &area_glyphs, ignore), [area_id]);
    assert!(touched_by_path(&d, &area_glyphs, path_only).is_empty());

    let area_frame_edge = [Point::new(290.0, 200.0), Point::new(310.0, 200.0)];
    assert_eq!(touched_by_path(&d, &area_frame_edge, normal), [area_id]);
    assert_eq!(touched_by_path(&d, &area_frame_edge, ignore), [area_id]);
    assert_eq!(touched_by_path(&d, &area_frame_edge, path_only), [area_id]);
    assert_eq!(touched_by_path(&d, &area_frame_edge, outline), [area_id]);

    // Type on a path: interior misses under type_path_only, crossing path hits.
    let on_path_inside = [Point::new(30.0, 315.0), Point::new(80.0, 325.0)];
    assert_eq!(touched_by_path(&d, &on_path_inside, normal), [on_path_id]);
    assert!(touched_by_path(&d, &on_path_inside, path_only).is_empty());
    let on_path_edge = [Point::new(50.0, 295.0), Point::new(50.0, 310.0)];
    assert_eq!(touched_by_path(&d, &on_path_edge, path_only), [on_path_id]);
}

#[test]
fn touched_by_path_curved_mesh_uses_outline_not_bbox() {
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let mesh_id = d.alloc_id();
    let circle = shapes::ellipse(Rect::new(50.0, 50.0, 150.0, 150.0));
    let mesh = crate::GradientMesh::for_path_with(&circle, 2, 2, &|_| (Color::BLACK, 1.0)).unwrap();
    d.insert(Some(l), 0, Node::new(mesh_id, NodeKind::Mesh(mesh))).unwrap();

    let normal = PathTouchOptions::default();
    let ignore = PathTouchOptions { ignore_fills: true, ..PathTouchOptions::default() };
    let outline = PathTouchOptions { outline: true, ..PathTouchOptions::default() };

    // Top-left bbox corner (52..60, 52) is inside 50..150 x 50..150 bbox but outside the radius-50 circle centered at (100, 100).
    let bbox_corner = [Point::new(52.0, 52.0), Point::new(60.0, 52.0)];
    assert!(touched_by_path(&d, &bbox_corner, normal).is_empty(), "curved mesh must not hit empty bbox corner");
    assert!(touched_by_path(&d, &bbox_corner, ignore).is_empty());
    assert!(touched_by_path(&d, &bbox_corner, outline).is_empty());

    // Interior between mesh lines hits in normal mode, misses under ignore_fills and outline mode.
    let cell_interior = [Point::new(72.0, 72.0), Point::new(82.0, 82.0)];
    assert_eq!(touched_by_path(&d, &cell_interior, normal), [mesh_id]);
    assert!(touched_by_path(&d, &cell_interior, ignore).is_empty());
    assert!(touched_by_path(&d, &cell_interior, outline).is_empty());

    // Crossing an internal mesh line hits in outline mode.
    let mesh_line = [Point::new(90.0, 75.0), Point::new(110.0, 75.0)];
    assert_eq!(touched_by_path(&d, &mesh_line, outline), [mesh_id]);

    // Crossing the curved outer outline hits in every mode.
    let curved_edge = [Point::new(40.0, 100.0), Point::new(60.0, 100.0)];
    assert_eq!(touched_by_path(&d, &curved_edge, normal), [mesh_id]);
    assert_eq!(touched_by_path(&d, &curved_edge, ignore), [mesh_id]);
    assert_eq!(touched_by_path(&d, &curved_edge, outline), [mesh_id]);
}

#[test]
fn touched_by_path_symbol_instance_respects_ignore_fills() {
    set_image_paint(painted_far_away);
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    d.symbols.push(crate::Symbol { dynamic: false, name: "FillAndStrokeSymbol".into(), art: Arc::new(art) });
    let inst = d.alloc_id();
    let mut n = Node::new(inst, NodeKind::SymbolInstance { symbol: "FillAndStrokeSymbol".into(), xf: craft_geom::Affine::IDENTITY });
    n.appearance = Appearance::default_art().into();
    let offset = crate::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 10}), visible: true };
    n.appearance.items[0].effects_mut().push(offset);
    d.insert(Some(l), 0, n).unwrap();

    let normal = PathTouchOptions::default();
    let ignore = PathTouchOptions { ignore_fills: true, ..PathTouchOptions::default() };

    // Instance box hits in both modes.
    assert_eq!(touched_by_path(&d, &[Point::new(5.0, 10.0), Point::new(15.0, 10.0)], normal), [inst]);
    assert_eq!(touched_by_path(&d, &[Point::new(5.0, 10.0), Point::new(15.0, 10.0)], ignore), [inst]);

    // Painted Fill effect at (300..320, 0..20) hits normally, but is skipped when ignore_fills is true.
    let fill_drag = [Point::new(305.0, 10.0), Point::new(315.0, 10.0)];
    assert_eq!(touched_by_path(&d, &fill_drag, normal), [inst]);
    assert!(touched_by_path(&d, &fill_drag, ignore).is_empty(), "ignore_fills skips symbol painted fill effect");

    // Painted Stroke effect at (360..380, 0..20) with 4-pt stroke still hits when ignore_fills is true.
    let stroke_drag = [Point::new(359.0, 5.0), Point::new(359.0, 15.0)];
    assert_eq!(touched_by_path(&d, &stroke_drag, ignore), [inst], "ignore_fills keeps symbol painted stroke effect");
}

#[test]
fn painted_type_paths_take_clicks_and_marquees_away_from_characters() {
    use crate::{CharStyle, TextKind, TextObject};

    for on_path in [false, true] {
        for painted in [false, true] {
            let mut d = Document::new(400.0, 400.0);
            let frame = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0));
            let mut t = TextObject::point(Point::new(100.0, 100.0), "Hi", CharStyle::default());
            t.kind = if on_path { TextKind::OnPath { path: frame, start: 0.0, end: None } } else { TextKind::Area { frame } };
            t.cached_bounds = Some(Rect::new(0.0, 0.0, 40.0, 24.0));
            let b = t.type_path_outline().unwrap().bounds().unwrap();
            let inside = Point::new(b.x0 + b.width() * 0.75, b.y0 + b.height() * 0.75);
            let r = Rect::from_center_size(inside, (b.width() * 0.1, b.height() * 0.1));
            if painted {
                t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
            }
            let id = d.alloc_id();
            d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
            let expected = if painted || on_path { vec![id] } else { vec![] };
            assert_eq!(hit_test(&d, inside, HitOptions::default()).map(|h| h.leaf), (painted || on_path).then_some(id), "on path: {on_path}");
            assert_eq!(touched_by_path(&d, &[r.origin(), Point::new(r.x1, r.y1)], PathTouchOptions::default()), expected);
            if painted {
                assert_eq!(marquee(&d, r, None, true), [id]);
                if !on_path {
                    assert!(
                        touched_by_path(&d, &[r.origin(), Point::new(r.x1, r.y1)], PathTouchOptions { ignore_fills: true, ..Default::default() })
                            .is_empty()
                    );
                }
                assert_eq!(hit_test(&d, inside, HitOptions::default()).unwrap().kind, HitKind::Fill);
            }
        }
    }
}

#[test]
fn painted_type_path_strokes_are_picked_outside_text_bounds() {
    use crate::{CharStyle, TextKind, TextObject};

    for on_path in [false, true] {
        let mut d = Document::new(400.0, 400.0);
        let frame = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0));
        let mut t = TextObject::point(Point::new(100.0, 100.0), "Hi", CharStyle::default());
        t.kind = if on_path { TextKind::OnPath { path: frame, start: 0.0, end: None } } else { TextKind::Area { frame } };
        t.cached_bounds = Some(Rect::new(0.0, 0.0, 40.0, 24.0));
        let b = t.type_path_outline().unwrap().bounds().unwrap();
        let width = b.width() * 0.1;
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width)));
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        let opt = HitOptions { tol: width * 0.1, ..Default::default() };
        let near = Point::new(b.x1 + width * 0.55, b.center().y);
        let far = Point::new(b.x1 + width * 0.7, b.center().y);
        assert_eq!(hit_test(&d, near, opt).map(|h| h.leaf), Some(id));
        assert!(hit_test(&d, far, opt).is_none());
        let edge = Point::new(b.x1 + width * 0.4, b.center().y);
        let r = Rect::from_center_size(edge, (width * 0.1, width * 0.1));
        assert_eq!(marquee(&d, r, None, true), [id]);
        assert_eq!(touched_by_path(&d, &[r.origin(), Point::new(r.x1, r.y1)], PathTouchOptions::default()), [id]);
    }
}

/// Effect artwork can be compound: its own fill and rule apply to the combined contours.
#[test]
fn type_path_review_marquee_respects_compound_effect_art() {
    let doc = Document::new(200.0, 200.0);
    let contours = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(20.0, 20.0, 80.0, 80.0)]
        .into_iter()
        .map(|r| Arc::new(Node::path(NodeId(0), shapes::rectangle(r), Appearance::default())))
        .collect();
    let mut compound = Node::new(NodeId(1), NodeKind::Compound { children: contours, rule: FillRule::EvenOdd });
    compound.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let hole = Probe::from_path(&[Point::new(40.0, 50.0), Point::new(60.0, 50.0)]).unwrap();
    let ring = Probe::from_path(&[Point::new(5.0, 40.0), Point::new(10.0, 60.0)]).unwrap();
    let symbols = doc.symbol_boxes();
    assert!(painted_path_touches(&compound, &symbols, &ring, false));
    assert!(!painted_path_touches(&compound, &symbols, &hole, false));
    assert!(!painted_path_touches(&compound, &symbols, &ring, true));
    let NodeKind::Compound { rule, .. } = &mut compound.kind else { panic!("compound") };
    *rule = FillRule::NonZero;
    assert!(painted_path_touches(&compound, &symbols, &hole, false));
    compound.visible = false;
    let group = Node::group(NodeId(2), vec![Arc::new(compound)]);
    assert!(!painted_path_touches(&group, &symbols, &ring, false));
}

/// A clipped rectangular probe keeps filled constraints through nested clipping groups.
#[test]
fn review_rectangular_probe_keeps_nested_constraints_and_containment() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(4.1, 4.1, 4.5, 4.5)), Appearance::default_art());
    let art_id = art.id;
    let triangle = |id, pts: &[(f64, f64)]| {
        Node::path(
            id,
            PathData::single(craft_geom::SubPath::polyline(&pts.iter().map(|&(x, y)| Point::new(x, y)).collect::<Vec<_>>(), true)),
            Appearance::default(),
        )
    };
    let a = triangle(d.alloc_id(), &[(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)]);
    let b = triangle(d.alloc_id(), &[(10.0, 10.0), (4.0, 10.0), (10.0, 4.0)]);
    let inner = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(a), Arc::new(art)], clip: true });
    let outer = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(b), Arc::new(inner)], clip: true });
    let outer_id = outer.id;
    d.insert(Some(l), 0, outer).unwrap();
    let picked = |d: &Document, r, outline| marquee_in_view(d, r, None, true, outline, false);
    let r = Rect::new(3.0, 3.0, 8.0, 8.0);
    assert!(!picked(&d, r, false).contains(&art_id), "the two triangles share no region");
    assert!(picked(&d, r, true).contains(&art_id), "Outline shows the art through both masks");
    d.node_mut(outer_id).unwrap().set_clips(false);
    assert!(picked(&d, r, true).contains(&art_id), "inside the remaining triangle");
    *d.node_mut(art_id).unwrap().path_data_mut().unwrap() = PathData::single(craft_geom::SubPath::polyline(&[Point::new(4.0, 4.0)], false));
    assert!(picked(&d, r, true).contains(&art_id), "an isolated anchor inside the clipping region remains selectable");
    *d.node_mut(art_id).unwrap().path_data_mut().unwrap() = PathData::single(craft_geom::SubPath::polyline(&[Point::new(7.0, 7.0)], false));
    assert!(!picked(&d, r, false).contains(&art_id), "the same anchor outside the clipping region is excluded in Preview");
    assert!(picked(&d, r, true).contains(&art_id), "Outline shows the anchor outside the mask");
    let member = d.alloc_id();
    let plain_path = d.node(art_id).unwrap().kind.clone();
    for outline in [false, true] {
        for (point, expected) in [(Point::new(4.0, 4.0), true), (Point::new(7.0, 7.0), false), (Point::new(1.0, 1.0), false)] {
            let anchor = Node::path(member, PathData::single(craft_geom::SubPath::polyline(&[point], false)), Appearance::default_art());
            d.node_mut(art_id).unwrap().kind = NodeKind::Compound { children: vec![Arc::new(anchor)], rule: FillRule::NonZero };
            assert_eq!(
                picked(&d, r, outline).contains(&art_id),
                expected || outline && r.contains(point),
                "compound anchor must be inside the marquee and any displayed mask"
            );
            assert_eq!(
                enclosure_candidates(&d, r, None, outline, false).contains(&art_id),
                expected || outline && r.contains(point),
                "whole compound candidates keep anchors too"
            );
        }
        let mut guide =
            Node::path(member, PathData::single(craft_geom::SubPath::polyline(&[Point::new(4.0, 4.0)], false)), Appearance::default_art());
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        d.node_mut(art_id).unwrap().kind = NodeKind::Compound { children: vec![Arc::new(guide)], rule: FillRule::NonZero };
        assert!(!marquee_in_view(&d, r, None, true, outline, true).contains(&art_id), "skipped guide anchors do not select the compound");
        assert!(marquee_in_view(&d, r, None, true, outline, false).contains(&art_id), "unlocked guide anchors remain selectable");
    }
    d.node_mut(art_id).unwrap().kind = plain_path;
    // A marquee inside a large background selects no contour, preserving rectangle selection.
    let art = d.node_mut(art_id).unwrap();
    *art.path_data_mut().unwrap() = shapes::rectangle(Rect::new(-10.0, -10.0, 20.0, 20.0));
    assert!(!picked(&d, Rect::new(1.0, 1.0, 2.0, 2.0), false).contains(&art_id), "the background contour is outside the marquee");
    assert!(!picked(&d, Rect::new(20.0, 20.0, 21.0, 21.0), false).contains(&art_id), "outside the mask");
}

/// A clipping constraint preserves painted symbol pieces beyond the original symbol frame.
#[test]
fn review_rectangular_probe_keeps_painted_symbol_regions() {
    set_image_paint(painted_far_away);
    let mut d = Document::new(500.0, 100.0);
    let l = d.layers[0].id;
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    d.symbols.push(crate::Symbol { dynamic: false, name: "Painted outside".into(), art: Arc::new(art) });
    let n = painted_instance_of(&mut d, "Painted outside");
    let inst = n.id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(n)).unwrap();
    let query = Rect::new(295.0, -5.0, 325.0, 25.0);
    assert!(marquee(&d, query, None, true).contains(&inst), "the painted piece is selectable before clipping");
    let n = d.remove(inst).unwrap();
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(250.0, -10.0, 400.0, 30.0)), Appearance::default());
    let mask_id = mask.id;
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), n], clip: true });
    d.insert(Some(l), 0, group).unwrap();
    assert!(marquee(&d, query, None, true).contains(&inst), "a clipping region containing the piece keeps it selectable");
    *d.node_mut(mask_id).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(350.0, -10.0, 400.0, 30.0));
    assert!(!marquee(&d, query, None, true).contains(&inst), "a region outside the painted piece excludes it");
    *d.node_mut(mask_id).unwrap().path_data_mut().unwrap() = PathData::default();
    assert!(!marquee(&d, query, None, true).contains(&inst), "an empty mask excludes it");
}

/// Symbol frames obey the actual shared clipping area, with empty masks excluding the frame.
#[test]
fn review_rectangular_probe_keeps_symbol_frame_constraints() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(4.1, 4.1, 4.5, 4.5)), Appearance::default_art());
    d.symbols.push(crate::Symbol { dynamic: false, name: "Frame".into(), art: Arc::new(art) });
    let inst = instance_of(&mut d, "Frame");
    let id = inst.id;
    let large = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 20.0, 20.0)), Appearance::default_art());
    d.symbols.push(crate::Symbol { dynamic: false, name: "Large frame".into(), art: Arc::new(large) });
    let large = instance_of(&mut d, "Large frame");
    let large_id = large.id;
    let triangle = |d: &mut Document, points: &[(f64, f64)]| {
        Node::path(
            d.alloc_id(),
            PathData::single(craft_geom::SubPath::polyline(&points.iter().map(|&(x, y)| Point::new(x, y)).collect::<Vec<_>>(), true)),
            Appearance::default(),
        )
    };
    let a = triangle(&mut d, &[(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)]);
    let b = triangle(&mut d, &[(10.0, 10.0), (4.0, 10.0), (10.0, 4.0)]);
    let (a_id, b_id) = (a.id, b.id);
    let mut mask = Node::group(d.alloc_id(), vec![Arc::new(a), Arc::new(b)]);
    mask.extras_mut().clip_intersect = true;
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), inst, large], clip: true });
    d.insert(Some(l), 0, group).unwrap();
    let picked = |d: &Document| marquee_in_view(d, Rect::new(3.0, 3.0, 8.0, 8.0), None, true, false, false);
    assert!(!picked(&d).contains(&id), "disjoint regions hide the frame");
    assert!(marquee_in_view(&d, Rect::new(3.0, 3.0, 8.0, 8.0), None, true, true, false).contains(&id), "Outline exposes the frame through the masks");
    d.node_mut(b_id).unwrap().visible = false;
    assert!(picked(&d).contains(&id), "the remaining triangle exposes the frame");
    assert!(
        marquee_in_view(&d, Rect::new(-5.0, -5.0, 15.0, 15.0), None, true, false, false).contains(&large_id),
        "a frame enclosing the whole clipping region remains selectable"
    );
    d.node_mut(a_id).unwrap().visible = false;
    assert!(!picked(&d).contains(&id) && !picked(&d).contains(&large_id), "an empty mask exposes no frame");
}

/// Shared boundaries retain the common region, cache empty results, and reset for nested masks.
#[test]
fn clipped_marquee_boundary_reuses_only_its_own_constraints() {
    let rect = Rect::new(0.0, 0.0, 20.0, 20.0);
    assert!(Probe::Rect(rect).clipped_boundary().is_none(), "unclipped rectangles need no shared clipping boundary");
    let region = |r: Rect| vec![(r.to_path(0.1), FillRule::NonZero)];
    let probe = probe_in_regions(&region(Rect::new(0.0, 0.0, 10.0, 10.0)), &Probe::Rect(rect)).unwrap();
    let Probe::ClippedRect { boundary, .. } = &probe else { panic!("expected a constrained rectangular probe") };
    assert!(!probe.meets_box(Rect::new(30.0, 30.0, 40.0, 40.0)));
    assert!(boundary.get().is_none(), "off-marquee frames do not compute the mask edges");
    let first = probe.clipped_boundary().unwrap();
    assert!(first.meets_box(Rect::new(9.0, 4.0, 11.0, 6.0)));
    assert!(!first.meets_box(Rect::new(14.0, 4.0, 16.0, 6.0)));
    let clone = probe.clone();
    assert!(std::ptr::eq(first, clone.clipped_boundary().unwrap()), "every object reuses the same clipped boundary");
    let Probe::ClippedRect { parts: original, .. } = &probe else { panic!("expected a constrained rectangular probe") };
    let Probe::ClippedRect { parts: copied, .. } = &clone else { panic!("expected a constrained rectangular probe") };
    assert!(std::ptr::eq(original.as_ref(), copied.as_ref()), "siblings share immutable constraints without copying paths");
    let nested = probe_in_regions(&region(Rect::new(5.0, 0.0, 15.0, 10.0)), &clone).unwrap();
    let Probe::ClippedRect { parts: extended, .. } = &nested else { panic!("expected a constrained rectangular probe") };
    assert!(!std::ptr::eq(original.as_ref(), extended.as_ref()), "adding a mask allocates its own collection");
    assert!(std::ptr::eq(original[0].as_ref(), extended[0].as_ref()), "nested masks share the existing paths");
    assert!(probe_in_regions(&region(Rect::new(30.0, 30.0, 40.0, 40.0)), &clone).is_none());
    assert!(probe.meets_box(Rect::new(1.0, 1.0, 2.0, 2.0)), "a rejected constraint leaves the original usable");
    let cut = nested.clipped_boundary().unwrap();
    assert!(cut.meets_box(Rect::new(4.0, 4.0, 6.0, 6.0)));
    assert!(!cut.meets_box(Rect::new(0.0, 4.0, 1.0, 6.0)), "a new constraint cannot reuse the outer boundary");
    // Overlapping bounding boxes do not imply any common filled region.
    let triangle = |points: &[(f64, f64)]| {
        let mut bp = BezPath::new();
        bp.move_to(points[0]);
        for &p in &points[1..] {
            bp.line_to(p);
        }
        bp.close_path();
        vec![(bp, FillRule::NonZero)]
    };
    let a = triangle(&[(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)]);
    let b = triangle(&[(10.0, 10.0), (6.0, 10.0), (10.0, 6.0)]);
    let outer = probe_in_regions(&a, &Probe::Rect(rect)).unwrap();
    let empty = probe_in_regions(&b, &outer).unwrap();
    assert!(empty.clipped_boundary().is_none());
    let Probe::ClippedRect { boundary, .. } = &empty else { panic!("expected a constrained rectangular probe") };
    assert!(boundary.get().is_some(), "an empty common boundary is cached too");
    assert!(!empty.meets_box(rect));
    assert!(outer.clipped_boundary().is_some(), "nested failure leaves the outer query intact");
}

thread_local! {
    pub(super) static MARQUEE_BOUNDARY_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static MARQUEE_REGION_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Lines after a `ClosePath` without a `MoveTo` are an open subpath from the start of the closed one.
#[test]
fn lines_after_a_closed_subpath_are_closed_too() {
    let lines = |path: &mut BezPath, points: [(f64, f64); 2]| points.into_iter().for_each(|p| path.line_to(p));
    let mut open = BezPath::new();
    open.move_to((0.0, 0.0));
    open.close_path();
    lines(&mut open, [(0.0, 60.0), (60.0, 60.0)]);
    let mut closed = open.clone();
    closed.close_path();
    // The lines are the last thing in the path, and then another subpath follows.
    for after in [false, true] {
        if after {
            for path in [&mut open, &mut closed] {
                path.move_to((70.0, 0.0));
                lines(path, [(80.0, 0.0), (80.0, 10.0)]);
            }
            closed.close_path();
        }
        assert_eq!(close_open_subpaths(&open).elements(), closed.elements());
        assert!(matches!(close_open_subpaths(&closed), Cow::Borrowed(_)), "a closed path is not copied");
    }
}

/// Compare the index with a full scan at each point and along each line.
fn compare_probe_region(path: &BezPath, rule: FillRule, points: &[Point], lines: &[Line]) {
    let reach =
        points.iter().copied().chain(lines.iter().flat_map(|l| [l.p0, l.p1])).map(|p| Rect::from_points(p, p)).reduce(|a, b| a.union(b)).unwrap();
    let region = ProbeRegion::new(path, rule, reach);
    let closed = close_open_subpaths(path);
    let segments: Vec<_> = closed.segments().collect();
    let fills = |p| match rule {
        FillRule::NonZero => closed.winding(p) != 0,
        FillRule::EvenOdd => closed.winding(p) % 2 != 0,
    };
    let boundary = |p| point_on_effective_boundary(rule, &segments, p);
    for &p in points {
        assert_eq!(region.fills(p, false), fills(p), "winding at {p:?}");
        assert_eq!(region.fills(p, true), exact_fill_contains(&segments, rule, p), "exact winding at {p:?}");
        assert_eq!(region.on_boundary(p), boundary(p), "boundary at {p:?}");
    }
    for &line in lines {
        let mut touches = Vec::new();
        for &seg in &segments {
            if cut_segment(line.p0, line.p1, seg.bounding_box().inflate(1e-6, 1e-6)).is_some() {
                probe_edge_contacts(line, seg, &mut touches);
            }
        }
        let mut expected = Vec::new();
        probe_line_intervals(line, touches, fills, boundary, &mut expected);
        let mut actual = Vec::new();
        region.clip_line(line, &mut actual);
        assert_eq!(actual, expected, "intervals along {line:?}");
    }
}

/// Indexed winding, boundaries, and clip intervals agree with a scan of curves and lines.
#[test]
fn indexed_probe_region_matches_a_full_scan() {
    let mut path = BezPath::new();
    path.move_to((0.0, -10.0));
    for x in 1..=40 {
        path.line_to((f64::from(x), -10.0));
    }
    let side = Line::new((40.0, -10.0), (40.0, 0.1));
    let rounded = side.eval(1.0).y;
    assert_ne!(rounded, side.p1.y);
    path.line_to(side.p1);
    path.quad_to((40.0, 8.0), (36.0, 10.0));
    path.curve_to((30.0, 14.0), (8.0, 14.0), (0.0, 10.0));
    path.close_path();
    path.move_to((10.0, 0.0));
    path.line_to((20.0, 0.0));
    path.line_to((20.0, 5.0));
    path.line_to((10.0, 5.0));

    let xs = [-4.0, 0.0, 10.0, 15.0, 20.0, 36.0, 40.0, 48.0];
    let ys = [-12.0, -10.0, 0.0, rounded, side.p1.y, 5.0, 10.0, 14.0];
    let points: Vec<_> = ys.into_iter().flat_map(|y| xs.map(|x| Point::new(x, y))).collect();
    let horizontal = ys.map(|y| Line::new((-4.0, y), (48.0, y)));
    let vertical = xs.map(|x| Line::new((x, -12.0), (x, 14.0)));
    let lines: Vec<_> = horizontal.into_iter().chain(vertical).chain([Line::new((-4.0, -12.0), (48.0, 14.0))]).collect();
    for rule in [FillRule::EvenOdd, FillRule::NonZero] {
        compare_probe_region(&path, rule, &points, &lines);
    }
}

/// A rounded cut at a large coordinate still finds the contact at the end of the probe.
#[test]
fn indexed_probe_keeps_a_contact_past_the_end_box() {
    let x = 0.00000100001;
    let y = 3_000_000.0;
    let mut path = BezPath::new();
    path.move_to((x, y - 10.0));
    path.line_to((x, y));
    path.line_to((x, y + 10.0));
    path.line_to((10.0, y + 10.0));
    path.line_to((10.0, y - 10.0));
    path.close_path();
    let line = Line::new((-3_000_000.0, y), (0.0, y));
    compare_probe_region(&path, FillRule::EvenOdd, &[line.p0, line.p1, Point::new(x, y)], &[line]);

    let region = ProbeRegion::new(&path, FillRule::EvenOdd, Rect::from_points(line.p0, line.p1));
    let mut intervals = Vec::new();
    region.clip_line(line, &mut intervals);
    assert_eq!(intervals, [(1.0, 1.0)]);
}

/// A marquee examines nearby edges of a long mask, including implicit closures and hole edges.
#[test]
fn a_marquee_searches_nearby_edges_of_a_long_mask() {
    let mut row = BezPath::new();
    for i in 0..512 {
        let x = f64::from(i) * 20.0;
        for (left, top, right, bottom) in [(0.0, 0.0, 10.0, 10.0), (3.0, 3.0, 7.0, 7.0)] {
            row.move_to((x + left, top));
            row.line_to((x + right, top));
            row.line_to((x + right, bottom));
            row.line_to((x + left, bottom));
        }
    }
    let mut d = Document::new(10240.0, 20.0);
    let mut mask = Node::path(d.alloc_id(), PathData::from_bezpath(&row), Appearance::default());
    if let NodeKind::Path { rule, .. } = &mut mask.kind {
        *rule = FillRule::EvenOdd;
    }
    mask.locked = true;
    let x = 256.0 * 20.0;
    let mut square =
        |left, right| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x + left, 4.0, x + right, 6.0)), Appearance::default_art()));
    let hidden = square(4.0, 6.0);
    let touching = square(3.0, 4.0);
    let id = touching.id;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(mask), hidden, touching]);
    group.set_clips(true);
    d.insert(Some(d.layers[0].id), 0, group).unwrap();

    MARQUEE_REGION_WORK.set(0);
    assert_eq!(marquee(&d, Rect::new(x + 1.0, 1.0, x + 25.0, 9.0), None, true), [id]);
    let work = MARQUEE_REGION_WORK.get();
    assert!(work > 0 && work < 3000, "{work} box and winding checks");
}

/// A search of the boxes stops when its steps run out or when its caller has enough.
#[test]
fn a_search_of_boxes_stops_at_its_limit() {
    let row = (0..100u32).map(|i| (Rect::new(f64::from(i), 0.0, f64::from(i) + 0.5, 1.0), i)).collect();
    let index = BoxIndex::new(row).unwrap();
    let search = |rect: Rect, mut steps: usize, most: usize| {
        let mut found = Vec::new();
        let ended = index.visit_within(rect, &mut steps, &mut |&i| {
            found.push(i);
            found.len() < most
        });
        found.sort_unstable();
        (ended, found)
    };
    let all = Rect::new(0.0, 0.0, 100.0, 1.0);
    assert_eq!(search(all, 1000, 1000), (true, (0..100).collect::<Vec<u32>>()));
    assert_eq!(search(Rect::new(41.0, 0.0, 42.0, 1.0), 1000, 1000), (true, vec![41, 42]));
    assert_eq!(search(all, 1000, 3).1.len(), 3);
    let (ended, found) = search(all, 10, 1000);
    assert!(!ended && !found.is_empty() && found.len() < 100, "{} found in ten steps", found.len());
}

/// Boxes without a height, or without a width, are halved along the line they lie on. A search for one of 1024 looks at
/// both halves of seven parts and at the eight boxes of the last one.
#[test]
fn boxes_on_one_line_are_halved_along_it() {
    for across in [true, false] {
        let place = |i: u32| {
            let at = f64::from(i * 7 % 1024);
            if across { Rect::new(at, 3.0, at + 0.5, 3.0) } else { Rect::new(3.0, at, 3.0, at + 0.5) }
        };
        let index = BoxIndex::new((0..1024).map(|i| (place(i), i)).collect()).unwrap();
        MARQUEE_REGION_WORK.set(0);
        let mut found = vec![];
        index.visit(place(100), &mut |&i| found.push(i));
        assert_eq!(found, [100]);
        let work = MARQUEE_REGION_WORK.get();
        assert!(work > 0 && work < 60, "boxes side by side: {across}, {work} looked at");
    }
}

/// Offscreen and empty paths skip mask work; candidates in one query share a boundary build.
#[test]
fn clipped_marquee_culls_paths_before_building_shared_boundaries() {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    let a = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)), Appearance::default_art());
    let mut b = a.clone();
    b.id = d.alloc_id();
    let ids = [a.id, b.id];
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(a), Arc::new(b)], clip: true });
    d.insert(Some(layer), 0, group).unwrap();
    let query = |d: &Document| {
        MARQUEE_BOUNDARY_BUILDS.set(0);
        let picked = marquee(d, Rect::new(1.0, 1.0, 4.0, 4.0), None, true);
        (picked, MARQUEE_BOUNDARY_BUILDS.get())
    };
    let (picked, work) = query(&d);
    assert!(ids.iter().all(|id| !picked.contains(id)), "offscreen paths stay out");
    assert_eq!(work, 0, "offscreen paths do not evaluate mask boundaries");
    for id in ids {
        *d.node_mut(id).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(-5.0, -5.0, 15.0, 15.0));
    }
    let (picked, work) = query(&d);
    assert!(ids.iter().all(|id| !picked.contains(id)), "enclosing contours stay outside the marquee");
    assert_eq!(work, 1, "both candidate paths share one boundary build");
    for id in ids {
        *d.node_mut(id).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(2.0, 2.0, 3.0, 3.0));
    }
    let (picked, _) = query(&d);
    assert!(ids.iter().all(|id| picked.contains(id)), "inside contours still select");
    for id in ids {
        *d.node_mut(id).unwrap().path_data_mut().unwrap() = PathData::default();
    }
    let (picked, work) = query(&d);
    assert!(ids.iter().all(|id| !picked.contains(id)), "paths without bounds do not select");
    assert_eq!(work, 0, "missing path geometry does not evaluate mask boundaries");
}

#[test]
fn ancestor_clip_lines_keep_only_common_visible_portions() {
    let line = |a: (f64, f64), b: (f64, f64)| PathSeg::Line(Line::new(a, b));
    let across = line((-20.0, 50.0), (120.0, 50.0));
    assert_eq!(AncestorClips::default().clip_segment(across), [across]);
    let triangle = PathData::single(craft_geom::SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(0.0, 100.0)], true));
    let mask = Node::path(NodeId(0), triangle, Default::default());
    let nested = Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 0.0, 80.0, 100.0)), Default::default());
    let clips = AncestorClips(vec![PreparedClip::new(&mask, true), PreparedClip::new(&nested, true)]);
    let visible = clips.clip_segment(across);
    assert_eq!(visible.len(), 1);
    assert!(visible[0].start().distance(Point::new(20.0, 50.0)) < 1e-6);
    assert!(visible[0].end().distance(Point::new(50.0, 50.0)) < 1e-6, "the triangular mask cuts inside its bounds");
    let ranges = clips.shown_ranges(&across);
    let [(from, to)] = ranges[..] else { panic!("one range: {ranges:?}") };
    assert!((from - 40.0 / 140.0).abs() < 1e-6 && (to - 70.0 / 140.0).abs() < 1e-6, "where the piece is on the line: {ranges:?}");
    assert!(clips.clip_segment(line((60.0, 60.0), (80.0, 80.0))).is_empty());
    let inside = line((25.0, 10.0), (40.0, 20.0));
    assert_eq!(clips.shown_ranges(&inside), [WHOLE_SEGMENT]);
    assert_eq!(clips.clip_segment(inside), [inside], "a line that shows whole is unchanged");
    let mut empty = Node::group(NodeId(2), vec![]);
    empty.extras_mut().clip_intersect = true;
    let hides = AncestorClips(vec![PreparedClip::new(&empty, true)]);
    assert!(hides.clip_segment(across).is_empty());
    assert!(!hides.may_show(Rect::new(0.0, 0.0, 100.0, 100.0)));
}

/// The masks of a clip group whose clipping path is `path`.
fn masked_by(path: PathData) -> AncestorClips {
    AncestorClips(vec![PreparedClip::new(&Node::path(NodeId(0), path, Default::default()), true)])
}

#[test]
fn filled_ranges_follow_the_rectangles_fill_rule_at_its_sides() {
    let clips = masked_by(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)));
    let line = |a, b| PathSeg::Line(Line::new(a, b));
    let left = line((0.0, 25.0), (0.0, 75.0));
    let right = line((100.0, 25.0), (100.0, 75.0));
    assert_eq!(clips.filled_ranges(&left), [WHOLE_SEGMENT]);
    assert!(clips.filled_ranges(&right).is_empty());
    let across = line((-50.0, 50.0), (150.0, 50.0));
    let ranges = clips.filled_ranges(&across);
    let [(from, to)] = ranges[..] else { panic!("one range: {ranges:?}") };
    assert!((from - 0.25).abs() < 1e-6 && (to - 0.75).abs() < 1e-6, "{ranges:?}");
}

/// A line along the left side of a nested overlap is filled. One along its right side shows but is not
/// filled, although it lies inside the other member of the overlap.
#[test]
fn filled_ranges_follow_the_fill_rule_at_the_sides_of_a_nested_overlap() {
    let square = |id, x0, x1| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, 0.0, x1, 100.0)), Default::default()));
    let mut overlap = Node::group(NodeId(3), vec![square(1, 0.0, 100.0), square(2, 50.0, 150.0)]);
    overlap.extras_mut().clip_intersect = true;
    let mask = Node::group(NodeId(5), vec![Arc::new(overlap), square(4, 200.0, 250.0)]);
    let clips = AncestorClips(vec![PreparedClip::new(&mask, true)]);
    let line = |a, b| PathSeg::Line(Line::new(a, b));
    let left = line((50.0, 25.0), (50.0, 75.0));
    let right = line((100.0, 25.0), (100.0, 75.0));
    assert_eq!(clips.filled_ranges(&left), [WHOLE_SEGMENT]);
    assert_eq!(clips.shown_ranges(&right), [WHOLE_SEGMENT]);
    assert!(clips.filled_ranges(&right).is_empty());
    let ranges = clips.filled_ranges(&line((0.0, 50.0), (400.0, 50.0)));
    assert_eq!(ranges.len(), 2, "{ranges:?}");
    for ((from, to), (start, end)) in ranges.into_iter().zip([(0.125, 0.25), (0.5, 0.625)]) {
        assert!((from - start).abs() < 1e-6 && (to - end).abs() < 1e-6, "{from}..{to}");
    }
}

/// A curve is cut where it crosses the mask, a straight or a curved edge of it, and what is left lies
/// on the curve.
#[test]
fn a_curve_is_cut_where_it_leaves_the_mask() {
    let arch = PathSeg::Cubic(CubicBez::new((-40.0, 60.0), (0.0, -40.0), (100.0, -40.0), (140.0, 60.0)));
    let on_arch = |p: Point| arch.nearest(p, 1e-9).distance_sq < 1e-8;
    // Only its two legs lie in the rectangle: the top of the arch is above it.
    let straight = masked_by(shapes::rectangle(Rect::new(-20.0, 0.0, 120.0, 100.0)));
    let legs = straight.clip_segment(arch);
    let [left, right] = &legs[..] else { panic!("{legs:?}") };
    assert!((left.start().x + 20.0).abs() < 1e-4 && left.end().y.abs() < 1e-4, "{left:?}");
    assert!(right.start().y.abs() < 1e-4 && (right.end().x - 120.0).abs() < 1e-4, "{right:?}");
    assert!(left.end().x < right.start().x, "in order along the curve");
    for p in [left, right].into_iter().flat_map(|leg| [0.0, 0.3, 0.8, 1.0].map(|t| leg.eval(t))) {
        assert!(on_arch(p), "{p:?}");
    }

    let (center, radius) = (Point::new(50.0, 0.0), 40.0);
    let round = masked_by(shapes::ellipse(Rect::from_center_size(center, (2.0 * radius, 2.0 * radius))));
    let kept = round.clip_segment(arch);
    let [top] = &kept[..] else { panic!("{kept:?}") };
    // The four curves of a circle stray from it by less than 0.03% of the radius.
    assert!([top.start(), top.end()].iter().all(|p| (p.distance(center) - radius).abs() < 0.02), "{top:?}");
    assert!(on_arch(top.start()) && on_arch(top.end()) && on_arch(top.eval(0.5)));
    assert!(top.start().x < center.x && center.x < top.end().x);
}

/// A cubic converted from a quadratic curve, whose cubic term is rounding alone, is cut where it meets
/// the straight edge of the mask.
#[test]
fn a_curve_converted_from_a_quadratic_is_cut_at_a_straight_edge() {
    let quad = craft_geom::kurbo::QuadBez::new((60.44, 166.35), (360.74, 355.6), (468.22, 211.05));
    let left = masked_by(shapes::rectangle(Rect::new(0.0, 0.0, 250.0, 500.0)));
    let pieces = left.clip_segment(PathSeg::Cubic(quad.raise()));
    let [piece] = &pieces[..] else { panic!("{pieces:?}") };
    assert!(piece.start().distance(quad.p0) < 1e-9 && (piece.end().x - 250.0).abs() < 1e-5, "{piece:?}");
}

/// A mask of many segments holds the points, and cuts a line where, its outline says.
#[test]
fn a_mask_with_many_segments_holds_what_its_outline_does() {
    let spike = |i: u32| {
        let radius = if i.is_multiple_of(2) { 100.0 } else { 60.0 };
        Point::ZERO + craft_geom::Vec2::from_angle(f64::from(i) / 600.0 * std::f64::consts::TAU) * radius
    };
    let star = PathData::single(craft_geom::SubPath::polyline(&(0..600).map(spike).collect::<Vec<_>>(), true));
    let edge = star.to_bezpath();
    let clips = masked_by(star);
    let mut held = 0;
    for (x, y) in (-22..=22).flat_map(|x| (-22..=22).map(move |y| (f64::from(x) * 5.013, f64::from(y) * 5.017))) {
        let p = Point::new(x, y);
        if edge.segments().all(|s| s.nearest(p, 1e-6).distance_sq > 1e-4) {
            assert_eq!(clips.contains_inclusive(p), clips.contains(p), "{p:?}");
            held += u32::from(clips.contains(p));
        }
    }
    assert!(held > 100, "{held}");
    // One across the spikes at the sides, one down through those at the top and bottom.
    for line in [Line::new((-150.0, 20.3), (150.0, 20.3)), Line::new((20.3, -150.0), (20.3, 150.0))] {
        let pieces = clips.clip_segment(PathSeg::Line(line));
        assert!(pieces.len() > 1, "the spikes cut {line:?}");
        for piece in &pieces {
            assert!(clips.contains(piece.eval(0.5)), "{piece:?}");
            for p in [piece.start(), piece.end()] {
                assert!(edge.segments().any(|s| s.nearest(p, 1e-9).distance_sq < 1e-9), "{p:?}");
            }
        }
    }
}

/// A slanted line across a round mask is cut at the two crossings, and only the pieces of the circle beside
/// them are halved: the box round the line meets all of them.
#[test]
fn a_slanted_line_is_cut_by_a_round_mask_without_halving_all_of_it() {
    let radius = 200.0;
    let round = masked_by(shapes::ellipse(Rect::new(-radius, -radius, radius, radius)));
    let before = CROSSING_WORK.with(|c| c.get());
    let pieces = round.clip_segment(PathSeg::Line(Line::new((-250.0, -230.0), (250.0, 270.0))));
    let [piece] = &pieces[..] else { panic!("{pieces:?}") };
    for p in [piece.start(), piece.end()] {
        assert!((p.to_vec2().hypot() - radius).abs() < 0.1, "{p:?}");
    }
    // Halving everything the box round the line meets takes tens of thousands.
    let looked = CROSSING_WORK.with(|c| c.get()) - before;
    assert!((1..1_000).contains(&looked), "{looked}");
}

/// A piece along the edge of a mask shows, straight or curved, whichever way it runs. A segment that
/// only touches the mask gives nothing, although its anchor there shows.
#[test]
fn a_segment_along_a_masks_edge_shows_and_one_that_touches_does_not() {
    let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
    let square = masked_by(shapes::rectangle(frame));
    let along = square.clip_segment(PathSeg::Line(Line::new((150.0, 100.0), (50.0, 100.0))));
    let [piece] = &along[..] else { panic!("{along:?}") };
    assert!(piece.start().distance(Point::new(100.0, 100.0)) < 1e-6 && piece.end() == Point::new(50.0, 100.0), "{piece:?}");
    let touching = Line::new((100.0, 50.0), (150.0, 50.0));
    assert!(square.contains_inclusive(touching.p0));
    assert!(square.clip_segment(PathSeg::Line(touching)).is_empty());

    let circle = shapes::ellipse(frame);
    let edges: Vec<PathSeg> = circle.to_bezpath().segments().filter(|seg| matches!(seg, PathSeg::Cubic(_))).collect();
    let round = masked_by(circle);
    let same = edges[0];
    assert_eq!(round.clip_segment(same), [same]);
    assert_eq!(round.clip_segment(same.reverse()), [same.reverse()]);
}

/// A curve that crosses a straight edge of a mask a quarter, half and three quarters of the way along is
/// cut at the crossings, and so is a line that crosses a curved edge of a mask there.
#[test]
fn a_segment_that_meets_a_masks_edge_at_even_steps_is_cut_there() {
    let wave = CubicBez::new((0.0, -96.0), (100.0 / 3.0, 416.0 / 3.0), (200.0 / 3.0, -416.0 / 3.0), (100.0, 96.0));
    let corners = [(-20.0, -200.0), (20.0, -200.0), (20.0, 0.0), (120.0, 0.0), (120.0, 200.0), (-20.0, 200.0)].map(Point::from);
    let straight = masked_by(PathData::single(craft_geom::SubPath::polyline(&corners, true)));
    let mut sides = craft_geom::SubPath::polyline(&[wave.p0, wave.p3, Point::new(100.0, 300.0), Point::new(0.0, 300.0)], true);
    sides.anchors[0].h_out = wave.p1;
    sides.anchors[1].h_in = wave.p2;
    let curved = masked_by(PathData::single(sides));
    let line = PathSeg::Line(Line::new((0.0, 0.0), (100.0, 0.0)));
    let cases = [
        (straight.shown_ranges(&PathSeg::Cubic(wave)), vec![(0.0, 0.2), (0.25, 0.5), (0.75, 1.0)]),
        (curved.shown_ranges(&line), vec![(0.0, 0.25), (0.5, 0.75)]),
    ];
    for (shown, expected) in cases {
        assert_eq!(shown.len(), expected.len(), "{shown:?}");
        for (a, b) in shown.iter().zip(&expected) {
            assert!((a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6, "{shown:?} for {expected:?}");
        }
    }
}

/// An even-odd mask leaves a hole even when both contours wind in the same direction.
#[test]
fn a_hole_in_a_mask_cuts_a_segment_in_two() {
    let mut ring = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    ring.subpaths.extend(shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)).subpaths);
    let mut mask = Node::path(NodeId(0), ring, Default::default());
    if let NodeKind::Path { rule, .. } = &mut mask.kind {
        *rule = FillRule::EvenOdd;
    }
    let clips = AncestorClips(vec![PreparedClip::new(&mask, true)]);
    let across = PathSeg::Line(Line::new((10.0, 50.0), (90.0, 50.0)));
    let ranges = clips.filled_ranges(&across);
    assert_eq!(ranges.len(), 2);
    for ((from, to), (start, end)) in ranges.into_iter().zip([(0.0, 0.375), (0.625, 1.0)]) {
        assert!((from - start).abs() < 1e-6 && (to - end).abs() < 1e-6, "{from}..{to}");
    }
    let pieces = clips.clip_segment(across);
    let ends: Vec<_> = pieces.iter().map(|s| (s.start().x.round(), s.end().x.round())).collect();
    assert_eq!(ends, [(10.0, 40.0), (60.0, 90.0)]);
    assert!(!clips.contains_inclusive(Point::new(50.0, 50.0)));
    assert!(clips.contains_inclusive(Point::new(40.0, 50.0)), "the edge of the hole shows");
}

proptest::proptest! {
    /// A point of a curve lies in a piece that shows exactly when the mask holds it, away from its edge.
    #[test]
    fn the_pieces_of_a_curve_are_what_the_mask_holds(
        c in proptest::array::uniform8(-150.0..150.0f64),
        t in 0.0..1.0f64,
    ) {
        let circle = shapes::ellipse(Rect::new(-60.0, -40.0, 70.0, 80.0));
        let edge = circle.to_bezpath();
        let clips = masked_by(circle);
        let curve = PathSeg::Cubic(CubicBez::new((c[0], c[1]), (c[2], c[3]), (c[4], c[5]), (c[6], c[7])));
        let p = curve.eval(t);
        proptest::prop_assume!(edge.segments().all(|s| s.nearest(p, 1e-6).distance_sq > 0.01));
        let shown = clips.clip_segment(curve).iter().any(|piece| piece.nearest(p, 1e-9).distance_sq < 1e-6);
        proptest::prop_assert_eq!(shown, clips.contains(p));
    }
}

/// A press beside the frame of clipping type hits the frame when it has paint, and not when only its
/// Crop Marks draw.
#[test]
fn a_clipping_frame_that_only_crop_marks_draw_is_not_hit() {
    use crate::{CharStyle, TextKind, TextObject};
    for (fill, hit) in [(Paint::None, None), (Paint::solid(Color::BLACK), Some(HitKind::Bounds))] {
        let mut look = Appearance::basic(fill, Paint::None, 0.0);
        look.effects.push(crate::Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true });
        let mut t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)) };
        t.type_path_paint = Some(Box::new(look));
        let clip = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        assert!(clip.clip_paint().background.is_some(), "the frame is drawn");
        let d = Document::new(400.0, 400.0);
        // One point outside the frame, within the tolerance.
        let got = clip_background_hit(&clip, Point::new(201.0, 150.0), HitOptions::default(), &d.symbol_boxes(), true, &|_| true, &mut |_, _| true)
            .map(|(kind, _)| kind);
        assert_eq!(got, hit);
    }
}

/// The painted frames of a story that clips are selectable beside its letters, each of them, and unpainted ones are not.
#[test]
fn painted_frames_of_a_clipping_story_are_hit() {
    use crate::{CharStyle, TextKind, TextObject};

    for painted in [true, false] {
        let mut d = Document::new(500.0, 400.0);
        let frames = [100.0, 300.0].map(|x| {
            let mut t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0)) };
            let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
            t.type_path_paint = painted.then(|| Box::new(stroke));
            Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))))
        });
        let clip = d.alloc_id();
        let mut story = Node::group(clip, frames.to_vec());
        story.extras_mut().clip_pieces = true;
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(120.0, 120.0, 180.0, 180.0)), Appearance::default_art());
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(story), Arc::new(art)]);
        group.set_clips(true);
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let at = |x: f64| hit_test(&d, Point::new(x, 150.0), HitOptions { tol: 1.0, ..Default::default() }).map(|h| h.leaf);
        let hit = painted.then_some(clip);
        assert_eq!([at(205.0), at(405.0), at(250.0)], [hit, hit, None], "painted: {painted}");
    }
}

/// A symbol part is picked by its clipping stroke where that stroke overlaps a type frame edge.
#[test]
fn a_symbol_picks_clipping_paint_before_the_type_frame_edge() {
    use crate::{CharStyle, TextKind, TextObject};

    let mut d = Document::new(400.0, 400.0);
    let mut t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)) };
    let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
    let path = Arc::new(Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(140.0, 180.0, 160.0, 198.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0),
    ));
    let mut pieces = Node::group(d.alloc_id(), vec![text, path]);
    pieces.extras_mut().clip_pieces = true;
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art());
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(pieces), Arc::new(art)]);
    group.set_clips(true);
    d.symbols.push(crate::Symbol { name: "Clip".into(), dynamic: true, art: Arc::new(group) });
    let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Clip".into(), xf: craft_geom::Affine::IDENTITY });
    let pick = |x, clip_outlines| {
        let opt = HitOptions { tol: 0.5, clip_outlines, ..Default::default() };
        symbol_part_at(&d, &inst, Point::new(x, 200.25), opt)
    };
    assert_eq!(pick(150.0, true), Some(vec![0, 1]));
    assert_eq!(pick(120.0, true), Some(vec![0, 0]));
    assert_eq!(pick(120.0, false), None);
}

/// A clipping frame's outer stroke is selectable, but ancestor clips still hide it.
#[test]
fn review13_clipping_frame_outer_stroke_hit() {
    use crate::{CharStyle, TextKind, TextObject};
    for (ancestor, symbol) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = Document::new(400.0, 400.0);
        let mut t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)) };
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 20.0)));
        let id = d.alloc_id();
        let foreground = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(120.0, 120.0, 180.0, 180.0)), Appearance::default_art());
        let foreground_id = foreground.id;
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(Node::new(id, NodeKind::Text(Box::new(t)))), Arc::new(foreground)]);
        group.set_clips(true);
        if ancestor {
            let clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default());
            group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(group)]);
            group.set_clips(true);
        }
        let expected = if symbol {
            d.symbols.push(crate::Symbol { name: "Clip".into(), dynamic: false, art: Arc::new(group) });
            let instance = d.alloc_id();
            group = Node::new(instance, NodeKind::SymbolInstance { symbol: "Clip".into(), xf: craft_geom::Affine::IDENTITY });
            instance
        } else {
            id
        };
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let opt = HitOptions { tol: 1.0, ..Default::default() };
        assert_eq!(hit_test(&d, Point::new(205.0, 150.0), opt).map(|h| h.leaf), if ancestor { None } else { Some(expected) });
        assert!(hit_test(&d, Point::new(230.0, 150.0), opt).is_none());
        if symbol {
            let inst = d.node(expected).unwrap();
            assert_eq!(symbol_part_at(&d, inst, Point::new(205.0, 150.0), opt), (!ancestor).then(|| vec![0]));
            assert!(symbol_part_at(&d, inst, Point::new(230.0, 150.0), opt).is_none());
            if !ancestor {
                assert_eq!(symbol_part_at(&d, inst, Point::new(150.0, 150.0), opt), Some(vec![1]));
                let mut locked = d.clone();
                let root = Arc::make_mut(&mut locked.symbols[0].art);
                Arc::make_mut(&mut root.children_mut().unwrap()[0]).locked = true;
                let inst = locked.node(expected).unwrap();
                assert!(symbol_part_at(&locked, inst, Point::new(205.0, 150.0), opt).is_none());
                assert_eq!(hit_test(&locked, Point::new(205.0, 150.0), opt).map(|h| h.leaf), Some(expected));
            }
        }
        if !symbol {
            if !ancestor {
                assert_eq!(
                    hit_test(&d, Point::new(150.0, 150.0), opt).map(|h| h.leaf),
                    Some(foreground_id),
                    "clipped foreground art paints above the frame background"
                );
            }
            d.node_mut(id).unwrap().locked = true;
            assert_eq!(locked_objects_at(&d, Point::new(205.0, 150.0), opt).contains(&id), !ancestor);
            let mut full: Vec<_> = (0..MAX_LOCKED_AT).map(|i| NodeId(i as u64)).collect();
            let before = full.clone();
            locked_children(&d.layers[0].children().unwrap()[0], Point::new(205.0, 150.0), opt, &d.symbol_boxes(), &mut full);
            assert_eq!(full, before, "a full result list stays within its limit");
        }
    }
}

/// How type that places its graphics by `xf` places the art of a symbol without a recorded size.
fn inline_at(xf: craft_geom::Affine) -> InlinePlacement {
    Document::new(1.0, 1.0).inline_placement("", xf)
}

/// The art of a symbol made from a 2 pt square is ten times smaller at its natural size than in
/// symbol space. In type that shows it four times as large, its 6 pt stroke is 24 pt wide and takes
/// clicks 12 pt past the square.
#[test]
fn the_stroke_of_a_small_inline_graphic_takes_clicks_past_its_shape() {
    let mut d = Document::new(300.0, 300.0);
    let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 6.0);
    // The corners of a mitered stroke may reach several times its width.
    for i in &mut stroke.items {
        if let crate::AppearanceItem::Stroke(s) = i {
            s.join = crate::appearance::LineJoin::Round;
        }
    }
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), stroke);
    d.unknown.insert(crate::SYMBOL_SIZES.into(), serde_json::json!({ "Dot": [2.0, 2.0] }));
    let placement = d.inline_placement("Dot", craft_geom::Affine::scale(4.0));
    let mut placed = square.clone();
    placement.place(&mut placed);
    assert_eq!(placed.geometric_bounds(), Some(Rect::new(-4.0, -4.0, 4.0, 4.0)));
    assert_eq!(placed.appearance.stroke_width(), 24.0);
    let (symbols, opt) = (d.symbol_boxes(), HitOptions::default());
    let on_stroke = Point::new(15.0, 0.0);
    assert!(hit_any(&placed, on_stroke, opt, &symbols).is_some());
    assert!(placed_may_reach(&square, placement, on_stroke, opt, &symbols));
    assert!(!placed_may_reach(&square, placement, Point::new(40.0, 0.0), opt, &symbols));
}

/// An inline graphic turned with its type is not passed over for a click on a copy of a Grid Repeat:
/// the copies stay in rows along the document's axes, outside the turned box of the graphic. Art
/// without a Repeat, and art only scaled evenly, is passed over away from its box.
#[test]
fn a_turned_grid_repeat_may_reach_its_copies_outside_its_turned_box() {
    use craft_geom::Affine;
    let mut d = Document::new(300.0, 300.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    let mut spec = crate::pattern::RepeatSpec::grid(vec![Arc::new(square.clone())], 20.0, 20.0);
    let crate::pattern::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
    (*rows, *cols) = (1, 2);
    let tiles = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
    group_symbol(&mut d, "Tiles", vec![Arc::new(tiles.clone())]);
    let instance = instance_of(&mut d, "Tiles");
    let symbols = d.symbol_boxes();
    let opt = HitOptions::default();
    let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
    // The turned square is 20√2 wide, so the center of the second copy is that and the spacing
    // to the right of the first copy's.
    let second = turn * Point::new(10.0, 10.0) + craft_geom::Vec2::new(20.0 * 2.0_f64.sqrt() + 20.0, 0.0);
    for art in [&tiles, &*instance] {
        let mut placed = art.clone();
        placed.transform(turn, true);
        assert!(hit_any(&placed, second, opt, &symbols).is_some(), "the second copy is drawn there");
        assert!(placed_may_reach(art, inline_at(turn), second, opt, &symbols), "the click is on the second copy");
        for even in [Affine::translate((5.0, 5.0)), Affine::scale(2.0)] {
            assert!(!placed_may_reach(art, inline_at(even), Point::new(250.0, 250.0), opt, &symbols), "away from the copies");
        }
    }
    // Turning an instance back lays its copies out along the axes of the art again. A quarter turn
    // and its inverse give the exact identity.
    let quarter = Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
    let mut turned = (*instance).clone();
    turned.transform(quarter, true);
    let mut back = turned.clone();
    back.transform(quarter.inverse(), true);
    let unturned = Point::new(59.0, 1.0);
    assert!(hit_any(&back, unturned, opt, &symbols).is_some(), "the corner of the second copy is drawn there");
    assert!(symbols.lays_out_repeats_again(&turned, quarter.inverse()), "the instance turned back");
    assert!(placed_may_reach(&turned, inline_at(quarter.inverse()), unturned, opt, &symbols), "the click is on the copy turned back");
    assert!(!placed_may_reach(&square, inline_at(turn), second, opt, &symbols), "art without a Repeat");
}

/// With Select Blends and Envelopes by Artwork on, a copy of a Grid Repeat in an inline graphic of
/// turned type is hit outside the box of the type: in the type itself, in type nested in another
/// inline graphic, in a symbol instance that shows the type, and in type turned inside a symbol.
#[test]
fn a_repeat_copy_in_nested_inline_graphics_is_hit_outside_the_type_box() {
    use crate::text::{InlineArt, TextRun};
    use craft_geom::Affine;
    // Each inline graphic where the type is, without the shaping that the engine registers.
    set_text_outline(|symbols, n, _, place| {
        let NodeKind::Text(t) = &n.kind else { return None };
        let graphics = t.runs.iter().filter_map(|r| {
            let symbol = &r.inline.as_ref()?.symbol;
            place(symbols.symbol_art(symbol)?, symbols.document().inline_placement(symbol, t.xf))
        });
        Some(Node::group(n.id, graphics.collect()))
    });
    let mut d = Document::new(300.0, 300.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    let mut spec = crate::pattern::RepeatSpec::grid(vec![Arc::new(square.clone())], 60.0, 60.0);
    let crate::pattern::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
    (*rows, *cols) = (1, 2);
    let tiles = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
    group_symbol(&mut d, "Tiles", vec![Arc::new(tiles)]);
    group_symbol(&mut d, "Square", vec![Arc::new(square)]);
    // Type as wide as the two copies in a row.
    let mut inline_type = |symbol: &str| {
        let mut text = crate::TextObject::point(Point::ZERO, "", crate::CharStyle::default());
        text.runs = vec![TextRun::inline(InlineArt::new(symbol), crate::CharStyle::default())];
        text.cached_bounds = Some(Rect::new(0.0, 0.0, 100.0, 20.0));
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))
    };
    let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
    let [text, nested, cycle, plain] = ["Tiles", "Type", "Cycle", "Square"].map(&mut inline_type);
    let mut turned_inside = text.clone();
    turned_inside.transform(turn, true);
    let mut shows_turned = inline_type("Turned");
    shows_turned.transform(turn.inverse(), true);
    group_symbol(&mut d, "Type", vec![Arc::new(text.clone())]);
    group_symbol(&mut d, "Turned", vec![Arc::new(turned_inside)]);
    group_symbol(&mut d, "Cycle", vec![Arc::new(cycle.clone())]);
    let instance = instance_of(&mut d, "Type");
    let turned_instance = instance_of(&mut d, "Turned");
    group_symbol(&mut d, "Holder", vec![instance.clone()]);
    let holder = instance_of(&mut d, "Holder");
    let symbols = d.symbol_boxes();
    let opt = HitOptions { painted_live_art_only: true, ..Default::default() };
    // The center of the second copy, 20√2 and the spacing to the right of the first copy's.
    let second = turn * Point::new(10.0, 10.0) + craft_geom::Vec2::new(20.0 * 2.0_f64.sqrt() + 60.0, 0.0);
    let placed = |art: &Node, xf: Affine| {
        let mut placed = art.clone();
        placed.transform(xf, true);
        placed
    };
    let cases = [
        ("the type", &text, turn),
        ("type in an inline graphic", &nested, turn),
        ("a symbol instance", &*instance, turn),
        ("an instance in symbol art", &*holder, turn),
        ("type turned in symbol art", &*turned_instance, Affine::IDENTITY),
    ];
    for (name, art, xf) in cases {
        let n = placed(art, xf);
        let reach = click_reach(&n, &symbols, opt).unwrap();
        assert!(!reach.inflate(opt.tol, opt.tol).contains(second), "{name}: the copy is outside the box");
        assert!(placed_may_reach(art, inline_at(xf), second, opt, &symbols), "{name}: placed as an inline graphic");
        let parent = Node::group(NodeId(9000), vec![Arc::new(n.clone())]);
        assert!(!may_hit(&parent, 0, &n, second, opt, &symbols, true), "{name}: hit by its box elsewhere");
        let _art_only = LiveArtOnly::set(opt);
        assert!(may_hit(&parent, 0, &n, second, opt, &symbols, true), "{name}: as a key");
        assert!(hit_any(&n, second, opt, &symbols).is_some(), "{name}: on the second copy");
        assert!(hit_any(&n, Point::new(250.0, 250.0), opt, &symbols).is_none(), "{name}: away from the copies");
    }
    assert!(symbols.shows_turned_repeats_inline(&shows_turned, Affine::IDENTITY), "type that shows turned type");
    let _art_only = LiveArtOnly::set(opt);
    for (name, art, xf) in [
        ("a symbol that shows itself", &cycle, turn),
        ("a graphic without a Repeat", &plain, turn),
        ("type only moved", &nested, Affine::translate((5.0, 5.0))),
        ("type only scaled evenly", &nested, Affine::scale(2.0)),
    ] {
        assert!(!symbols.shows_turned_repeats_inline(art, xf), "{name}");
        assert!(!placed_may_reach(art, inline_at(xf), Point::new(250.0, 250.0), opt, &symbols), "{name}: outside its box");
        assert!(!inlines_pass_reach(&placed(art, xf), opt, &symbols), "{name}: passed over by its box");
    }
}

/// A grid repeat keeps the placement of each copy when Outline shows past its source's mask.
#[test]
fn outline_remaining_repeat_admits_the_unclipped_copy_edge() {
    let mut d = Document::new(1000.0, 300.0);
    let (mask, art) = half_clipped(&mut d);
    let mut source = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    source.set_clips(true);
    let repeat = crate::pattern::RepeatSpec {
        kind: crate::pattern::RepeatKind::Grid {
            h_spacing: 250.0,
            v_spacing: 250.0,
            rows: 1,
            cols: 2,
            grid_type: crate::pattern::TileType::Grid,
            flip_rows: false,
            flip_cols: false,
        },
        source: vec![Arc::new(source)],
    };
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Repeat(repeat.clone()))).unwrap();
    let transforms = repeat.transforms(Some(&d));
    assert_eq!(transforms.len(), 2);
    let pitch = transforms[1] * Point::new(0.0, 0.0) - transforms[0] * Point::new(0.0, 0.0);
    assert!((pitch - craft_geom::Vec2::new(350.0, 0.0)).hypot() < 1e-6, "the source mask still determines the grid pitch");
    let inside = transforms[1] * Point::new(50.0, 50.0);
    let past = transforms[1] * Point::new(200.0, 50.0);
    let outline = HitOptions { outline: true, ..Default::default() };
    let copies = repeat.expand(Some(&d));
    assert_eq!(copies.len(), 2);
    assert_eq!(hit_any(&copies[1], past, outline, &d.symbol_boxes()), Some(HitKind::Outline), "the placed copy has this edge");
    assert_eq!(hit_test(&d, inside, HitOptions::default()).map(|h| h.leaf), Some(id), "the repeat paints its second copy");
    assert_eq!(hit_test(&d, past, HitOptions::default()), None, "Preview clips the edge");
    assert_eq!(hit_test(&d, past, outline).map(|h| (h.leaf, h.kind)), Some((id, HitKind::Outline)));
}

/// A distant hover on a large valid repeat should be culled before any live-art expansion.
#[test]
fn outline_remaining_repeat_miss_does_not_expand_copies() {
    let mut d = Document::new(30000.0, 30000.0);
    let (mask, art) = half_clipped(&mut d);
    let mut source = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    source.set_clips(true);
    let repeat = crate::pattern::RepeatSpec {
        kind: crate::pattern::RepeatKind::Grid {
            h_spacing: 250.0,
            v_spacing: 250.0,
            rows: 80,
            cols: 80,
            grid_type: crate::pattern::TileType::Grid,
            flip_rows: false,
            flip_cols: false,
        },
        source: vec![Arc::new(source)],
    };
    let transforms = repeat.transforms(Some(&d));
    assert_eq!(transforms.len(), 80 * 80, "all requested copies fit the repeat budget");
    let first_edge = transforms[0] * Point::new(50.0, 0.5);
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Repeat(repeat))).unwrap();
    let outline = HitOptions { outline: true, ..Default::default() };
    let before = LIVE_EVALUATED.with(std::cell::Cell::get);
    let (miss, leaves, _) = with_art_limit(100_000, || hit_test(&d, Point::new(-10000.0, -10000.0), outline));
    let evaluated = LIVE_EVALUATED.with(std::cell::Cell::get) - before;
    assert_eq!(hit_test(&d, first_edge, outline).map(|h| h.leaf), Some(id), "the large repeat draws hittable art");
    assert_eq!(miss, None);
    assert_eq!(evaluated, 0, "a distant miss must not expand the repeat's nodes");
    assert_eq!(leaves, 0, "no copy needs a leaf hit test");
}

/// A symbol-part pick beyond a mask must also be reachable by a document-level click.
#[test]
fn outline_remaining_symbol_root_admits_its_unclipped_part() {
    let mut d = Document::new(300.0, 200.0);
    let (mask, art) = half_clipped(&mut d);
    let layer_id = d.alloc_id();
    let mut layer = Node::layer(layer_id, "Masked", crate::LayerColor::Preset(2));
    if let NodeKind::Layer { children, template, .. } = &mut layer.kind {
        *children = vec![Arc::new(mask), Arc::new(art)];
        *template = true;
    }
    layer.set_clips(true);
    let root = Node::group(d.alloc_id(), vec![Arc::new(layer)]);
    d.symbols.push(crate::Symbol { dynamic: true, name: "Clipped".into(), art: Arc::new(root) });
    let inst = instance_of(&mut d, "Clipped");
    let id = inst.id;
    d.insert(Some(d.layers[0].id), 0, Arc::unwrap_or_clone(inst)).unwrap();
    let outline = HitOptions { outline: true, ..Default::default() };
    let past = Point::new(150.0, 0.5);
    let inside = Point::new(50.0, 50.0);
    assert_eq!(hit_test(&d, inside, HitOptions::default()).map(|h| h.leaf), Some(id));
    assert_eq!(symbol_part_at(&d, d.node(id).unwrap(), past, outline), None, "template keeps its mask");
    assert_eq!(hit_test(&d, past, outline), None, "template art is clipped");
    let root = Arc::make_mut(&mut d.symbols[0].art);
    let layer = Arc::make_mut(&mut root.children_mut().unwrap()[0]);
    if let NodeKind::Layer { template, .. } = &mut layer.kind {
        *template = false;
    }
    assert_eq!(symbol_part_at(&d, d.node(id).unwrap(), past, outline), Some(vec![0, 1]), "the drawn part is pickable");
    assert_eq!(symbol_part_at(&d, d.node(id).unwrap(), past, HitOptions::default()), None);
    assert_eq!(hit_test(&d, past, HitOptions::default()), None);
    // Bounds for missing and cyclic definitions fall back to a small placeholder. A root
    // admission fix must not walk their otherwise unreachable art to find this distant edge.
    let mut missing = d.clone();
    missing.symbols.clear();
    assert_eq!(hit_test(&missing, past, outline), None);
    let mut cyclic = d.clone();
    let self_instance = instance_of(&mut cyclic, "Clipped");
    Arc::make_mut(&mut cyclic.symbols[0].art).children_mut().unwrap().push(self_instance);
    assert_eq!(hit_test(&cyclic, past, outline), None);
    assert_eq!(hit_test(&d, past, outline).map(|h| h.leaf), Some(id), "the instance must be admitted to select that part");
}

/// A path has real anchors inside, on the boundary of, and past an ordinary clipping path.
fn outline_remaining_anchor_fixture() -> (Document, NodeId, NodeId) {
    let mut d = Document::new(300.0, 200.0);
    let (mask, _) = half_clipped(&mut d);
    let art_id = d.alloc_id();
    let points = [Point::new(50.0, 50.0), Point::new(100.0, 50.0), Point::new(200.0, 50.0)];
    let art = Node::path(
        art_id,
        PathData::single(craft_geom::SubPath::polyline(&points, false)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
    );
    let group_id = d.alloc_id();
    let mut group = Node::group(group_id, vec![Arc::new(mask), Arc::new(art)]);
    group.set_clips(true);
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    (d, group_id, art_id)
}

#[test]
fn outline_remaining_source_anchor_visibility_follows_the_drawn_path() {
    let (d, _, art) = outline_remaining_anchor_fixture();
    let inside = Point::new(50.0, 50.0);
    let boundary = Point::new(100.0, 50.0);
    let past = Point::new(200.0, 50.0);
    let outline = HitOptions { outline: true, ..SELECTING };
    let mut preview = SourceAnchorVisibility::new(&d, SELECTING, 128);
    assert!(preview.shows(art, inside));
    assert!(preview.shows(art, boundary));
    assert!(!preview.shows(art, past));
    assert_eq!(hit_test(&d, past, outline).map(|h| h.leaf), Some(art), "the source anchor is on drawn art");
    let mut visible = SourceAnchorVisibility::new(&d, outline, 128);
    assert!(visible.shows(art, inside));
    assert!(visible.shows(art, boundary));
    assert!(visible.shows(art, past), "Outline exposes the source anchor past the mask");
}

#[test]
fn outline_remaining_ancestor_clips_follow_the_drawn_path() {
    let (d, _, art) = outline_remaining_anchor_fixture();
    let inside = Point::new(50.0, 50.0);
    let boundary = Point::new(100.0, 50.0);
    let past = Point::new(200.0, 50.0);
    let outline = HitOptions { outline: true, ..SELECTING };
    let preview = AncestorClips::new(&d, art, SELECTING);
    assert!(preview.contains(inside));
    assert!(preview.contains_inclusive(boundary));
    assert!(!preview.contains_inclusive(past));
    let line = PathSeg::Line(Line::new(Point::new(150.0, 50.0), past));
    assert!(preview.clip_segment(line).is_empty());
    assert_eq!(hit_test(&d, past, outline).map(|h| h.leaf), Some(art));
    let visible = AncestorClips::new(&d, art, outline);
    assert!(visible.contains(inside));
    assert!(visible.contains_inclusive(boundary));
    assert!(visible.contains_inclusive(past), "the ancestor mask does not hide the drawn anchor");
    assert_eq!(visible.clip_segment(line), [line], "the visible segment is whole in Outline");
}

#[test]
fn outline_remaining_view_marquee_reaches_art_past_the_mask() {
    let (d, group, art) = outline_remaining_anchor_fixture();
    let inside = Rect::new(60.0, 45.0, 70.0, 55.0);
    let past = Rect::new(180.0, 45.0, 190.0, 55.0);
    assert_eq!(marquee_in_view(&d, inside, None, true, false, false), [art]);
    assert_eq!(marquee_in_view(&d, inside, None, true, true, false), [art]);
    assert!(marquee_in_view(&d, past, None, true, false, false).is_empty());
    assert!(marquee_in(d.node(group).unwrap(), inside).is_some(), "legacy geometric marquee keeps the mask");
    assert!(marquee_in(d.node(group).unwrap(), past).is_none(), "legacy geometric marquee is still clipped");
    assert_eq!(marquee_in_view(&d, past, None, true, true, false), [art]);
}

/// An identity placement of a generated source through the real Repeat evaluator.
fn outline_one_cell_grid(children: Vec<Arc<Node>>) -> Node {
    use crate::pattern::{RepeatKind, RepeatSpec};
    let mut repeat = RepeatSpec::grid(children, 0.0, 0.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a Grid") };
    (*rows, *cols) = (1, 1);
    Node::new(NodeId(0), NodeKind::Repeat(repeat))
}

/// A generated source may contain converted outlines and live type with the same id. Only the
/// glyph outlines expanded from the live type should retain the color glyph's clip box.
#[test]
fn outline_remaining_generated_type_collision_keeps_only_live_glyph_masks() {
    let mut d = Document::new(700.0, 300.0);
    let text_id = d.alloc_id();
    let converted_id = d.alloc_id();
    let mut text = Node::new(text_id, NodeKind::Text(Box::new(crate::TextObject::point(Point::new(50.0, 90.0), "A", crate::CharStyle::default()))));
    let mut glyphs = |id, x: f64| {
        let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x + 40.0, 40.0, x + 140.0, 140.0)), Appearance::default());
        let layer = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x + 39.0, 0.0, x + 100.0, 200.0)), Appearance::default_art());
        let mut glyph = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(layer)]);
        glyph.set_clips(true);
        let mut g = Node::group(id, vec![Arc::new(glyph)]);
        g.extras_mut().type_outlines = true;
        g
    };
    let mut converted = glyphs(converted_id, 300.0);
    // The stored members have distinct ids. Intertwine's raised copies legitimately share id 0.
    let area = shapes::rectangle(Rect::new(0.0, 0.0, 600.0, 250.0));
    text.extras_mut().intertwine = Some(Box::new(area.clone()));
    converted.extras_mut().intertwine = Some(Box::new(area));
    let expanded = crate::intertwine::expand(&[Arc::new(text), Arc::new(converted)]);
    assert_eq!(expanded.len(), 4, "two original members and two raised copies");
    let live_copy = &expanded[2];
    let converted_copy = &expanded[3];
    let live_id = live_copy.children().unwrap()[1].id;
    assert_eq!(live_id, converted_copy.children().unwrap()[1].id);
    assert!(matches!(live_copy.children().unwrap()[1].kind, NodeKind::Text(_)));
    assert!(converted_copy.children().unwrap()[1].extras().type_outlines);
    // Use the raised copies as a generated source for a one-cell Grid. Its
    // identity placement evaluates the actual converted source through live_art.
    // At the evaluated-type seam, replace just the live Text with synthetic glyphs.
    let source = outline_one_cell_grid(vec![Arc::new((*live_copy).clone()), Arc::new((*converted_copy).clone())]);
    let synthetic_live = glyphs(live_id, 0.0);
    let evaluated = |outline| {
        let art = live_art(&d, &source, outline);
        assert_eq!(art.len(), 1);
        let mut members = art[0].children().unwrap().iter().map(|n| (**n).clone()).collect::<Vec<_>>();
        assert_eq!(members.len(), 2);
        members[0].children_mut().unwrap()[1] = Arc::new(synthetic_live.clone());
        members
    };
    let outlined = evaluated(true);
    let preview = evaluated(false);
    let symbols = d.symbol_boxes();
    let outline = HitOptions { outline: true, ..SELECTING };
    let hit = |p, opt: HitOptions| hit_live_art(&source, if opt.outline { &outlined } else { &preview }, p, opt, &symbols);
    assert_eq!(hit(Point::new(100.0, 90.0), outline), Some(HitKind::Outline), "live glyph edge inside its mask");
    assert_eq!(hit(Point::new(39.0, 90.0), outline), None, "live glyph remains clipped");
    assert_eq!(hit(Point::new(400.0, 90.0), outline), Some(HitKind::Outline), "converted glyph edge inside its former box");
    assert_eq!(hit(Point::new(339.0, 90.0), SELECTING), None, "Preview retains the converted art's mask");
    assert_eq!(hit(Point::new(339.0, 90.0), outline), Some(HitKind::Outline), "converted glyph edge is drawn past its former mask");
    assert_eq!(hit(Point::new(370.0, 90.0), outline), None, "converted glyph remains hollow");
}

/// A non-template child with Preview off overrides the template's drawing mode without becoming editable.
#[test]
fn outline_remaining_template_child_preview_off_is_visible_but_not_editable() {
    let (mut d, group, _, art) = masked_square(false);
    let top = d.layers[0].id;
    let group = d.remove(group).unwrap();
    let child_id = d.alloc_id();
    let mut child = Node::layer(child_id, "Outlined", crate::LayerColor::Preset(2));
    if let NodeKind::Layer { children, .. } = &mut child.kind {
        *children = vec![group];
    }
    d.insert(Some(top), 0, child).unwrap();
    let outline = HitOptions { outline: true, ..Default::default() };
    let past = Point::new(0.5, 20.0);
    let inside = Point::new(90.0, 90.0);
    assert_eq!(hit_test_visible(&d, past, outline).map(|h| h.leaf), Some(art), "ordinary Outline draws the edge");
    if let NodeKind::Layer { template, .. } = &mut d.node_mut(top).unwrap().kind {
        *template = true;
    }
    assert_eq!(hit_test_visible(&d, inside, HitOptions::default()).map(|h| h.leaf), Some(art), "template art is visible in Preview");
    assert_eq!(hit_test_visible(&d, past, outline), None, "template with a Preview-on child keeps the mask");
    if let NodeKind::Layer { preview, .. } = &mut d.node_mut(child_id).unwrap().kind {
        *preview = false;
    }
    assert_eq!(hit_test_visible(&d, past, HitOptions::default()).map(|h| h.leaf), Some(art), "child also draws in Outline in a Preview document");
    assert_eq!(hit_test(&d, past, outline), None, "template is not editable");
    assert_eq!(hit_test_visible(&d, past, HitOptions { hide_templates: true, ..outline }), None, "hidden template stays hidden");
    assert_eq!(
        hit_test_visible(&d, past, HitOptions { ignore_layer_preview: true, ..outline }),
        None,
        "ignoring layer Preview keeps the template mask"
    );
    assert_eq!(
        hit_test_visible(&d, past, outline).map(|h| (h.leaf, h.kind)),
        Some((art, HitKind::Outline)),
        "child's Preview-off mode exposes the drawn edge"
    );
}

/// Flipped nested Grids rebuild along the document axes, including the unclipped source.
#[test]
fn outline_repeat_reach_covers_transformed_nested_grid() {
    use crate::pattern::{RepeatKind, RepeatSpec};
    let mut d = Document::new(1000.0, 400.0);
    let (mask, art) = half_clipped(&mut d);
    let mut source = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    source.set_clips(true);
    let mut inner = RepeatSpec::grid(vec![Arc::new(source)], 20.0, 0.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut inner.kind else { panic!("a Grid") };
    (*rows, *cols) = (1, 3);
    let inner = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(inner)));
    let mut outer = RepeatSpec::grid(vec![inner], 20.0, 0.0);
    let RepeatKind::Grid { rows, cols, flip_cols, .. } = &mut outer.kind else { panic!("a Grid") };
    (*rows, *cols, *flip_cols) = (1, 2, true);
    let node = Node::new(d.alloc_id(), NodeKind::Repeat(outer.clone()));
    let symbols = d.symbol_boxes();
    let opt = HitOptions { outline: true, ..SELECTING };
    let reach = click_reach(&node, &symbols, opt).unwrap();
    for outer_copy in outer.expand(Some(&d)) {
        let nested = &outer_copy.children().unwrap()[0];
        let NodeKind::Repeat(spec) = &nested.kind else { panic!("a nested Grid") };
        for copy in spec.expand(Some(&d)) {
            let source = &copy.children().unwrap()[0];
            let art = &source.children().unwrap()[1];
            for (_, _, a) in art.path_data().unwrap().anchors() {
                assert!(reach.inflate(1e-6, 1e-6).contains(a.p), "the reach encloses every placed art anchor");
            }
        }
    }
}

/// Radial and Mirror copies keep the full source reach through their placement transforms.
#[test]
fn outline_repeat_reach_covers_rotated_and_mirrored_sources() {
    use crate::pattern::RepeatSpec;
    let mut d = Document::new(1000.0, 1000.0);
    let (mask, art) = half_clipped(&mut d);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    group.set_clips(true);
    let source = vec![Arc::new(group)];
    let repeats = [RepeatSpec::radial(source.clone(), 5, Some(200.0)), RepeatSpec::mirror(source, 30.0, 100.0)];
    let symbols = d.symbol_boxes();
    let opt = HitOptions { outline: true, ..SELECTING };
    for repeat in repeats {
        let node = Node::new(NodeId(0), NodeKind::Repeat(repeat.clone()));
        let reach = click_reach(&node, &symbols, opt).unwrap();
        let copies = repeat.expand(Some(&d));
        assert!(copies.len() > 1);
        for copy in copies {
            let art = &copy.children().unwrap()[0].children().unwrap()[1];
            for (_, _, anchor) in art.path_data().unwrap().anchors() {
                assert!(reach.inflate(1e-6, 1e-6).contains(anchor.p), "the reach encloses the placed unclipped art");
            }
        }
    }
}

/// Synthetic color-glyph art at the evaluated-type seam: one painted layer crosses its clip box.
/// The evaluator gives all the outline pieces the live Text's id; stored art can have its own ids.
fn outline_review3_color_glyph(id: NodeId, x: f64, mut piece_id: impl FnMut() -> NodeId) -> Node {
    let mut mask = Node::path(piece_id(), shapes::rectangle(Rect::new(x + 40.0, 40.0, x + 140.0, 140.0)), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut mask.kind {
        *clipping = true;
    }
    let layer = Node::path(piece_id(), shapes::rectangle(Rect::new(x + 39.0, 0.0, x + 100.0, 200.0)), Appearance::default_art());
    let mut glyph = Node::group(piece_id(), vec![Arc::new(mask), Arc::new(layer)]);
    glyph.set_clips(true);
    let mut group = Node::group(id, vec![Arc::new(glyph)]);
    group.extras_mut().type_outlines = true;
    group
}

/// A nested symbol's converted type can share a generated live Text id. The renderer's
/// outline_type_art excludes that live id, so its evaluated glyph edge is drawn past the mask.
#[test]
fn outline_review3_cross_symbol_type_collision_exposes_live_edge() {
    let mut d = Document::new(700.0, 300.0);
    // A static symbol definition may have an id-less root (as in the renderer's generated
    // symbol tests). Give its stored descendants individual ids, and keep the layer ids unique.
    let converted = outline_review3_color_glyph(NodeId(0), 300.0, || d.alloc_id());
    d.symbols.push(crate::Symbol { dynamic: false, name: "Converted type".into(), art: Arc::new(converted) });
    let mut text =
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(50.0, 90.0), "A", crate::CharStyle::default()))));
    let mut instance = Arc::unwrap_or_clone(instance_of(&mut d, "Converted type"));
    let area = shapes::rectangle(Rect::new(0.0, 0.0, 650.0, 250.0));
    text.extras_mut().intertwine = Some(Box::new(area.clone()));
    instance.extras_mut().intertwine = Some(Box::new(area));
    let expanded = crate::intertwine::expand(&[Arc::new(text), Arc::new(instance)]);
    assert_eq!(expanded.len(), 4);
    let live = &expanded[2].children().unwrap()[1];
    let nested = &expanded[3].children().unwrap()[1];
    assert!(matches!(live.kind, NodeKind::Text(_)));
    assert_eq!(live.id, NodeId(0));
    assert!(matches!(&nested.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Converted type"));
    let symbols = d.symbol_boxes();
    let definition = symbols.symbol_art("Converted type").unwrap();
    assert_eq!(definition.id, live.id);
    assert!(definition.extras().type_outlines);
    assert!(symbols.art_bounds("Converted type").unwrap().contains(Point::new(395.0, 90.0)));
    let marked = mark_source_outlines(definition, false).unwrap();
    let placed = d.place_symbol_art("Converted type", &marked, craft_geom::Affine::IDENTITY).unwrap();
    let glyphs = outline_review3_color_glyph(live.id, 0.0, || live.id);
    let source = Node::group(NodeId(0), vec![Arc::new(expanded[2].clone()), Arc::new(expanded[3].clone())]);
    let outline = HitOptions { outline: true, ..SELECTING };
    let outside = Point::new(39.0, 90.0);
    let inside = Point::new(100.0, 90.0);
    let art = [glyphs, placed];
    assert_eq!(hit_live_art(&expanded[2], &art[..1], inside, outline, &symbols), Some(HitKind::Outline), "live glyph edge inside its mask");
    assert_eq!(hit_live_art(&expanded[2], &art[..1], outside, outline, &symbols), None, "without the nested symbol, live type retains its mask");
    assert_eq!(hit_live_art(&source, &art, inside, outline, &symbols), Some(HitKind::Outline));
    assert_eq!(
        hit_live_art(&source, &art, Point::new(339.0, 90.0), outline, &symbols),
        Some(HitKind::Outline),
        "converted glyph at a different position"
    );
    assert_eq!(hit_live_art(&source, &art[1..], outside, outline, &symbols), None, "the nested symbol cannot account for a hit on the live glyph");
    assert_eq!(hit_live_art(&source, &art, outside, SELECTING, &symbols), None, "Preview clips the glyph");
    assert_eq!(
        hit_live_art(&source, &art, outside, outline, &symbols),
        Some(HitKind::Outline),
        "the renderer's cross-symbol fallback exposes the live glyph edge"
    );
}

/// Independently evaluated live glyphs can equal pre-existing converted glyphs in a generated
/// source. Equality of their geometry and ids must not remove the live group's clip retention.
#[test]
fn outline_review3_equal_generated_glyphs_keep_live_masks() {
    let mut d = Document::new(300.0, 300.0);
    let mut text =
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(50.0, 90.0), "A", crate::CharStyle::default()))));
    let converted_id = d.alloc_id();
    let mut converted = outline_review3_color_glyph(converted_id, 0.0, || d.alloc_id());
    let area = shapes::rectangle(Rect::new(0.0, 0.0, 250.0, 250.0));
    text.extras_mut().intertwine = Some(Box::new(area.clone()));
    converted.extras_mut().intertwine = Some(Box::new(area));
    let expanded = crate::intertwine::expand(&[Arc::new(text), Arc::new(converted)]);
    assert_eq!(expanded.len(), 4);
    let live = &expanded[2].children().unwrap()[1];
    let converted = &expanded[3].children().unwrap()[1];
    assert!(matches!(live.kind, NodeKind::Text(_)));
    assert_eq!(live.id, NodeId(0));
    assert_eq!(converted.id, live.id);
    // Model the evaluated color glyph independently, using the ids the type evaluator assigns
    // to every outline piece. Only the converted group was present as outlines in the source.
    let evaluated_live = outline_review3_color_glyph(live.id, 0.0, || live.id);
    assert_eq!(&evaluated_live, converted.as_ref(), "the two groups have identical values");
    assert!(!Arc::ptr_eq(&evaluated_live.children().unwrap()[0], &converted.children().unwrap()[0]), "independent glyph storage");
    let source = outline_one_cell_grid(vec![Arc::new(expanded[2].clone()), Arc::new(expanded[3].clone())]);
    // Evaluate the generated members through the real source preprocessing and
    // identity Grid placement. The synthetic live glyph is independently generated.
    let evaluated = live_art(&d, &source, true);
    assert_eq!(evaluated.len(), 1);
    let evaluated_converted = (*evaluated[0].children().unwrap()[1].children().unwrap()[1]).clone();
    assert!(evaluated_converted.extras().converted_type);
    assert!(!evaluated_live.extras().converted_type);
    let symbols = d.symbol_boxes();
    let outline = HitOptions { outline: true, ..SELECTING };
    let inside = Point::new(100.0, 90.0);
    let outside = Point::new(39.0, 90.0);
    let hit = |art: &Node, p| hit_live_art(&source, std::slice::from_ref(art), p, outline, &symbols);
    assert_eq!(hit(&evaluated_live, inside), Some(HitKind::Outline), "live glyph has a pickable edge inside its mask");
    assert_eq!(hit(&evaluated_converted, outside), Some(HitKind::Outline), "converted glyph is exposed past its mask");
    assert_eq!(hit(&evaluated_converted, Point::new(70.0, 90.0)), None, "converted glyph stays hollow");
    assert_eq!(
        hit_live_art(&expanded[2], std::slice::from_ref(&evaluated_live), outside, outline, &symbols),
        None,
        "live glyph alone keeps its mask"
    );
    // A hit on both parts together would legitimately find the coincident converted edge.
    assert_eq!(hit(&evaluated_live, outside), None, "the independently evaluated live glyph must still keep its mask");
}

/// Once an ordinary symbol's bounds and classification are warm, off-art hover admission need
/// not spend the shared symbol-art allowance walking its definition again.
#[test]
fn outline_review3_cached_ordinary_symbol_hover_preserves_art_budget() {
    let mut d = Document::new(600.0, 600.0);
    let members = (0..256)
        .map(|i| {
            let x = f64::from(i % 16) * 10.0;
            let y = f64::from(i / 16) * 10.0;
            Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 5.0, y + 5.0)), Appearance::default_art()))
        })
        .collect();
    group_symbol(&mut d, "Tiles", members);
    let inst = instance_of(&mut d, "Tiles");
    let id = inst.id;
    d.insert(Some(d.layers[0].id), 0, Arc::unwrap_or_clone(inst)).unwrap();
    let outline = HitOptions { outline: true, ..SELECTING };
    let inside = Point::new(2.0, 2.0);
    let outside = Point::new(500.0, 500.0);
    assert_eq!(hit_test(&d, inside, outline).map(|h| h.leaf), Some(id), "normal root symbol hit");
    assert_eq!(symbol_part_at(&d, d.node(id).unwrap(), inside, outline), Some(vec![0]), "the root contains ordinary pickable path art");
    assert_eq!(hit_test(&d, outside, outline), None, "warm the off-art admission inputs");
    assert_eq!(hit_test(&d, outside, outline), None, "repeat the warm miss");
    let limit = 4096;
    let (remaining, _, _) = with_art_limit(limit, || {
        let _walk = ArtWalk::open();
        assert_eq!(hit_test(&d, outside, outline), None);
        assert_eq!(hit_test(&d, outside, outline), None);
        ART_WALK_LEFT.get().unwrap()
    });
    assert!(remaining > limit - 256, "two cached misses must cost less than one definition walk, used {} objects", limit - remaining);
}

/// A partial classification consumes the shared allowance and cannot be reused.
/// A changed definition must be scanned again even when its old arc is alive.
#[test]
fn outline_symbol_admission_classification_invalidates_on_edit() {
    let mut d = Document::new(600.0, 600.0);
    let members = (0..256).map(|i| Arc::new(square(&mut d, f64::from(i) * 10.0, 0.0))).collect();
    group_symbol(&mut d, "Tiles", members);
    let old = d.symbols[0].art.clone();
    with_art_limit(16, || {
        let _walk = ArtWalk::open();
        assert_eq!(symbol_extends_outline(&old), None);
        assert!(ArtWalk::used_up());
    });
    with_art_limit(512, || {
        let _walk = ArtWalk::open();
        assert_eq!(symbol_extends_outline(&old), Some(false));
        assert!(ART_WALK_LEFT.get().unwrap() < 512 - 256);
    });
    with_art_limit(16, || {
        let _walk = ArtWalk::open();
        assert_eq!(symbol_extends_outline(&old), Some(false));
        assert_eq!(ART_WALK_LEFT.get(), Some(16));
    });
    Arc::make_mut(&mut d.symbols[0].art).set_clips(true);
    with_art_limit(512, || {
        let _walk = ArtWalk::open();
        assert_eq!(symbol_extends_outline(&d.symbols[0].art), Some(true));
        assert!(ART_WALK_LEFT.get().unwrap() < 512 - 256);
        assert_eq!(symbol_extends_outline(&old), Some(false));
    });
}

/// [`half_clipped`] as a clip group moved by `y`: shown from 0 to 100, its art reaching to 200.
fn half_clipped_group(d: &mut Document, y: f64) -> Arc<Node> {
    let (mask, art) = half_clipped(d);
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    clip.set_clips(true);
    Arc::new(moved(&clip, craft_geom::Affine::translate((0.0, y))))
}

/// In Preview, a layer of a symbol whose Preview is off shows its art past the clipping paths in it.
/// Clicks and marquees reach that art past the instance's box, also in a group, in another symbol
/// or a repeat or blend in one, and on a moved and scaled instance. The clipped art beside the layer stays hidden there.
#[test]
fn a_preview_off_layer_in_symbol_art_is_reached_past_its_mask_in_preview() {
    use craft_geom::Affine;
    let scaled = Affine::translate((30.0, 10.0)) * Affine::scale(1.5);
    for (nest, xf) in ["", "symbol", "repeat", "blend"].into_iter().flat_map(|nest| [(nest, Affine::IDENTITY), (nest, scaled)]) {
        let mut d = Document::new(600.0, 600.0);
        let l = d.layers[0].id;
        let mut layer = Node::layer(d.alloc_id(), "Off", crate::LayerColor::Preset(2));
        let exposed = half_clipped_group(&mut d, 0.0);
        if let NodeKind::Layer { children, preview, .. } = &mut layer.kind {
            (*children, *preview) = (vec![exposed], false);
        }
        let hidden = half_clipped_group(&mut d, 200.0);
        group_symbol(&mut d, "Mixed", vec![Arc::new(layer), hidden]);
        let mut symbol = "Mixed";
        if !nest.is_empty() {
            let mut inner = instance_of(&mut d, "Mixed");
            if nest == "repeat" {
                inner = Arc::new(outline_one_cell_grid(vec![inner]));
            } else if nest == "blend" {
                let children = vec![inner, Arc::new(square(&mut d, 0.0, 400.0))];
                let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(0), ..Default::default() };
                inner = Arc::new(Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) }));
            }
            group_symbol(&mut d, "Outer", vec![inner]);
            symbol = "Outer";
        }
        let inst = d.alloc_id();
        let g = d.alloc_id();
        let node = Node::new(inst, NodeKind::SymbolInstance { symbol: symbol.into(), xf });
        d.insert(Some(l), 0, Node::group(g, vec![Arc::new(node)])).unwrap();
        let at = |x: f64, y: f64, opt: HitOptions| hit_test(&d, xf * Point::new(x, y), opt).map(|h| h.leaf);
        let touched = |x: f64, y: f64| {
            let r = Rect::from_center_size(xf * Point::new(x, y), (20.0, 20.0));
            (marquee(&d, r, None, false), marquee(&d, r, None, true))
        };
        let opt = HitOptions::default();
        assert_eq!(at(50.0, 50.0, opt), Some(inst), "in the box, nested {nest}");
        assert_eq!(at(200.0, 50.0, opt), Some(inst), "on the exposed edge, nested {nest}");
        assert_eq!(at(200.0, 50.0, HitOptions { ignore_layer_preview: true, ..opt }), None, "the layer taken in Preview, nested {nest}");
        assert_eq!(at(150.0, 50.0, opt), None, "inside the exposed outline, nested {nest}");
        assert_eq!(at(200.0, 250.0, opt), None, "the clipped art beside the layer, nested {nest}");
        assert_eq!(touched(200.0, 50.0), (vec![g], vec![inst]), "marquee on the exposed edge, nested {nest}");
        assert_eq!(touched(150.0, 50.0), (vec![], vec![]), "marquee inside the exposed outline, nested {nest}");
        assert_eq!(touched(200.0, 250.0), (vec![], vec![]), "marquee on the clipped art beside the layer, nested {nest}");
    }
}

/// Instances far from a click leave the shared allowance for the instance under it, so art past
/// that instance's mask is still hit and touched: copies at different scales of a definition of
/// plain objects, with and without appearance changes of their own, and moved copies of one that
/// holds a repeat.
#[test]
fn distant_clipped_instances_leave_the_art_allowance_for_a_near_one() {
    use craft_geom::Affine;
    for (repeat, changed, scales) in [(false, false, true), (false, true, true), (true, false, false), (true, false, true)] {
        let mut d = Document::new(9000.0, 9000.0);
        let l = d.layers[0].id;
        let mut members = vec![half_clipped_group(&mut d, 0.0)];
        members.extend((0..62).map(|_| Arc::new(square(&mut d, 0.0, 0.0))));
        if repeat {
            let dot = Arc::new(square(&mut d, 0.0, 0.0));
            members.push(Arc::new(outline_one_cell_grid(vec![dot])));
        }
        group_symbol(&mut d, "Clipped", members);
        let mut place = |xf: Affine, at: usize| {
            let mut inst = Arc::unwrap_or_clone(instance_of(&mut d, "Clipped"));
            if let NodeKind::SymbolInstance { xf: placed, .. } = &mut inst.kind {
                *placed = xf;
            }
            if changed {
                inst.extras_mut().symbol_overrides =
                    vec![crate::SymbolOverride { path: vec![1], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
            }
            d.insert(Some(l), at, inst).unwrap()
        };
        let near = place(Affine::IDENTITY, 0);
        for i in 1..=100 {
            let scale = if scales { 1.0 + f64::from(i) / 100.0 } else { 1.0 };
            place(Affine::translate((4000.0 + f64::from(i), 4000.0)) * Affine::scale(scale), usize::try_from(i).unwrap());
        }
        let outline = HitOptions { outline: true, ..HitOptions::default() };
        let case = format!("repeat {repeat}, changed {changed}, scales {scales}");
        let edge = Point::new(200.0, 50.0);
        // 100 placements of the definition would take more than 6,000 objects.
        let (hit, ..) = with_art_limit(2000, || hit_test(&d, edge, outline).map(|h| h.leaf));
        assert_eq!(hit, Some(near), "click, {case}");
        let (touched, ..) = with_art_limit(2000, || marquee_in_view(&d, Rect::from_center_size(edge, (20.0, 20.0)), None, false, true, false));
        assert_eq!(touched, [near], "marquee, {case}");
        // A far instance is still reached past its own mask.
        let far = Affine::translate((4100.0, 4000.0)) * Affine::scale(if scales { 2.0 } else { 1.0 });
        assert!(hit_test(&d, far * Point::new(200.0, 50.0), outline).is_some(), "far, {case}");
        // A moved copy takes the box measured for the first one.
        if repeat && !scales {
            let symbols = d.symbol_boxes();
            let mut measured = 0;
            let mut boxes = [near, d.layers[0].children().unwrap()[1].id].into_iter().map(|id| {
                let measure = || {
                    measured += 1;
                    Some(Some(Rect::new(0.0, 0.0, 1.0, 1.0)))
                };
                symbols.outline_placement(d.node(id).unwrap(), false, measure).unwrap().unwrap()
            });
            assert_eq!((boxes.next(), boxes.next()), (Some(Rect::new(0.0, 0.0, 1.0, 1.0)), Some(Rect::new(4001.0, 4000.0, 4002.0, 4001.0))));
            drop(boxes);
            assert_eq!(measured, 1);
        }
    }
}

/// A symbol whose only art is clipped by members that share no area has no box, and Outline view
/// still draws that art: clicks and marquees there reach it. In Preview it shows only in a layer
/// whose Preview is off.
#[test]
fn outline_reaches_symbol_art_whose_mask_leaves_no_region() {
    for preview in [true, false] {
        outline_reaches_art_without_a_region(preview);
    }
}

fn outline_reaches_art_without_a_region(preview: bool) {
    let mut d = Document::new(600.0, 400.0);
    let mut leaf = |r: Rect| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default_art()));
    let members = vec![leaf(Rect::new(0.0, 0.0, 40.0, 40.0)), leaf(Rect::new(60.0, 0.0, 100.0, 40.0))];
    let art = leaf(Rect::new(0.0, 0.0, 200.0, 100.0));
    let mut mask = Node::group(d.alloc_id(), members);
    mask.extras_mut().clip_intersect = true;
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), art]);
    clip.set_clips(true);
    let mut layer = Node::layer(d.alloc_id(), "Art", crate::LayerColor::Preset(2));
    if let NodeKind::Layer { children, preview: on, .. } = &mut layer.kind {
        children.push(Arc::new(clip));
        *on = preview;
    }
    group_symbol(&mut d, "Hidden", vec![Arc::new(layer)]);
    assert!(d.symbol_boxes().art("Hidden").is_none(), "the art has no box");
    let inst = instance_of(&mut d, "Hidden");
    let id = inst.id;
    d.insert(Some(d.layers[0].id), 0, Arc::unwrap_or_clone(inst)).unwrap();
    let edge = Point::new(200.0, 50.0);
    let r = Rect::from_center_size(edge, (20.0, 20.0));
    let outline = HitOptions { outline: true, ..HitOptions::default() };
    assert_eq!(hit_test(&d, edge, outline).map(|h| h.leaf), Some(id));
    assert_eq!(hit_test(&d, Point::new(150.0, 50.0), outline), None, "inside the outline");
    assert_eq!(marquee_in_view(&d, r, None, false, true, false), [id]);
    let shown = (!preview).then_some(id);
    assert_eq!(hit_test(&d, edge, HitOptions::default()).map(|h| h.leaf), shown, "Preview, layer preview {preview}");
    assert_eq!(marquee(&d, r, None, false), Vec::from_iter(shown), "Preview, layer preview {preview}");
}

/// Outline view draws a template layer in Preview, so its clipping paths clip by the region their
/// live effects give them: a click, a part's outline, a marquee and the ancestor clips all follow
/// the moved region, in symbol art and on the canvas.
#[test]
fn a_template_layer_in_outline_view_clips_by_the_region_of_its_masks_effects() {
    set_clip_region(moved_clip_region);
    let outline = HitOptions { outline: true, ..HitOptions::default() };
    // `test.move` moves the region from 20..80 to 120..180, over a bar from 0 to 300.
    let template = |d: &mut Document| {
        let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::default());
        mask.appearance.effects.push(test_move());
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 50.0, 300.0, 60.0)), Appearance::default_art());
        let art_id = art.id;
        let mut layer = Node::layer(d.alloc_id(), "Template", crate::LayerColor::Preset(2));
        if let NodeKind::Layer { children, template, .. } = &mut layer.kind {
            (*children, *template) = (vec![Arc::new(mask), Arc::new(art)], true);
        }
        layer.set_clips(true);
        (layer, art_id)
    };
    let (shown, old, past) = (Point::new(150.0, 50.0), Point::new(50.0, 50.0), Point::new(250.0, 50.0));
    let mut d = Document::new(400.0, 200.0);
    let (layer, art) = template(&mut d);
    d.layers.push(Arc::new(layer));
    let at = |p: Point| hit_test_visible(&d, p, outline).map(|h| h.leaf);
    assert_eq!((at(shown), at(old), at(past)), (Some(art), None, None), "on the canvas");
    let clips = AncestorClips::new(&d, art, outline);
    assert_eq!((clips.contains(shown), clips.contains(old), clips.contains(past)), (true, false, false), "ancestor clips");

    let mut d = Document::new(400.0, 200.0);
    let (layer, _) = template(&mut d);
    let root = Node::group(d.alloc_id(), vec![Arc::new(layer)]);
    d.symbols.push(crate::Symbol { dynamic: true, name: "Template".into(), art: Arc::new(root) });
    let inst = instance_of(&mut d, "Template");
    let id = inst.id;
    d.insert(Some(d.layers[0].id), 0, Arc::unwrap_or_clone(inst)).unwrap();
    let n = d.node(id).unwrap();
    let at = |p: Point| hit_test(&d, p, outline).map(|h| h.leaf);
    assert_eq!((at(shown), at(past)), (Some(id), None), "the instance");
    let touched = |p: Point| marquee_in_view(&d, Rect::from_center_size(p, (10.0, 10.0)), None, false, true, false);
    assert_eq!((touched(shown), touched(past)), (vec![id], vec![]), "a marquee");
    let b = craft_geom::kurbo::Shape::bounding_box(&symbol_part_outline_in_view(&d, n, &[0, 1], outline).unwrap());
    assert!((b.x0 - 120.0).abs() < 1e-6 && (b.x1 - 180.0).abs() < 1e-6, "the part's outline: {b:?}");
}

/// Outline view draws the art of a blend or an envelope whole, so a marquee there touches its
/// contours past the clipping paths in its sources, on the canvas and in symbol art. In Preview a
/// marquee touches it by its box.
#[test]
fn an_outline_marquee_touches_blend_and_envelope_contours_past_their_masks() {
    for (envelope, symbol) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut d = Document::new(600.0, 600.0);
        let l = d.layers[0].id;
        let source = half_clipped_group(&mut d, 0.0);
        let kind = if envelope {
            NodeKind::Envelope {
                content: vec![source],
                kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 100.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(craft_geom::Affine::IDENTITY),
            }
        } else {
            let end = Arc::new(square(&mut d, 0.0, 300.0));
            NodeKind::Blend { children: vec![source, end], spec: Default::default() }
        };
        let live = Node::new(d.alloc_id(), kind);
        let id = if symbol {
            group_symbol(&mut d, "Live", vec![Arc::new(live)]);
            let inst = instance_of(&mut d, "Live");
            d.insert(Some(l), 0, Arc::unwrap_or_clone(inst)).unwrap()
        } else {
            d.insert(Some(l), 0, live).unwrap()
        };
        let touched =
            |x: f64, outline: bool| marquee_in_view(&d, Rect::from_center_size(Point::new(x, 50.0), (20.0, 20.0)), None, false, outline, false);
        let case = format!("envelope {envelope}, in a symbol {symbol}");
        assert_eq!(touched(50.0, false), [id], "its box in Preview, {case}");
        assert!(touched(200.0, false).is_empty(), "past its box in Preview, {case}");
        assert_eq!(touched(200.0, true), [id], "the exposed edge in Outline view, {case}");
        assert!(touched(150.0, true).is_empty(), "inside the exposed outline, {case}");
    }
}
