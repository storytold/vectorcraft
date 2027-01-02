//! Drawing again only what an edit changed gives the pixels of drawing it all again.

use crate::*;
use craft_geom::{Anchor, PathData, Point, SubPath, Vec2, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::Appearance;

const W: u32 = 160;
const H: u32 = 120;

/// A view that doesn't line the art up with the pixels, so the edges are anti-aliased.
fn view() -> Affine {
    Affine::translate((3.3, 2.7)) * Affine::scale(1.37)
}

fn rect(d: &mut Document, r: Rect, fill: Color) -> Node {
    let id = d.alloc_id();
    Node::path(id, shapes::rectangle(r), Appearance::basic(Paint::solid(fill), Paint::solid(Color::BLACK), 2.0))
}

fn shadow() -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 6.0, "y": 6.0, "blur": 4.0, "opacity": 75.0}),
        visible: true,
    }
}

/// A layer with a rectangle, a group at half opacity holding two, a clip group, and one with a
/// drop shadow; the ids of the loose rectangle, a member of each group, and the shadowed one.
fn document() -> (Document, [NodeId; 5]) {
    let mut d = Document::new(110.0, 80.0);
    let l = d.layers[0].id;
    let loose = rect(&mut d, Rect::new(5.0, 5.0, 25.0, 20.0), Color::rgb(1.0, 0.0, 0.0));
    let loose = d.insert(Some(l), 0, loose).unwrap();
    let (a, b) = (
        rect(&mut d, Rect::new(30.0, 5.0, 50.0, 25.0), Color::rgb(0.0, 0.6, 0.0)),
        rect(&mut d, Rect::new(40.0, 15.0, 60.0, 35.0), Color::rgb(0.0, 0.0, 1.0)),
    );
    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(a), Arc::new(b)], clip: false });
    group.opacity = 0.5;
    let member = group.children().unwrap()[1].id;
    d.insert(Some(l), 1, group).unwrap();
    let (mask, art) =
        (rect(&mut d, Rect::new(5.0, 40.0, 30.0, 60.0), Color::WHITE), rect(&mut d, Rect::new(0.0, 45.0, 40.0, 55.0), Color::rgb(0.8, 0.4, 0.0)));
    let clipped = art.id;
    let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
    d.insert(Some(l), 2, clip).unwrap();
    let mut shadowed = rect(&mut d, Rect::new(60.0, 45.0, 80.0, 60.0), Color::rgb(0.9, 0.9, 0.2));
    shadowed.appearance.effects.push(shadow());
    let shadowed = d.insert(Some(l), 3, shadowed).unwrap();
    let other = rect(&mut d, Rect::new(85.0, 10.0, 105.0, 30.0), Color::rgb(0.5, 0.0, 0.5));
    let other = d.insert(Some(l), 4, other).unwrap();
    (d, [loose, member, clipped, shadowed, other])
}

/// Draws `new` again only where it changed from `old`, over `old` drawn whole, and checks that
/// this is `new` drawn whole; returns what changed. Measured afresh ([`changed`]) and by the
/// renderer that drew `old`, which then draws the part ([`Renderer::changed`]): both must hold.
fn redraw(old: &Document, new: &Document) -> Changed {
    let opts = RenderOptions::default();
    let after = Renderer::new().render(new, W, H, view(), &opts);
    let change = changed(old, new);
    let mut fresh = Renderer::new();
    let before = fresh.render(old, W, H, view(), &opts);
    patched(&mut fresh, &before, new, change, &after, &opts);
    let mut r = Renderer::new();
    let before = r.render(old, W, H, view(), &opts);
    let measured = r.changed(old, new, &opts);
    patched(&mut r, &before, new, measured, &after, &opts);
    change
}

/// `before` with `new` drawn again by `r` with `opts` only where `change` says, checked against
/// `after`. The part drawn again has its own origin, and the rasterizer's coordinates round
/// differently there: that part is checked exactly against the whole drawn from the same origin,
/// and against `after` to within one level where a pixel differs from its neighbors (an edge or a
/// ramp), exactly elsewhere. The pixels around the part are those of `after` exactly.
fn patched(r: &mut Renderer, before: &Rendered, new: &Document, change: Changed, after: &Rendered, opts: &RenderOptions) {
    let mut patched = Rendered { width: W, height: H, pixels: before.pixels.clone() };
    match change {
        Changed::Everything => patched.pixels = after.pixels.clone(),
        Changed::Nothing => {}
        Changed::Area(area) => {
            if let Some([x0, y0, x1, y1]) = view_pixels(area, view(), W, H) {
                let from_corner = Affine::translate((-f64::from(x0), -f64::from(y0))) * view();
                let part = r.render(new, x1 - x0, y1 - y0, from_corner, opts);
                let whole = Renderer::new().render(new, W - x0, H - y0, from_corner, opts);
                for y in 0..y1 - y0 {
                    let (from, to) = ((y * (x1 - x0) * 4) as usize, (((y0 + y) * W + x0) * 4) as usize);
                    let n = ((x1 - x0) * 4) as usize;
                    let drawn = &part.pixels[from..from + n];
                    let expected = (y * (W - x0) * 4) as usize;
                    assert!(drawn == &whole.pixels[expected..expected + n], "{change:?}: row {y} differs from the whole drawn from its corner");
                    assert_drawn_alike(drawn, after, after, [x0, y0 + y], &format!("{change:?}: drawn again only there"));
                    patched.pixels[to..to + n].copy_from_slice(&after.pixels[to..to + n]);
                }
            }
        }
    }
    assert!(patched.pixels == after.pixels, "{change:?}: drawn again only there, it differs from drawing it all");
}

/// Checks `row`, pixels of a part of a view drawn from an origin of its own, against the pixels of
/// `whole` from (`x0`, `y`) on: to within one level where a pixel of `edges` differs from its
/// neighbors (an edge or a ramp), which the part's coordinates can round differently, and exactly
/// elsewhere. `edges` is `whole`, or the same view of the art in it that is not copied from a raster.
pub(super) fn assert_drawn_alike(row: &[u8], whole: &Rendered, edges: &Rendered, [x0, y]: [u32; 2], what: &str) {
    assert_eq!((edges.width, edges.height), (whole.width, whole.height));
    for (i, got) in row.as_chunks::<4>().0.iter().enumerate() {
        let x = x0 + i as u32;
        let i = ((y * whole.width + x) * 4) as usize;
        let want = &whole.pixels[i..i + 4];
        let edge = |x: u32, y: u32| edges.pixels[((y * edges.width + x) * 4) as usize..][..4] != edges.pixels[i..i + 4];
        let around = [(x.saturating_sub(1), y), ((x + 1).min(whole.width - 1), y), (x, y.saturating_sub(1)), (x, (y + 1).min(whole.height - 1))];
        let level = u8::from(around.iter().any(|&(x, y)| edge(x, y)));
        let near = got.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= level);
        assert!(near, "{what}, ({x}, {y}) is {got:?} instead of {want:?}");
    }
}

fn area(c: Changed) -> Rect {
    match c {
        Changed::Area(a) => a,
        other => panic!("an area: {other:?}"),
    }
}

#[test]
fn removing_the_last_blend_in_trim_view_repaints_the_artboard_edges() {
    use vectorcraft_color::BlendMode;

    let mut before = Document::new(110.0, 80.0);
    let layer = before.layers[0].id;
    for color in [Color::BLACK, Color::WHITE] {
        let shape = rect(&mut before, Rect::new(-10.0, 18.0, 25.0, 44.0), color);
        before.insert(Some(layer), usize::MAX, shape).unwrap();
    }
    let mut blend = rect(&mut before, Rect::new(70.0, 35.0, 85.0, 50.0), Color::rgb(0.7, 0.4, 0.3));
    blend.blend = BlendMode::Multiply;
    let id = before.insert(Some(layer), usize::MAX, blend).unwrap();
    let mut after = before.clone();
    after.node_mut(id).unwrap().blend = BlendMode::Normal;

    let opts = RenderOptions { trim: true, ..Default::default() };
    let mut r = Renderer::new();
    let first = r.render(&before, W, H, view(), &opts);
    let change = r.changed(&before, &after, &opts);
    let last = Renderer::new().render(&after, W, H, view(), &opts);
    patched(&mut r, &first, &after, change, &last, &opts);
    assert_eq!(change, Changed::Everything);
    assert!(matches!(r.changed(&before, &after, &RenderOptions::default()), Changed::Area(_)));

    // An overprinting fill gets its blend while preparing the proof.
    let mut overprinting = after.clone();
    overprinting.node_mut(id).unwrap().appearance.fill_mut().unwrap().overprint = true;
    let proof = RenderOptions { overprint_preview: true, ..opts };
    let first = r.render(&overprinting, W, H, view(), &proof);
    let change = r.changed(&overprinting, &after, &proof);
    let last = Renderer::new().render(&after, W, H, view(), &proof);
    patched(&mut r, &first, &after, change, &last, &proof);
    assert_eq!(change, Changed::Everything, "the proofed fill changes the clipping mode");
}

#[test]
fn moving_an_object_changes_where_it_was_and_is() {
    let (old, [loose, ..]) = document();
    let mut new = old.clone();
    new.node_mut(loose).unwrap().transform(Affine::translate((7.0, 3.0)), false);
    let a = area(redraw(&old, &new));
    assert!(a.contains(Point::new(6.0, 6.0)) && a.contains(Point::new(31.0, 22.0)), "before and after: {a:?}");
    assert!(a.x1 < 35.0, "not the objects beside it: {a:?}");
}

/// An object that only moved is measured once, and its box counts where it was and where it is. One that changed its
/// shape is measured before and after.
#[test]
fn an_object_that_only_moved_is_measured_once() {
    let mut old = Document::new(110.0, 80.0);
    let l = old.layers[0].id;
    let mut ids = vec![];
    for i in 0..50 {
        let (x, y) = (f64::from(i % 10) * 11.0, f64::from(i / 10) * 16.0);
        let n = rect(&mut old, Rect::new(x, y, x + 7.0, y + 9.0), Color::rgb(0.2, 0.4, 0.8));
        ids.push(old.insert(Some(l), usize::MAX, n).unwrap());
    }
    let measured = |new: &Document| {
        let mut r = Renderer::new();
        (area(r.changed(&old, new, &RenderOptions::default())), r.stats.bounds_looked_up)
    };
    let moved = moved_by(&old, &ids, (3.25, -1.5));
    let boxes = ids.iter().flat_map(|id| [&old, &moved].map(|d| painted_bounds(d, d.node(*id).unwrap()).unwrap()));
    let painted = boxes.reduce(|a, b| a.union(b)).unwrap();
    let (a, looked_up) = measured(&moved);
    assert!(a.inflate(1e-9, 1e-9).contains_rect(painted) && painted.inflate(1e-3, 1e-3).contains_rect(a), "{a:?} instead of {painted:?}");
    assert_eq!(looked_up, ids.len(), "one box for each object that moved");
    let mut wider = old.clone();
    for id in &ids {
        wider.node_mut(*id).unwrap().transform(Affine::scale_non_uniform(1.5, 1.0), false);
    }
    assert_eq!(measured(&wider).1, 2 * ids.len(), "two boxes for each object that changed its shape");
}

/// Anchors that a move took less than a millionth of a point farther than the others count as the same move, and the area
/// holds the object as it is.
#[test]
fn a_moved_object_has_room_for_anchors_that_went_a_little_farther() {
    let mut old = Document::new(110.0, 80.0);
    let l = old.layers[0].id;
    let look = Appearance::basic(Paint::solid(Color::rgb(0.2, 0.4, 0.8)), Paint::None, 0.0);
    let n = Node::path(old.alloc_id(), shapes::rectangle(Rect::new(20.0, 30.0, 50.0, 45.0)), look);
    let id = old.insert(Some(l), 0, n).unwrap();
    let mut new = moved_by(&old, &[id], (7.0, 3.0));
    let NodeKind::Path { path, .. } = &mut new.node_mut(id).unwrap().kind else { panic!("a path") };
    let anchors = &mut path.subpaths[0].anchors;
    let right: Vec<usize> = (0..anchors.len()).filter(|i| anchors[*i].p.x > 50.0).collect();
    assert_eq!(right, [1, 2], "the anchors of the right edge");
    for i in right {
        anchors[i].translate(Vec2::new(9e-7, 0.0));
    }
    let mut r = Renderer::new();
    let a = area(r.changed(&old, &new, &RenderOptions::default()));
    assert_eq!(r.stats.bounds_looked_up, 1, "measured once, as an object that moved");
    let painted = painted_bounds(&new, new.node(id).unwrap()).unwrap();
    assert!(painted.x1 > 57.0 && a.contains_rect(painted), "{a:?} without all of {painted:?}");
}

/// Two paths that do not quite meet can overlap after a move that takes one of them less than a millionth of a point
/// farther. A clip group that shows only what is in both of them is measured after the move too.
#[test]
fn a_move_that_opens_an_overlap_clip_redraws_its_new_bounds() {
    let mut old = Document::new(110.0, 80.0);
    let layer = old.layers[0].id;
    let unpainted = Appearance::basic(Paint::None, Paint::None, 0.0);
    let left = Node::path(old.alloc_id(), shapes::rectangle(Rect::new(20.0, 30.0, 40.0, 50.0)), unpainted.clone());
    let right = Node::path(old.alloc_id(), shapes::rectangle(Rect::new(40.0 + 4e-7, 30.0, 60.0, 50.0)), unpainted);
    let right_id = right.id;
    let mut mask = Node::group(old.alloc_id(), vec![Arc::new(left), Arc::new(right)]);
    mask.set_clipping_path(true);
    mask.extras_mut().clip_intersect = true;
    let art = Node::path(
        old.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 20.0, 70.0, 60.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let group = Node::new(old.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
    let id = old.insert(Some(layer), 0, group).unwrap();
    let mut new = moved_by(&old, &[id], (-7.0, 3.0));
    let NodeKind::Path { path, .. } = &mut new.node_mut(right_id).unwrap().kind else { panic!("a path") };
    for anchor in &mut path.subpaths[0].anchors {
        anchor.translate(Vec2::new(-9e-7, 0.0));
    }
    let painted = |d: &Document| painted_bounds(d, d.node(id).unwrap());
    assert_eq!(painted(&old), None, "the paths lie apart before the move");
    let opened = painted(&new).expect("the paths overlap after the move");
    assert!(opened.width() > 0.0 && opened.width() < 1e-6, "{opened:?}");
    assert!(area(redraw(&old, &new)).contains_rect(opened), "{opened:?} is drawn again");
    let mut r = Renderer::new();
    assert!(area(r.changed(&old, &new, &RenderOptions::default())).contains_rect(opened));
    assert_eq!(r.stats.bounds_looked_up, 2, "the clip group is measured at both places");
}

/// A clip group with one clipping path reaches as far as that path, so a moved one is measured once.
#[test]
fn a_moved_clip_group_with_one_clipping_path_is_measured_once() {
    let mut old = Document::new(110.0, 80.0);
    let layer = old.layers[0].id;
    let boxes = [Rect::new(20.0, 30.0, 40.0, 50.0), Rect::new(10.0, 20.0, 70.0, 60.0)];
    let members = boxes.map(|b| Arc::new(rect(&mut old, b, Color::rgb(0.2, 0.4, 0.8))));
    let group = Node::new(old.alloc_id(), NodeKind::Group { children: members.into(), clip: true });
    let id = old.insert(Some(layer), 0, group).unwrap();
    let new = moved_by(&old, &[id], (-7.0, 3.0));
    let mut r = Renderer::new();
    let a = area(r.changed(&old, &new, &RenderOptions::default())).inflate(1e-9, 1e-9);
    assert_eq!(r.stats.bounds_looked_up, 1, "the clip group is measured before the move");
    for d in [&old, &new] {
        assert!(a.contains_rect(painted_bounds(d, d.node(id).unwrap()).unwrap()), "{a:?}");
    }
    redraw(&old, &new);
}

/// A corner right at the miter limit has its miter in one place and is beveled in another, as its coordinates round. A
/// move between two such places changes the miter that only one of them has.
#[test]
fn a_move_that_bevels_a_corner_at_the_miter_limit_changes_its_miter() {
    let mut here = Document::new(110.0, 80.0);
    let l = here.layers[0].id;
    // The miter of a corner of 60 degrees is twice as long as the stroke is wide.
    let corners = [Point::new(20.0, 60.0), Point::new(40.0, 60.0 - 20.0 * 3f64.sqrt()), Point::new(60.0, 60.0)];
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let st = look.stroke_mut().unwrap();
    (st.join, st.miter_limit) = (vectorcraft_doc::LineJoin::Miter, 2.0);
    let n = Node::path(here.alloc_id(), PathData::single(SubPath::polyline(&corners, true)), look);
    let id = here.insert(Some(l), 0, n).unwrap();
    let painted = |d: &Document| painted_bounds(d, d.node(id).unwrap()).unwrap();
    let mut beveled = 0;
    for k in 1..24 {
        let there = moved_by(&here, &[id], (0.37 * f64::from(k), 0.11 * f64::from(k)));
        beveled += usize::from(painted(&there).width() < painted(&here).width() - 1.0);
        for (old, new) in [(&here, &there), (&there, &here)] {
            let a = area(Renderer::new().changed(old, new, &RenderOptions::default())).inflate(1e-9, 1e-9);
            assert!(a.contains_rect(painted(old)) && a.contains_rect(painted(new)), "move {k}: {a:?}");
        }
    }
    assert!(beveled > 0, "some of the places bevel a corner that has its miter in the first one");
}

/// A turn that is barely a corner can be none in another place, as its coordinates round, so an object with such a turn is
/// measured before and after a move. One that runs straight on or has a clear corner is measured once.
#[test]
fn a_moved_object_with_a_turn_that_is_barely_a_corner_is_measured_at_both_places() {
    let barely = craft_geom::bez::CORNER_COS.acos();
    for (what, turn, boxes) in [("straight on", 0.0, 1), ("barely a corner", barely, 2), ("a clear corner", 2.0 * barely, 1)] {
        let mut old = Document::new(110.0, 80.0);
        let l = old.layers[0].id;
        let line = [Point::new(10.0, 40.0), Point::new(50.0, 40.0), Point::new(50.0 + 40.0 * turn.cos(), 40.0 + 40.0 * turn.sin())];
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        let n = Node::path(old.alloc_id(), PathData::single(SubPath::polyline(&line, false)), look);
        let id = old.insert(Some(l), 0, n).unwrap();
        let new = moved_by(&old, &[id], (3.25, -1.5));
        let mut r = Renderer::new();
        let a = area(r.changed(&old, &new, &RenderOptions::default())).inflate(1e-9, 1e-9);
        assert_eq!(r.stats.bounds_looked_up, boxes, "{what}");
        for d in [&old, &new] {
            assert!(a.contains_rect(painted_bounds(d, d.node(id).unwrap()).unwrap()), "{what}: {a:?}");
        }
    }
}

/// A stationary interior tangent can change the stroke's reach after a tiny perturbation during a move.
#[test]
fn a_moved_stroke_with_an_unstable_interior_tangent_is_measured_at_both_places() {
    for (handles, boxes) in [([49.0, 34.0], 2), ([46.0, 53.0], 1)] {
        let mut old = Document::new(110.0, 80.0);
        let layer = old.layers[0].id;
        let mut path = SubPath::polyline(&[Point::new(40.0, 40.0), Point::new(59.0, 40.0)], false);
        path.anchors[0].h_out = Point::new(handles[0], 40.0);
        path.anchors[1].h_in = Point::new(handles[1], 40.0);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
        look.stroke_mut().unwrap().cap = vectorcraft_doc::LineCap::Butt;
        let node = Node::path(old.alloc_id(), PathData::single(path), look);
        let id = old.insert(Some(layer), 0, node).unwrap();
        let mut new = moved_by(&old, &[id], (3.25, -1.5));
        let NodeKind::Path { path, .. } = &mut new.node_mut(id).unwrap().kind else { panic!("a path") };
        path.subpaths[0].anchors[1].h_in.y += 1e-11;

        let mut r = Renderer::new();
        let a = area(r.changed(&old, &new, &RenderOptions::default())).inflate(1e-9, 1e-9);
        assert_eq!(r.stats.bounds_looked_up, boxes, "handles {handles:?}");
        for d in [&old, &new] {
            let painted = painted_bounds(d, d.node(id).unwrap()).unwrap();
            assert!(a.contains_rect(painted), "handles {handles:?}: {a:?} without all of {painted:?}");
        }
    }
}

/// Objects that paint past their paths are drawn again as far as they paint where they were and where they are, also
/// with a stroke that the view draws wider than its weight.
#[test]
fn a_moved_object_is_drawn_again_as_far_as_it_paints() {
    use vectorcraft_brush::{ArtBrush, ArtScale, Brush, BrushKind, Colorization};

    let mut base = Document::new(110.0, 80.0);
    base.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let bar =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let kind = BrushKind::Art(ArtBrush { art: bar, scale: ArtScale::Stretch, colorization: Colorization::None, ..Default::default() });
    vectorcraft_brush::store(&mut base, &[Brush { name: "Bar".into(), kind }]);
    let l = base.layers[0].id;
    let below = rect(&mut base, Rect::new(0.0, 30.0, 110.0, 50.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    base.insert(Some(l), 0, below).unwrap();
    // A corner that points right. Its miter is twenty times as long as the stroke is wide.
    let corner = PathData::single(SubPath::polyline(&[Point::new(10.0, 38.0), Point::new(50.0, 40.0), Point::new(10.0, 42.0)], false));
    // The same corner 1 pt lower. In the place of `corner`, one pixel that a thin stroke barely touches is covered one
    // level more when the part is drawn from its own corner, which is two levels of the color mixed with the cyan below.
    let thin_corner = PathData::single(SubPath::polyline(&[Point::new(10.0, 39.0), Point::new(50.0, 41.0), Point::new(10.0, 43.0)], false));
    let wider_corner = PathData::single(SubPath::polyline(&[Point::new(10.0, 40.0), Point::new(50.0, 40.0), Point::new(15.0, 55.0)], false));
    let stroked = |width: f64| {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
        long_miters(look.stroke_mut().unwrap());
        look
    };
    let mut brushed = stroked(1.0);
    brushed.stroke_mut().unwrap().brush = Some("Bar".into());
    let mut overprinting = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), Paint::None, 0.0);
    overprinting.fill_mut().unwrap().overprint = true;
    let art = Node::path(base.alloc_id(), corner.clone(), stroked(2.0));
    base.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Corner".into(), art: Arc::new(art) });
    let screen = RenderOptions::default();
    let print = RenderOptions { overprint_preview: true, ..Default::default() };
    let instance = NodeKind::SymbolInstance { symbol: "Corner".into(), xf: Affine::IDENTITY };
    let cases = [
        ("a thin stroke", Node::path(base.alloc_id(), thin_corner, stroked(0.2)), &screen),
        ("a thick stroke", Node::path(base.alloc_id(), corner, stroked(2.0)), &screen),
        ("a brush", Node::path(base.alloc_id(), wider_corner, brushed), &screen),
        ("a symbol instance", Node::new(base.alloc_id(), instance), &screen),
        ("an overprinting fill", Node::path(base.alloc_id(), shapes::rectangle(Rect::new(20.0, 42.0, 48.0, 56.0)), overprinting), &print),
    ];
    for (what, n, opts) in cases {
        let mut old = base.clone();
        let id = old.insert(Some(l), usize::MAX, n).unwrap();
        let new = moved_by(&old, &[id], (-6.0, 7.0));
        let after = Renderer::new().render(&new, W, H, view(), opts);
        let mut r = Renderer::new();
        let before = r.render(&old, W, H, view(), opts);
        assert!(before.pixels != after.pixels, "{what}: the move shows");
        let change = r.changed_at(&old, &new, opts, 1.0 / 1.37);
        let a = area(change);
        assert!(a.x1 > 45.0 && a.y1 > 49.0, "{what}: where it was and where it is, {a:?}");
        patched(&mut r, &before, &new, change, &after, opts);
    }
}

/// The point a tall Art brush runs to at a sharp corner is drawn whole, in a small view of it too,
/// on the path itself, under an opacity mask and in a symbol, and moving any of them redraws it.
#[test]
fn moving_a_brushed_corner_changes_as_far_as_its_point_reaches() {
    use vectorcraft_brush::{ArtBrush, ArtScale, Brush, BrushKind, Colorization};

    let mut base = Document::new(110.0, 80.0);
    let bar =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let kind = BrushKind::Art(ArtBrush { art: bar, scale: ArtScale::Stretch, colorization: Colorization::None, ..Default::default() });
    vectorcraft_brush::store(&mut base, &[Brush { name: "Bar".into(), kind }]);
    // A 1 pt stroke that turns by 155° at (50, 40): the bar's edges, 10 pt from the path, meet
    // 46 pt from the corner, and `inside` is 40 pt along the way there.
    let (sin, cos) = 155f64.to_radians().sin_cos();
    let pts = [Point::new(10.0, 40.0), Point::new(50.0, 40.0), Point::new(50.0 + 40.0 * cos, 40.0 + 40.0 * sin)];
    let inside = Point::new(50.0, 40.0) + Vec2::new(1.0 - cos, -sin).normalize() * 40.0;
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = Some("Bar".into());
    let path = Node::path(base.alloc_id(), PathData::single(SubPath::polyline(&pts, false)), ap);
    let white = Node::path(
        base.alloc_id(),
        shapes::rectangle(Rect::new(-200.0, -200.0, 300.0, 300.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    for name in ["plain", "masked", "symbol"] {
        let mut old = base.clone();
        let mut n = path.clone();
        match name {
            "masked" => n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(white.clone(), true))),
            "symbol" => {
                old.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Corner".into(), art: Arc::new(n) });
                n = Node::new(old.alloc_id(), NodeKind::SymbolInstance { symbol: "Corner".into(), xf: Affine::IDENTITY });
            }
            _ => {}
        }
        let l = old.layers[0].id;
        let id = old.insert(Some(l), 0, n).unwrap();
        for (what, d, at) in [("whole", W, view()), ("a small view", 4, Affine::translate(Point::new(2.0, 2.0) - inside))] {
            let img = Renderer::new().render(&old, d, d, at, &RenderOptions { background: Some([255; 4]), ..Default::default() });
            let p = at * inside;
            let p = img.pixel(p.x as u32, p.y as u32);
            assert!(p[0] < 100, "{name}, {what}: the point is drawn: {p:?}");
        }
        let mut new = old.clone();
        new.node_mut(id).unwrap().transform(Affine::translate((-6.0, 7.0)), false);
        let a = area(redraw(&old, &new));
        assert!(a.contains(inside) && a.contains(inside + Vec2::new(-6.0, 7.0)), "{name}: before and after: {a:?}");
        redraw(&new, &old);
    }
}

#[test]
fn hiding_a_pathfinder_effect_changes_where_its_result_covered_the_art_a_clip_hides() {
    // A group whose Add effect unites a clip group: the clipping path covers x 10 to 40 and the art
    // it clips x 10 to 100. Add takes every member, the hidden art included, so its result covers
    // x 10 to 100; without it only the clipped art shows.
    let mut old = Document::new(110.0, 80.0);
    let l = old.layers[0].id;
    let mut clip = Node::path(old.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 70.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let art = rect(&mut old, Rect::new(10.0, 10.0, 100.0, 70.0), Color::rgb(0.0, 0.6, 0.0));
    let clipped = Node::new(old.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    let mut united = Node::group(old.alloc_id(), vec![Arc::new(clipped)]);
    united.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    let id = old.insert(Some(l), 0, united).unwrap();
    let mut new = old.clone();
    new.node_mut(id).unwrap().appearance.effects[0].visible = false;
    let a = area(redraw(&old, &new));
    assert!(a.x1 >= 100.0, "where the result covered the hidden art: {a:?}");
}

#[test]
fn shortening_the_art_a_clip_hides_redraws_the_whole_pathfinder_result() {
    // Add takes the art the clip hides, so shortening it changes the result past the clip.
    let mut old = Document::new(110.0, 80.0);
    let l = old.layers[0].id;
    let mut clip = Node::path(old.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 70.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let art = rect(&mut old, Rect::new(10.0, 10.0, 100.0, 70.0), Color::rgb(0.0, 0.6, 0.0));
    let member = art.id;
    let clipped = Node::new(old.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    let mut united = Node::group(old.alloc_id(), vec![Arc::new(clipped)]);
    united.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    old.insert(Some(l), 0, united).unwrap();
    let mut new = old.clone();
    if let NodeKind::Path { path, .. } = &mut new.node_mut(member).unwrap().kind {
        *path = shapes::rectangle(Rect::new(10.0, 10.0, 70.0, 70.0));
    }
    let a = area(redraw(&old, &new));
    assert!(a.x1 >= 100.0, "where the result covered the hidden art: {a:?}");
}

#[test]
fn recolouring_a_member_of_a_translucent_group_changes_only_the_member() {
    let (old, [_, member, ..]) = document();
    let mut new = old.clone();
    new.node_mut(member).unwrap().appearance.fill_mut().unwrap().paint = Paint::solid(Color::rgb(1.0, 0.5, 0.0));
    let a = area(redraw(&old, &new));
    assert!(a.x0 > 35.0, "not the group's other member: {a:?}");
}

#[test]
fn moving_clipped_art_changes_its_whole_clip_group() {
    let (old, [_, _, clipped, ..]) = document();
    let mut new = old.clone();
    new.node_mut(clipped).unwrap().transform(Affine::translate((0.0, 4.0)), false);
    redraw(&old, &new);
}

#[test]
fn moving_a_shadowed_object_changes_where_its_shadow_falls() {
    let (old, [.., shadowed, _]) = document();
    let mut new = old.clone();
    new.node_mut(shadowed).unwrap().transform(Affine::translate((-5.0, 5.0)), false);
    let a = area(redraw(&old, &new));
    assert!(a.x1 > 86.0 && a.y1 > 70.0, "the shadow, before and after: {a:?}");
}

#[test]
fn moving_a_radial_repeat_redraws_the_effects_on_its_rotated_copies() {
    for effected in [false, true] {
        let mut old = Document::new(110.0, 80.0);
        let source_id = old.alloc_id();
        let mut source = Node::path(
            source_id,
            shapes::rectangle(Rect::new(47.0, 25.0, 49.0, 45.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        if effected {
            source.appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"scaleH": 400, "scaleV": 100, "reference": 4}),
                visible: true,
            });
        }
        let repeat = vectorcraft_doc::RepeatSpec::radial(vec![Arc::new(source)], 4, Some(12.0));
        let id = old.alloc_id();
        old.insert(Some(old.layers[0].id), 0, Node::new(id, vectorcraft_doc::NodeKind::Repeat(repeat))).unwrap();
        let mut moved = old.clone();
        moved.node_mut(id).unwrap().transform(Affine::translate((3.0, 4.0)), false);
        // A partial redraw must reproduce the whole frame, both on the move and on Undo.
        area(redraw(&old, &moved));
        area(redraw(&moved, &old));
    }
}

#[test]
fn moving_a_slanted_mirror_repeat_redraws_the_effects_on_its_reflected_copy() {
    for effected in [false, true] {
        let mut old = Document::new(110.0, 80.0);
        let source_id = old.alloc_id();
        let mut source = Node::path(
            source_id,
            shapes::rectangle(Rect::new(47.0, 25.0, 49.0, 45.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        if effected {
            source.appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"scaleH": 400, "scaleV": 100, "reference": 4}),
                visible: true,
            });
        }
        let repeat = vectorcraft_doc::RepeatSpec::mirror(vec![Arc::new(source)], 45.0, 6.0);
        let id = old.alloc_id();
        old.insert(Some(old.layers[0].id), 0, Node::new(id, vectorcraft_doc::NodeKind::Repeat(repeat))).unwrap();
        let mut moved = old.clone();
        moved.node_mut(id).unwrap().transform(Affine::translate((3.0, 4.0)), false);
        // A partial redraw must reproduce the whole frame, both on the move and on Undo.
        area(redraw(&old, &moved));
        area(redraw(&moved, &old));
    }
}

#[test]
fn moving_a_shadowed_radial_or_mirror_repeat_redraws_the_effects_on_its_copies() {
    for radial in [true, false] {
        let mut old = Document::new(110.0, 80.0);
        let source_id = old.alloc_id();
        let mut source = Node::path(
            source_id,
            shapes::rectangle(Rect::new(47.0, 25.0, 49.0, 45.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        source.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"scaleH": 400, "scaleV": 100, "reference": 4}),
            visible: true,
        });
        let repeat = if radial {
            vectorcraft_doc::RepeatSpec::radial(vec![Arc::new(source)], 4, Some(12.0))
        } else {
            vectorcraft_doc::RepeatSpec::mirror(vec![Arc::new(source)], 45.0, 6.0)
        };
        let id = old.alloc_id();
        let mut node = Node::new(id, vectorcraft_doc::NodeKind::Repeat(repeat));
        // The repeat's own effect sends its bounds through the object-effects branch.
        node.appearance.effects.push(shadow());
        old.insert(Some(old.layers[0].id), 0, node).unwrap();
        let mut moved = old.clone();
        moved.node_mut(id).unwrap().transform(Affine::translate((3.0, 4.0)), false);
        // A partial redraw must reproduce the whole frame, both on the move and on Undo.
        area(redraw(&old, &moved));
        area(redraw(&moved, &old));
    }
}

#[test]
fn adding_removing_and_restacking_change_those_objects() {
    let (old, [loose, _, _, _, other]) = document();
    let mut added = old.clone();
    let n = rect(&mut added, Rect::new(70.0, 5.0, 90.0, 15.0), Color::BLACK);
    let l = added.layers[0].id;
    added.insert(Some(l), 5, n).unwrap();
    redraw(&old, &added);
    let mut removed = old.clone();
    removed.remove(loose).unwrap();
    redraw(&old, &removed);
    let mut restacked = old.clone();
    let n = restacked.remove(other).unwrap();
    restacked.insert(Some(l), 0, (*n).clone()).unwrap();
    redraw(&old, &restacked);
}

/// A blur too wide for a raster of all of it is cropped to the frame. A part of the frame drawn
/// again during a drag draws it from that raster, with no preview at the drag's lower resolution.
/// The part is checked exactly against the whole drawn from the part's corner by a renderer that
/// also drew the frame, still and during a drag. Against the frame it is checked to within one
/// level where the art over the blur changes, which the part's coordinates can round differently,
/// and exactly elsewhere: the raster is copied on whole pixels.
#[test]
fn a_part_of_a_frame_draws_a_cropped_blur_from_the_frames_raster() {
    let (mut d, _) = document();
    let over_blur = d.clone();
    let mut back = rect(&mut d, Rect::new(0.0, 0.0, 110.0, 80.0), Color::rgb(0.1, 0.3, 0.9));
    back.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 500.0}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, back).unwrap();
    let view = Affine::scale(2.0) * Affine::translate((-20.0, -15.0));
    let still = RenderOptions::default();
    let edges = Renderer::new().render(&over_blur, W, H, view, &still);
    let mut r = Renderer::new();
    let whole = r.render(&d, W, H, view, &still);
    let [x0, y0, x1, y1] = [40, 30, 100, 80];
    let dragging = RenderOptions { interacting: true, dragging: true, ..Default::default() };
    let from_corner = Affine::translate((-f64::from(x0), -f64::from(y0))) * view;
    let part = r.render(&d, x1 - x0, y1 - y0, from_corner, &dragging);
    assert_eq!(r.stats.previewed, 0, "drawn from the frame's raster");
    let n = ((x1 - x0) * 4) as usize;
    for (opts, how) in [(&still, "still"), (&dragging, "during a drag")] {
        let mut same = Renderer::new();
        same.render(&d, W, H, view, &still);
        let cornered = same.render(&d, W - x0, H - y0, from_corner, opts);
        assert_eq!(same.stats.previewed, 0, "the whole from the part's corner, {how}, is drawn from the frame's raster");
        for y in 0..y1 - y0 {
            let (from, expected) = (y as usize * n, (y * (W - x0) * 4) as usize);
            assert!(
                part.pixels[from..from + n] == cornered.pixels[expected..expected + n],
                "row {y} differs from the whole drawn from the part's corner, {how}"
            );
        }
    }
    for y in 0..y1 - y0 {
        let from = y as usize * n;
        assert_drawn_alike(&part.pixels[from..from + n], &whole, &edges, [x0, y0 + y], "drawn from the frame's raster");
    }
}

/// Type on a path whose path a script reshapes: its letters stand above the path and run past
/// where it ends, and they change where they were and where they are, outside the path's box.
#[test]
fn reshaping_the_path_of_type_on_a_path_changes_where_its_letters_were_and_are() {
    let mut old = Document::new(110.0, 80.0);
    let l = old.layers[0].id;
    let on = |y: f64| {
        let mut t = vectorcraft_doc::text::TextObject::point(
            Point::ZERO,
            "Text along a path",
            vectorcraft_doc::text::CharStyle { size: 14.0, ..Default::default() },
        );
        let line = kurbo::Line::new((10.0, 60.0), (90.0, y)).to_path(0.1);
        t.kind = vectorcraft_doc::TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
        t.xf = Affine::IDENTITY;
        // The engine lays out type that changed ([`vectorcraft_doc::TextObject::cached_bounds`]).
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
        t
    };
    let text = old.insert(Some(l), 0, Node::new(NodeId(0), NodeKind::Text(Box::new(on(55.0))))).unwrap();
    let mut new = old.clone();
    if let Some(NodeKind::Text(t)) = new.node_mut(text).map(|n| &mut n.kind) {
        **t = on(25.0);
    }
    redraw(&old, &new);
}

/// Stroked type with sharp corners: the miter spikes of its characters' strokes reach past half
/// the weight, and change where they were and where they are.
#[test]
fn moving_type_with_mitred_strokes_changes_where_its_spikes_reach() {
    let mut old = Document::new(110.0, 80.0);
    let l = old.layers[0].id;
    let style = vectorcraft_doc::text::CharStyle {
        size: 30.0,
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 10.0,
        stroke_join: vectorcraft_doc::LineJoin::Miter,
        stroke_miter_limit: 10.0,
        ..Default::default()
    };
    let mut t = vectorcraft_doc::text::TextObject::point(Point::new(10.0, 50.0), "VAWV", style);
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    let text = old.insert(Some(l), 0, Node::new(NodeId(0), NodeKind::Text(Box::new(t)))).unwrap();
    let mut new = old.clone();
    new.node_mut(text).unwrap().transform(Affine::translate((9.0, 7.0)), false);
    redraw(&old, &new);
}

#[test]
fn an_unchanged_document_changes_nothing_and_a_new_symbol_everything() {
    let (old, _) = document();
    assert_eq!(redraw(&old, &old.clone()), Changed::Nothing);
    let mut new = old.clone();
    let art = Arc::new(rect(&mut new, Rect::new(0.0, 0.0, 5.0, 5.0), Color::BLACK));
    new.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art });
    assert_eq!(redraw(&old, &new), Changed::Everything);
}

/// The instances of a symbol share the art prepared for Separations Preview, which depends on whether one of them is
/// isolated: isolating one, or releasing it, changes the others too.
#[test]
fn isolating_an_instance_of_an_overprinting_symbol_changes_all_in_separations_preview() {
    let mut old = Document::new(110.0, 80.0);
    old.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let mut art = rect(&mut old, Rect::new(0.0, 0.0, 20.0, 20.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
    art.appearance.fill_mut().unwrap().overprint = true;
    old.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
    let l = old.layers[0].id;
    let mut ids = vec![];
    for (i, x) in [10.0, 60.0].into_iter().enumerate() {
        let id = old.alloc_id();
        let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((x, 10.0)) });
        n.blend = vectorcraft_color::BlendMode::Multiply;
        ids.push(old.insert(Some(l), i, n).unwrap());
    }
    let mut new = old.clone();
    new.node_mut(ids[0]).unwrap().isolate = true;
    let proof = crate::proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let separations = RenderOptions { proof: Some(proof), ..Default::default() };
    let changed = |old: &Document, new: &Document, opts: &RenderOptions| Renderer::new().changed(old, new, opts);
    assert_eq!(changed(&old, &new, &separations), Changed::Everything, "isolated");
    assert_eq!(changed(&new, &old, &separations), Changed::Everything, "released");
    assert!(matches!(changed(&old, &new, &RenderOptions::default()), Changed::Area(_)), "without the preview");
    let mut moved = old.clone();
    moved.node_mut(ids[0]).unwrap().transform(Affine::translate((5.0, 0.0)), false);
    assert!(matches!(changed(&old, &moved, &separations), Changed::Area(_)), "moved");
}

/// A group in Multiply of plain overprinting paths is drawn on its own first in Overprint Preview. A shadow on one path
/// ends that, and the other path blends otherwise too.
#[test]
fn a_shadow_in_a_multiply_group_of_overprints_changes_the_whole_group_in_overprint_preview() {
    let mut old = Document::new(110.0, 80.0);
    old.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let paths = [10.0, 80.0].map(|x| {
        let mut n = rect(&mut old, Rect::new(x, 10.0, x + 15.0, 25.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
        n.appearance.fill_mut().unwrap().overprint = true;
        n
    });
    let first = paths[0].id;
    let mut group = Node::group(old.alloc_id(), paths.map(Arc::new).to_vec());
    group.blend = vectorcraft_color::BlendMode::Multiply;
    let l = old.layers[0].id;
    old.insert(Some(l), 0, group).unwrap();
    let mut new = old.clone();
    new.node_mut(first).unwrap().appearance.effects.push(shadow());
    let opts = RenderOptions { overprint_preview: true, ..Default::default() };
    for (what, from, to) in [("added", &old, &new), ("removed", &new, &old)] {
        let Changed::Area(area) = Renderer::new().changed(from, to, &opts) else { panic!("{what}: an area") };
        assert!(area.x0 <= 10.0 && area.x1 >= 95.0, "{what}: both paths, {area:?}");
        let Changed::Area(area) = Renderer::new().changed(from, to, &RenderOptions::default()) else { panic!("{what}: an area") };
        assert!(area.x1 < 60.0, "{what}, without the preview: {area:?}");
    }
}

/// While a pattern is edited its art also draws in the copies round it: an edit of it changes
/// everything.
#[test]
fn an_edit_while_a_pattern_is_edited_changes_everything() {
    let (mut old, [loose, ..]) = document();
    let l = old.layers[0].id;
    old.pattern_edit = Some(vectorcraft_doc::PatternEdit { pattern: "Tile".into(), layer: l, original: None });
    let mut new = old.clone();
    new.node_mut(loose).unwrap().transform(Affine::translate((7.0, 3.0)), false);
    assert_eq!(changed(&old, &new), Changed::Everything);
}

/// Type stretched more on one axis than its area grows: its characters' strokes stretch with it.
#[test]
fn moving_stretched_type_changes_where_its_stretched_strokes_reach() {
    let mut old = Document::new(110.0, 80.0);
    let l = old.layers[0].id;
    let style = vectorcraft_doc::text::CharStyle {
        size: 4.0,
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 1.0,
        stroke_join: vectorcraft_doc::LineJoin::Miter,
        stroke_miter_limit: 10.0,
        ..Default::default()
    };
    let mut t = vectorcraft_doc::text::TextObject::point(Point::ZERO, "VAWV", style);
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    // Its area stays, so its scale factor is 1, while it grows ten times as wide.
    t.xf = Affine::translate((10.0, 40.0)) * Affine::scale_non_uniform(10.0, 0.1);
    let text = old.insert(Some(l), 0, Node::new(NodeId(0), NodeKind::Text(Box::new(t)))).unwrap();
    let mut new = old.clone();
    new.node_mut(text).unwrap().transform(Affine::translate((9.0, 7.0)), false);
    area(redraw(&old, &new));
}

/// `n` anchors round an ellipse at (55, 40) with radii `rx` and `ry` and a ripple, every third a
/// corner and the others smooth with handles along the ellipse.
fn wavy(n: usize, rx: f64, ry: f64) -> SubPath {
    let anchors = (0..n)
        .map(|i| {
            let t = i as f64 / n as f64 * std::f64::consts::TAU;
            let k = 1.0 + 0.06 * (t * 12.0).sin();
            let p = Point::new(55.0 + rx * k * t.cos(), 40.0 + ry * k * t.sin());
            if i % 3 == 0 {
                return Anchor::corner(p);
            }
            let along = Vec2::new(-rx * t.sin(), ry * t.cos()) * (0.4 / n as f64);
            Anchor { h_in: p - along, h_out: p + along, ..Anchor::corner(p) }
        })
        .collect();
    SubPath::new(anchors, true)
}

/// The seven-pointed star {7/3} round (55, 40), each edge split by 39 anchors on it: its edges
/// cross, so parts of it are covered more than once.
fn star() -> SubPath {
    let tip = |i: usize| {
        let t = (i * 3 % 7) as f64 / 7.0 * std::f64::consts::TAU;
        Point::new(55.0 + 45.0 * t.sin(), 40.0 - 35.0 * t.cos())
    };
    let anchors = (0..7).flat_map(|i| (0..40).map(move |j| Anchor::corner(tip(i).lerp(tip(i + 1), j as f64 / 40.0)))).collect();
    SubPath::new(anchors, true)
}

/// A document with path `sub` filled with `rule`, stroked `stroke` points wide when that is more
/// than 0, and its id.
fn long_path(sub: SubPath, rule: FillRule, stroke: f64) -> (Document, NodeId) {
    let mut d = Document::new(110.0, 80.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = if stroke > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
    let mut n = Node::path(id, PathData::single(sub), Appearance::basic(Paint::solid(Color::rgb(0.1, 0.5, 0.8)), line, stroke));
    if let NodeKind::Path { rule: r, .. } = &mut n.kind {
        *r = rule;
    }
    let id = d.insert(Some(l), 0, n).unwrap();
    (d, id)
}

/// `d` with anchor `i` of the first subpath of path `id` and its handles moved by `by`.
pub(super) fn move_anchor(d: &Document, id: NodeId, i: usize, by: Vec2) -> Document {
    let mut d = d.clone();
    if let Some(NodeKind::Path { path, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
        let a = &mut path.subpaths[0].anchors[i];
        (a.p, a.h_in, a.h_out) = (a.p + by, a.h_in + by, a.h_out + by);
    }
    d
}

/// Moving one anchor of a long filled path changes the fill only round the segments at that
/// anchor, with either fill rule, a smooth or a corner anchor, and a closing segment.
#[test]
fn moving_an_anchor_of_a_long_path_changes_only_round_its_segments() {
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let (old, id) = long_path(wavy(2000, 45.0, 32.0), rule, 0.0);
        for i in [0, 700, 1001] {
            let a = area(redraw(&old, &move_anchor(&old, id, i, Vec2::new(4.0, -3.0))));
            assert!(a.width() < 8.0 && a.height() < 8.0, "{rule:?}, anchor {i}: {a:?}");
        }
    }
}

/// A path that was scaled has the axes of its connector ports, which draw nothing: moving one of its
/// anchors also changes only round the segments there.
#[test]
fn moving_an_anchor_of_a_scaled_path_changes_only_round_its_segments() {
    let (mut old, id) = long_path(wavy(2000, 45.0, 32.0), FillRule::NonZero, 0.0);
    old.node_mut(id).unwrap().transform(Affine::scale_non_uniform(0.8, 1.0), false);
    assert!(old.node(id).unwrap().extras().port_frame.is_some());
    let a = area(redraw(&old, &move_anchor(&old, id, 700, Vec2::new(4.0, -3.0))));
    assert!(a.width() < 8.0 && a.height() < 8.0, "{a:?}");
}

/// The fill of an open path closes it with a line from its last anchor to its first: moving an
/// end changes where that line was and is too.
#[test]
fn moving_an_end_of_an_open_filled_path_changes_the_line_that_closes_its_fill() {
    let mut half = wavy(3000, 45.0, 32.0);
    half.anchors.truncate(1500);
    half.closed = false;
    let (old, id) = long_path(half, FillRule::NonZero, 0.0);
    for i in [0, 1499] {
        redraw(&old, &move_anchor(&old, id, i, Vec2::new(0.0, 12.0)));
    }
}

/// Where a path covers its middle twice, the two fill rules draw it differently: an anchor moved
/// across that part changes only round its segments.
#[test]
fn moving_an_anchor_where_a_path_crosses_itself_changes_only_round_its_segments() {
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let (old, id) = long_path(star(), rule, 0.0);
        let a = area(redraw(&old, &move_anchor(&old, id, 20, Vec2::new(-6.0, 5.0))));
        assert!(a.width() < 12.0 && a.height() < 12.0, "{rule:?}: {a:?}");
    }
}

/// A stroke with miter joints changes round the moved anchor's segments and as far as its spikes
/// reach from them, and the open end of a stroke with square caps as far as its cap's corners.
#[test]
fn moving_an_anchor_of_a_stroked_path_changes_as_far_as_its_joints_reach() {
    let (old, id) = long_path(star(), FillRule::NonZero, 1.5);
    let a = area(redraw(&old, &move_anchor(&old, id, 60, Vec2::new(3.0, 4.0))));
    assert!(a.width() < 30.0, "{a:?}");
    let mut open = star();
    open.closed = false;
    let (old, id) = long_path(open, FillRule::NonZero, 3.0);
    let mut sq = old.clone();
    if let Some(AppearanceItem::Stroke(s)) = sq.node_mut(id).unwrap().appearance.items.get_mut(1) {
        s.cap = vectorcraft_doc::LineCap::Square;
    }
    let a = area(redraw(&sq, &move_anchor(&sq, id, 279, Vec2::new(5.0, 2.0))));
    assert!(a.width() < 50.0, "{a:?}");
}

/// A document with a path through `start` and then 1,100 anchors on the line `run`, stroked black
/// by `stroke`, and its id: a path with enough anchors to be measured only round those that moved.
fn path_with_a_run(
    start: &[(f64, f64)],
    run: [(f64, f64); 2],
    closed: bool,
    stroke: impl FnOnce(&mut vectorcraft_doc::StrokeLayer),
) -> (Document, NodeId) {
    let [from, to] = run.map(Point::from);
    let along = (0..1_100).map(|i| from.lerp(to, f64::from(i) / 1_099.0));
    let anchors = start.iter().map(|&p| Point::from(p)).chain(along).map(Anchor::corner).collect();
    let (mut d, id) = long_path(SubPath::new(anchors, closed), FillRule::NonZero, 2.0);
    let look = &mut d.node_mut(id).unwrap().appearance;
    look.fill_mut().unwrap().paint = Paint::None;
    stroke(look.stroke_mut().unwrap());
    (d, id)
}

/// Miter joins with a limit of 100.
fn long_miters(st: &mut vectorcraft_doc::StrokeLayer) {
    (st.join, st.miter_limit) = (vectorcraft_doc::LineJoin::Miter, 100.0);
}

/// A large miter limit that no corner uses adds nothing to what a moved anchor of a long path
/// changes, whether the stroke is drawn at its own weight or widened to half an output pixel.
#[test]
fn moving_an_anchor_with_blunt_corners_changes_no_more_than_its_miters_paint() {
    let top: Vec<_> = (1..9).map(|i| (f64::from(i) * 10.0, 20.0)).collect();
    // Up to the anchor after the next one: the line there follows a slight turn.
    let near = Rect::new(38.0, 18.0, 72.0, 26.0);
    for weight in [2.0, 0.01] {
        let (old, id) = path_with_a_run(&top, [(90.0, 20.0), (90.0, 70.0)], false, |st| {
            long_miters(st);
            st.width = weight;
        });
        // From (50, 20), between anchors at x 40 and 60.
        let new = move_anchor(&old, id, 4, Vec2::new(0.0, 3.0));
        let a = area(Renderer::new().changed_at(&old, &new, &RenderOptions::default(), 1.0));
        assert!(near.contains_rect(a), "{weight} pt wide: {a:?}");
        if weight == 2.0 {
            let a = area(redraw(&old, &new));
            assert!(near.contains_rect(a), "{weight} pt wide: {a:?}");
        }
    }
}

/// The corner beside a moved anchor changes as far as its miter reaches, also when the two are apart
/// by segments without length, and nothing past it does.
#[test]
fn moving_an_anchor_beside_a_sharp_corner_changes_its_whole_miter() {
    for repeats in [1, 4, 100] {
        // The corner at (60, 60) points right, and its miter ends 20 points from it.
        let mut start = vec![(20.0, 75.0), (20.0, 60.0)];
        start.extend(std::iter::repeat_n((60.0, 60.0), repeats));
        let (old, id) = path_with_a_run(&start, [(20.0, 56.0), (20.0, 10.0)], false, long_miters);
        let a = area(redraw(&old, &move_anchor(&old, id, 1, Vec2::new(0.0, 1.0))));
        assert!(a.x1 > 79.5, "{repeats} anchors at the corner: {a:?}");
        if repeats <= 4 {
            assert!(a.x0 > 15.0 && a.x1 < 85.0 && a.y0 > 50.0, "{repeats} anchors at the corner: {a:?}");
        }
    }
}

/// A corner that turns sharp when the anchor beside it moves changes its new miter, and one that
/// turns blunt its old one.
#[test]
fn a_miter_that_comes_or_goes_with_a_moved_anchor_changes() {
    let start = [(20.0, 75.0), (20.0, 60.0), (60.0, 60.0), (20.0, 40.0)];
    let (blunt, id) = path_with_a_run(&start, [(20.0, 38.0), (20.0, 10.0)], false, long_miters);
    let sharp = move_anchor(&blunt, id, 3, Vec2::new(0.0, 16.0));
    for (what, old, new) in [("comes", &blunt, &sharp), ("goes", &sharp, &blunt)] {
        let a = area(redraw(old, new));
        assert!(a.x1 > 79.5 && a.x1 < 85.0, "the miter {what}: {a:?}");
    }
}

/// A line after a turn too slight for a join changes along its whole length, and after a turn with a
/// join only where the join is.
#[test]
fn moving_an_anchor_changes_the_line_after_a_slight_turn() {
    let start = [(10.0, 20.0), (20.0, 20.0), (30.0, 20.0), (100.0, 20.0)];
    for (weight, px, whole_line) in [(1.0, 1.0, true), (4.0, 1.0, false), (4e-4, 1e-5, true)] {
        let (old, id) = path_with_a_run(&start, [(100.0, 25.0), (100.0, 70.0)], false, |st| st.width = weight);
        // The turn at (30, 20) has a sine of 0.37. A quarter pixel of tolerance leaves out the join up
        // to a sine of 0.5 at a weight of 1 and of 0.125 at a weight of 4. At 1e-5 points per pixel the
        // tolerance stays at 1e-4 points, which leaves it out up to 0.5 at a weight of 4e-4.
        let new = move_anchor(&old, id, 1, Vec2::new(0.0, 4.0));
        let a = area(Renderer::new().changed_at(&old, &new, &RenderOptions::default(), px));
        assert_eq!(a.x1 >= 100.0, whole_line, "{weight} pt wide: {a:?}");
        // The view draws the thinnest one wider than the area at its own weight.
        if px == 1.0 {
            redraw(&old, &new);
        }
    }
}

/// The corner of a thin stroke beside a moved anchor changes as far as its miter reaches and no
/// farther, at a curve as between lines.
#[test]
fn moving_an_anchor_beside_a_thin_curves_corner_changes_no_more_than_its_miter() {
    let start = [(20.0, 75.0), (20.0, 60.0), (60.0, 60.0), (20.0, 50.0)];
    // How far right the miter's tip at (60, 60) lies.
    for (curved, tip) in [(true, 61.35), (false, 63.05)] {
        let (mut old, id) = path_with_a_run(&start, [(20.0, 48.0), (20.0, 10.0)], false, |st| {
            long_miters(st);
            st.width = 0.75;
        });
        if curved && let NodeKind::Path { path, .. } = &mut old.node_mut(id).unwrap().kind {
            path.subpaths[0].anchors[2].h_out = Point::new(55.0, 57.0);
        }
        let new = move_anchor(&old, id, 1, Vec2::new(0.0, 1.0));
        let a = area(Renderer::new().changed_at(&old, &new, &RenderOptions::default(), 1.0));
        // The miter limit would let it reach 37.5.
        assert!(a.x1 > tip - 0.1 && a.x1 < tip + 0.1, "curved {curved}: {a:?}");
        redraw(&old, &new);
    }
}

/// Two anchors on one point where a thin stroke's curves meet smoothly are not a corner, as one
/// smooth anchor is not: a moved anchor beside them changes no more than the curves paint.
#[test]
fn moving_an_anchor_beside_a_repeated_smooth_anchor_changes_no_miter() {
    for repeats in [1, 2] {
        let mut start = vec![(20.0, 75.0), (20.0, 60.0)];
        start.extend(std::iter::repeat_n((60.0, 60.0), repeats));
        start.push((20.0, 50.0));
        let (mut old, id) = path_with_a_run(&start, [(20.0, 48.0), (20.0, 10.0)], false, |st| {
            long_miters(st);
            st.width = 0.5;
        });
        if let NodeKind::Path { path, .. } = &mut old.node_mut(id).unwrap().kind {
            let anchors = &mut path.subpaths[0].anchors;
            anchors[2].h_in = Point::new(59.9, 60.0);
            anchors[1 + repeats].h_out = Point::new(60.1, 60.0);
        }
        let new = move_anchor(&old, id, 1, Vec2::new(0.0, 1.0));
        let a = area(Renderer::new().changed_at(&old, &new, &RenderOptions::default(), 1.0));
        // The handle ends at 60.1. The miter limit would let a miter reach 25.
        assert!(a.x1 > 60.0 && a.x1 < 61.0, "{repeats} anchors on the point: {a:?}");
        redraw(&old, &new);
    }
}

/// A curve that runs on from a moved segment changes along its whole length.
#[test]
fn moving_an_anchor_changes_all_of_the_curve_its_segment_runs_on_into() {
    let start = [(10.0, 20.0), (10.0, 40.0), (30.0, 40.0), (90.0, 40.0)];
    let (mut old, id) = path_with_a_run(&start, [(90.0, 38.0), (90.0, 10.0)], false, |st| st.width = 0.75);
    if let NodeKind::Path { path, .. } = &mut old.node_mut(id).unwrap().kind {
        let anchors = &mut path.subpaths[0].anchors;
        anchors[1].h_out = Point::new(15.0, 44.0);
        // Smooth, so that the second curve's lines depend on the first curve.
        (anchors[2].h_in, anchors[2].h_out) = (Point::new(25.0, 40.0), Point::new(45.0, 40.0));
        anchors[3].h_in = Point::new(75.0, 60.0);
    }
    let new = move_anchor(&old, id, 1, Vec2::new(0.0, -4.0));
    let a = area(Renderer::new().changed_at(&old, &new, &RenderOptions::default(), 1.0));
    assert!(a.x1 >= 90.0, "{a:?}");
    redraw(&old, &new);
}

/// All of a stroke thinner than a pixel is outlined another way when its path gets its first curve or
/// loses its last one, when a closed subpath becomes as narrow as the stroke, and, with inner lobes
/// trimmed, when a curve turns tightly. Such an edit changes the whole path, and any other one only
/// what is round the anchors that moved.
#[test]
fn a_moved_anchor_that_outlines_all_of_a_thin_stroke_another_way_changes_the_whole_path() {
    use crate::effects::stroke::with_trim_inner_lobes;
    // The path runs down through this point, away from its curve and its triangle.
    let far = Point::new(100.0, 60.0);
    // Its second segment has the handles `handles`, and its closed triangle is `tall` points tall.
    let shape = |d: &Document, id: NodeId, handles: [(f64, f64); 2], tall: f64| {
        let mut d = d.clone();
        if let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind {
            let [out, back] = handles.map(Point::from);
            (path.subpaths[0].anchors[1].h_out, path.subpaths[0].anchors[2].h_in) = (out, back);
            path.subpaths[1].anchors[2] = Anchor::corner(Point::new(45.0, 50.0 + tall));
        }
        d
    };
    let gentle = [(23.0, 24.0), (27.0, 24.0)];
    // A line has its handles on its ends.
    let line = [(20.0, 20.0), (30.0, 20.0)];
    let start = [(10.0, 20.0), line[0], line[1]];
    for (what, weight, handles, tall, whole, whole_trimmed) in [
        ("the last curve becomes a line", 0.75, line, 8.0, true, true),
        ("the last curve of a wider stroke becomes a line", 2.0, line, 8.0, false, false),
        ("a curve stays a curve", 0.75, [(23.0, 25.0), (27.0, 24.0)], 8.0, false, false),
        ("the triangle becomes flat", 0.75, gentle, 0.5, true, true),
        ("the triangle becomes lower", 0.75, gentle, 6.0, false, false),
        ("a curve turns tightly", 0.75, [(45.0, 24.0), (27.0, 24.0)], 8.0, false, true),
    ] {
        let (mut base, id) = path_with_a_run(&start, [(100.0, 25.0), (100.0, 70.0)], false, |st| st.width = weight);
        if let NodeKind::Path { path, .. } = &mut base.node_mut(id).unwrap().kind {
            let triangle = [(40.0, 50.0), (50.0, 50.0), (45.0, 58.0)].map(|p| Anchor::corner(Point::from(p)));
            path.subpaths.push(SubPath::new(triangle.to_vec(), true));
        }
        let (old, new) = (shape(&base, id, gentle, 8.0), shape(&base, id, handles, tall));
        for (trim, whole) in [(false, whole), (true, whole_trimmed)] {
            with_trim_inner_lobes(trim, || {
                for (from, to) in [(&old, &new), (&new, &old)] {
                    let a = area(Renderer::new().changed_at(from, to, &RenderOptions::default(), 1.0));
                    assert_eq!(a.contains(far), whole, "{what}, trimmed {trim}: {a:?}");
                    redraw(from, to);
                }
            });
        }
    }
}

/// A corner whose handle lies closer to it than a millionth of a point, so that its direction can be
/// read in two ways, gets all the room the miter limit allows, and one with a longer handle no more
/// than its miter.
#[test]
fn moving_an_anchor_beside_a_corner_with_a_tiny_handle_leaves_room_for_any_miter() {
    let start = [(20.0, 75.0), (20.0, 60.0), (60.0, 60.0), (60.0, 40.0)];
    for (handle, room) in [(5e-7, true), (5.0, false)] {
        let (mut old, id) = path_with_a_run(&start, [(60.0, 38.0), (60.0, 10.0)], false, long_miters);
        if let NodeKind::Path { path, .. } = &mut old.node_mut(id).unwrap().kind {
            path.subpaths[0].anchors[2].h_in = Point::new(60.0 - handle, 60.0);
        }
        let new = move_anchor(&old, id, 1, Vec2::new(0.0, 1.0));
        let a = area(Renderer::new().changed_at(&old, &new, &RenderOptions::default(), 1.0));
        // Half the weight times the limit is 100.
        assert_eq!(a.x1 > 159.0, room, "handle {handle}: {a:?}");
        redraw(&old, &new);
    }
}

/// The sharp corner where a closed path starts and ends changes as far as its miter reaches, when it
/// moves itself or an anchor on either side of it does.
#[test]
fn moving_an_anchor_at_the_seam_of_a_closed_path_changes_the_miter_there() {
    // The corner at (60, 60) points right, and its miter ends 20 points from it.
    let start = [(60.0, 60.0), (20.0, 62.0), (10.0, 62.0)];
    let (old, id) = path_with_a_run(&start, [(10.0, 10.0), (20.0, 58.0)], true, long_miters);
    let last = start.len() + 1_100 - 1;
    for i in [0, 1, last] {
        let a = area(redraw(&old, &move_anchor(&old, id, i, Vec2::new(0.0, 1.0))));
        assert!(a.x1 > 79.5 && a.x1 < 90.0, "anchor {i}: {a:?}");
    }
}

/// Many moved anchors change the whole path when they span most of it, and only what is round them
/// when they lie close together, however many of its anchors they are.
#[test]
fn moving_many_anchors_changes_the_whole_path_only_where_they_span_most_of_it() {
    let across = [(10.0, 10.0), (90.0, 70.0)];
    let short = [(90.0, 20.0), (90.0, 30.0)];
    // The first anchor and the last one stay, the first `count` of the run move, and `far` is on the
    // path away from them.
    for (what, start, run, count, far, whole) in [
        ("over most of the path", (6.0, 7.0), across, 950, Point::new(89.0, 69.0), true),
        ("over part of the path", (6.0, 7.0), across, 700, Point::new(89.0, 69.0), false),
        ("close together", (10.0, 20.0), short, 1_099, Point::new(11.0, 20.0), false),
    ] {
        // A second anchor at the start keeps the line from there on out of the segments that move.
        let start = [start, Point::from(start).lerp(Point::from(run[0]), 0.9).into()];
        let (old, id) = path_with_a_run(&start, run, false, |_| {});
        let mut new = old.clone();
        if let NodeKind::Path { path, .. } = &mut new.node_mut(id).unwrap().kind {
            for i in 0..count {
                path.subpaths[0].anchors[start.len() + i].translate(Vec2::new(3.0, 0.0));
            }
        }
        let a = area(redraw(&old, &new));
        assert_eq!(a.contains(far), whole, "{count} anchors {what}: {a:?}");
    }
}

/// A member of a compound path that moves changes only where it was and is, though all its anchors
/// move, while the larger member that stays keeps its place.
#[test]
fn moving_all_anchors_of_a_small_member_changes_only_round_it() {
    let mut old = Document::new(110.0, 80.0);
    let l = old.layers[0].id;
    let (outer, inner) = (old.alloc_id(), old.alloc_id());
    let members = vec![
        Arc::new(Node::path(outer, shapes::rectangle(Rect::new(10.0, 10.0, 100.0, 70.0)), Appearance::default())),
        Arc::new(Node::path(inner, PathData::single(wavy(100, 8.0, 5.0)), Appearance::default())),
    ];
    let mut compound = Node::new(old.alloc_id(), NodeKind::Compound { children: members, rule: FillRule::EvenOdd });
    compound.appearance = Appearance::basic(Paint::solid(Color::rgb(0.8, 0.3, 0.1)), Paint::None, 0.0).into();
    old.insert(Some(l), 0, compound).unwrap();
    let mut new = old.clone();
    if let NodeKind::Path { path, .. } = &mut new.node_mut(inner).unwrap().kind {
        for i in 0..100 {
            path.subpaths[0].anchors[i].translate(Vec2::new(3.0, 0.0));
        }
    }
    let a = area(redraw(&old, &new));
    assert!(a.width() < 25.0 && a.height() < 15.0, "{a:?}");
}

/// An object smaller than a quarter pixel, before or after an anchor of it moves, changes whole: the
/// anchor can decide whether it is drawn at all.
#[test]
fn moving_an_anchor_of_an_object_too_small_to_see_changes_all_of_it() {
    // The corner at (60, 60) points right. Half an output pixel of 1,000 points wide, the stroke has
    // a miter there that ends 5,006 points from it, within the limit.
    let start = [(10.0, 20.0), (20.0, 20.0), (30.0, 20.0), (40.0, 20.0), (20.0, 58.0), (60.0, 60.0), (20.0, 62.0)];
    let (old, id) = path_with_a_run(&start, [(20.0, 64.0), (20.0, 75.0)], false, long_miters);
    let near = move_anchor(&old, id, 1, Vec2::new(0.0, 3.0));
    // Taller than a quarter of 1,000 points.
    let tall = move_anchor(&old, id, 1, Vec2::new(0.0, 400.0));
    let (end, tip) = (Point::new(20.0, 74.0), Point::new(5_000.0, 60.0));
    for (before, after, px, whole) in
        [(&old, &near, 1.0, false), (&old, &near, 1_000.0, true), (&old, &tall, 1_000.0, true), (&tall, &old, 1_000.0, true)]
    {
        let a = area(Renderer::new().changed_at(before, after, &RenderOptions::default(), px));
        for far in [end, tip] {
            assert_eq!(a.contains(far), whole, "{far:?} at {px} points per pixel: {a:?}");
        }
    }
}

/// A stroke aligned inside a closed path reaches its whole weight in from a moved anchor.
#[test]
fn moving_an_anchor_of_a_stroke_aligned_inside_changes_its_whole_weight() {
    let top: Vec<_> = (1..10).map(|i| (f64::from(i) * 10.0, 10.0)).collect();
    let mut start = vec![(10.0, 70.0)];
    start.extend(top);
    let (old, id) = path_with_a_run(&start, [(100.0, 10.0), (100.0, 70.0)], true, |st| {
        (st.join, st.align, st.width) = (vectorcraft_doc::LineJoin::Round, vectorcraft_doc::StrokeAlign::Inside, 12.0);
    });
    // From (50, 10) to (50, 13): the inner edge of the stroke is then at y 25 there.
    let a = area(redraw(&old, &move_anchor(&old, id, 5, Vec2::new(0.0, 3.0))));
    assert!(a.y1 > 24.5 && a.y1 < 30.0, "{a:?}");
}

/// A compound path with a hole changes only round the moved anchor of the member it moved in.
#[test]
fn moving_an_anchor_of_a_compound_path_changes_only_round_its_segments() {
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let mut old = Document::new(110.0, 80.0);
        let l = old.layers[0].id;
        let (outer, inner) = (old.alloc_id(), old.alloc_id());
        let mut hole = wavy(600, 25.0, 15.0);
        if rule == FillRule::NonZero {
            // Wound the other way, so it is a hole by either rule.
            hole.anchors.reverse();
            for a in &mut hole.anchors {
                std::mem::swap(&mut a.h_in, &mut a.h_out);
            }
        }
        let members = vec![
            Arc::new(Node::path(outer, PathData::single(wavy(1500, 45.0, 32.0)), Appearance::default())),
            Arc::new(Node::path(inner, PathData::single(hole), Appearance::default())),
        ];
        let mut compound = Node::new(old.alloc_id(), NodeKind::Compound { children: members, rule });
        compound.appearance = Appearance::basic(Paint::solid(Color::rgb(0.8, 0.3, 0.1)), Paint::None, 0.0).into();
        old.insert(Some(l), 0, compound).unwrap();
        let new = move_anchor(&old, inner, 150, Vec2::new(3.0, 3.0));
        let a = area(redraw(&old, &new));
        assert!(a.width() < 8.0 && a.height() < 8.0, "{rule:?}: {a:?}");
    }
}

/// A gradient fill and a dashed stroke are laid out by the whole path: moving one anchor changes
/// all of it, as does adding an anchor.
#[test]
fn a_path_painted_by_its_whole_shape_changes_whole_when_an_anchor_moves() {
    let (plain, id) = long_path(wavy(400, 45.0, 32.0), FillRule::NonZero, 1.0);
    let mut graded = plain.clone();
    let stops = vec![vectorcraft_color::GradientStop::new(0.0, Color::BLACK), vectorcraft_color::GradientStop::new(1.0, Color::WHITE)];
    graded.node_mut(id).unwrap().appearance.fill_mut().unwrap().paint = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(
        vectorcraft_color::Gradient::new(vectorcraft_color::GradientKind::Linear, stops),
    )));
    let mut dashed = plain.clone();
    if let Some(AppearanceItem::Stroke(s)) = dashed.node_mut(id).unwrap().appearance.items.get_mut(1) {
        s.dash = Some(vectorcraft_doc::Dash { pattern: vec![3.0, 2.0], ..Default::default() });
    }
    for old in [graded, dashed] {
        let a = area(redraw(&old, &move_anchor(&old, id, 100, Vec2::new(2.0, 2.0))));
        assert!(a.width() > 80.0 && a.height() > 60.0, "{a:?}");
    }
    let mut added = plain.clone();
    if let Some(NodeKind::Path { path, .. }) = added.node_mut(id).map(|n| &mut n.kind) {
        path.subpaths[0].anchors.insert(10, Anchor::corner(Point::new(50.0, 40.0)));
    }
    let a = area(redraw(&plain, &added));
    assert!(a.width() > 80.0 && a.height() > 60.0, "{a:?}");
}

/// Changing a 3D effect's parameters on `make`'s object, from `before` to `after`.
fn three_d_change(make: impl Fn(&mut Document) -> Node, id: &str, before: serde_json::Value, after: serde_json::Value) -> Changed {
    let effect = |params: serde_json::Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut old = Document::new(110.0, 80.0);
    let l = old.layers[0].id;
    let mut n = make(&mut old);
    n.appearance.effects.push(effect(before));
    let n = old.insert(Some(l), 0, n).unwrap();
    let mut new = old.clone();
    new.node_mut(n).unwrap().appearance.effects[0] = effect(after);
    redraw(&old, &new)
}

/// Type and a group draw a 3D effect as solids that reach past their letters and members: a
/// shallower or turned solid changes where the deeper one drew too.
#[test]
fn a_3d_effect_changed_on_type_or_a_group_changes_where_its_solid_was() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let blue = Color::rgb(0.1, 0.2, 0.6);
    let type_k = move |d: &mut Document| {
        let style = CharStyle { size: 30.0, fill: Paint::solid(blue), ..Default::default() };
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(40.0, 50.0), "K", style))))
    };
    let group = move |d: &mut Document| {
        let (a, b) = (rect(d, Rect::new(40.0, 30.0, 50.0, 50.0), blue), rect(d, Rect::new(52.0, 30.0, 60.0, 50.0), blue));
        Node::group(d.alloc_id(), vec![Arc::new(a), Arc::new(b)])
    };
    let at = |depth: f64| serde_json::json!({"depth": depth, "position": "isometricTop"});
    for make in [&type_k as &dyn Fn(&mut Document) -> Node, &group] {
        for (id, before, after) in [
            ("threeD.extrude", at(60.0), at(5.0)),
            ("threeD.inflate", at(40.0), at(2.0)),
            ("threeD.rotate", serde_json::json!({"rotationX": 0.0}), serde_json::json!({"rotationX": 80.0})),
        ] {
            // `redraw` holds the pixels drawn again only where it changed to drawing it all, and
            // only an area of the document is drawn again.
            area(three_d_change(make, id, before, after));
        }
    }
    // Type on a path, a group with a hidden member, and a group in a group.
    let on_path = move |d: &mut Document| {
        let style = CharStyle { size: 14.0, fill: Paint::solid(blue), ..Default::default() };
        let mut t = TextObject::point(Point::ZERO, "Along", style);
        let line = kurbo::Line::new((30.0, 55.0), (80.0, 35.0)).to_path(0.1);
        t.kind = vectorcraft_doc::TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
        t.xf = Affine::IDENTITY;
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    };
    let hiding = move |d: &mut Document| {
        let mut hidden = rect(d, Rect::new(10.0, 10.0, 20.0, 20.0), blue);
        hidden.visible = false;
        let shown = rect(d, Rect::new(40.0, 30.0, 60.0, 50.0), blue);
        Node::group(d.alloc_id(), vec![Arc::new(hidden), Arc::new(shown)])
    };
    let nested = move |d: &mut Document| {
        let inner = group(d);
        Node::group(d.alloc_id(), vec![Arc::new(inner)])
    };
    for make in [&on_path as &dyn Fn(&mut Document) -> Node, &hiding, &nested] {
        area(three_d_change(make, "threeD.extrude", at(60.0), at(5.0)));
    }
    // A revolved path, and revolved type, which Revolve leaves as it is.
    let path = move |d: &mut Document| rect(d, Rect::new(40.0, 30.0, 60.0, 50.0), blue);
    for make in [&path as &dyn Fn(&mut Document) -> Node, &type_k] {
        area(three_d_change(make, "threeD.revolve", serde_json::json!({"offset": 30.0}), serde_json::json!({"offset": 0.0})));
    }
}

/// A renderer that drew a document measures what an edit changed through what it keeps
/// ([`Renderer::changed`]): the same area as [`changed`], and the 3D art it made to measure the
/// edit it draws the edit with, making none again. [`changed`] makes its own, and the renderer
/// makes the art again to draw it.
#[test]
fn a_renderer_measures_an_edit_with_the_3d_art_it_draws() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let mut old = Document::new(110.0, 80.0);
    let style = CharStyle { size: 30.0, fill: Paint::solid(Color::rgb(0.1, 0.2, 0.6)), ..Default::default() };
    let mut n = Node::new(old.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(40.0, 50.0), "K", style))));
    let extrude = |depth: f64| vectorcraft_doc::Effect {
        id: "threeD.extrude".into(),
        params: serde_json::json!({"depth": depth, "position": "isometricTop"}),
        visible: true,
    };
    n.appearance.effects.push(extrude(60.0));
    let l = old.layers[0].id;
    let id = old.insert(Some(l), 0, n).unwrap();
    let mut new = old.clone();
    new.node_mut(id).unwrap().appearance.effects[0] = extrude(5.0);
    let opts = RenderOptions::default();
    let _fonts = crate::tests_fontchange::fonts_steady();
    let (measured, built, apart) = crate::tests_fontchange::with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        r.render(&old, W, H, view(), &opts);
        let measured = area(r.changed(&old, &new, &opts));
        r.render(&new, W, H, view(), &opts);
        let mut fresh = Renderer::new();
        fresh.render(&old, W, H, view(), &opts);
        let _ = changed(&old, &new);
        fresh.render(&new, W, H, view(), &opts);
        (measured, r.stats.three_d_built, fresh.stats.three_d_built)
    });
    assert_eq!(measured, area(changed(&old, &new)), "as changed measures it");
    assert_eq!(built, 0, "drawn with the art made to measure it");
    assert_eq!(apart, 1, "changed keeps nothing for the renderer");
}

/// An Image Trace object shown with its source image (`view`): its hidden source, a red image at
/// the left, and two traced shapes, at the right; the object's id, and the ids of the source and
/// of the second shape.
fn traced(view: &str) -> (Document, NodeId, NodeId, NodeId) {
    let mut d = Document::new(W as f64, H as f64);
    let mut png = vec![];
    let red = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
    {
        let __dyn: image::DynamicImage = red.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    d.images.insert("red".into(), vectorcraft_doc::ImageBlob::new("image/png", png));
    let source = red_image(&mut d, 10.0);
    let a = rect(&mut d, Rect::new(60.0, 10.0, 70.0, 20.0), Color::rgb(0.0, 0.5, 0.0));
    let b = rect(&mut d, Rect::new(80.0, 10.0, 90.0, 20.0), Color::rgb(1.0, 0.5, 0.0));
    let ids = (source.id, b.id);
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(source), Arc::new(a), Arc::new(b)]);
    g.extras_mut().trace = Some(Box::new(serde_json::json!({ "view": view })));
    let l = d.layers[0].id;
    let g = d.insert(Some(l), 0, g).unwrap();
    (d, g, ids.0, ids.1)
}

/// A hidden 30 pt square of the red image at (`x`, 10), as an Image Trace object's source.
fn red_image(d: &mut Document, x: f64) -> Node {
    let xf = Affine::translate((x, 10.0)) * Affine::scale(30.0);
    let im = vectorcraft_doc::ImageObject { key: "red".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
    let mut source = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    source.visible = false;
    source
}

/// Draws `new` again only where the renderer that drew `old` on screen, its Image Trace objects in
/// their views, measures that it changed, and checks that this is `new` drawn whole.
fn redraw_traced(old: &Document, new: &Document) -> Changed {
    let opts = RenderOptions { trace_views: true, ..Default::default() };
    let after = Renderer::new().render(new, W, H, view(), &opts);
    let mut r = Renderer::new();
    let before = r.render(old, W, H, view(), &opts);
    let red = |r: &Rendered| r.pixels.chunks(4).any(|p| p[0] > 200 && p[1] < 60);
    assert!(red(&before) || red(&after), "a source shows");
    let measured = r.changed(old, new, &opts);
    patched(&mut r, &before, new, measured, &after, &opts);
    measured
}

#[test]
fn moving_a_trace_objects_source_changes_where_it_shows() {
    for view in ["sourceImage", "outlinesWithSourceImage"] {
        let (old, _, source, _) = traced(view);
        let mut new = old.clone();
        new.node_mut(source).unwrap().transform(Affine::translate((5.0, 30.0)), false);
        let a = area(redraw_traced(&old, &new));
        assert!(a.contains(Point::new(12.0, 12.0)) && a.contains(Point::new(44.0, 69.0)), "{view}: before and after: {a:?}");
    }
}

/// A trace object's source that is first again after an edit (undoing Send to Back on a traced
/// shape), or a new source in its place, draws where it shows.
#[test]
fn a_trace_objects_new_first_member_is_its_source() {
    let (back, g, source, shape) = traced("sourceImage");
    // The shape sent to the back, before the source.
    let mut sent = back.clone();
    let children = sent.node_mut(g).unwrap().children_mut().unwrap();
    let at = children.iter().position(|c| c.id == shape).unwrap();
    let moved = children.remove(at);
    children.insert(0, moved);
    redraw_traced(&sent, &back);
    // A new source image, with an id of its own.
    let mut replaced = back.clone();
    let new_source = red_image(&mut replaced, 55.0);
    let children = replaced.node_mut(g).unwrap().children_mut().unwrap();
    assert_eq!(children[0].id, source);
    children[0] = Arc::new(new_source);
    redraw_traced(&back, &replaced);
}

/// Recoloring a traced shape changes only the shape, as the free measure and the renderer that drew
/// the trace object in its view measure it. Through the renderer the area is bounded, not drawn
/// again and compared: in this view (outlines with the source image) a partial render of the
/// outlines differs from the whole by one in alpha on a few dozen hairline pixels, either way,
/// which is older than this test and has nothing to do with what changed (the recolor changes no
/// pixel in this view).
#[test]
fn recolouring_a_traced_shape_changes_only_the_shape() {
    let (old, _, _, shape) = traced("outlinesWithSourceImage");
    let mut new = old.clone();
    new.node_mut(shape).unwrap().appearance.fill_mut().unwrap().paint = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    // The shape, half its 2 pt stroke and a pixel's anti-aliasing, at most: measured by the
    // renderer that drew the trace object in its view, and by the free measure.
    let opts = RenderOptions { trace_views: true, ..Default::default() };
    let mut r = Renderer::new();
    r.render(&old, W, H, view(), &opts);
    let measured = area(r.changed(&old, &new, &opts));
    let shape = Rect::new(80.0, 10.0, 90.0, 20.0).inflate(2.0, 2.0);
    for (what, a) in [("measured", measured), ("free", area(redraw(&old, &new)))] {
        assert!(a.union(shape) == shape, "{what}: only the shape: {a:?}");
    }
}

/// Templates and guides that the view hides draw nothing: an edit to them changes nothing.
#[test]
fn an_edit_to_what_the_view_hides_changes_nothing() {
    let mut old = Document::new(W as f64, H as f64);
    let template = Node::layer(old.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(1));
    let template = old.insert(None, usize::MAX, template).unwrap();
    if let Some(NodeKind::Layer { template: t, .. }) = old.node_mut(template).map(|n| &mut n.kind) {
        *t = true;
    }
    let traced = rect(&mut old, Rect::new(10.0, 10.0, 40.0, 40.0), Color::rgb(0.5, 0.5, 0.5));
    let traced = old.insert(Some(template), 0, traced).unwrap();
    let mut guide = rect(&mut old, Rect::new(60.0, 10.0, 90.0, 40.0), Color::BLACK);
    if let NodeKind::Path { guide: g, .. } = &mut guide.kind {
        *g = true;
    }
    let l = old.layers[0].id;
    let guide = old.insert(Some(l), 0, guide).unwrap();
    let mut new = old.clone();
    for id in [traced, guide] {
        new.node_mut(id).unwrap().transform(Affine::translate((5.0, 5.0)), false);
    }
    let opts = RenderOptions { hide_templates: true, hide_guides: true, ..Default::default() };
    let mut r = Renderer::new();
    r.render(&old, W, H, view(), &opts);
    assert_eq!(r.changed(&old, &new, &opts), Changed::Nothing);
    assert!(matches!(changed(&old, &new), Changed::Area(_)), "shown, they change");
}

/// Overprint Preview and separations draw objects through the inks they print, not through the
/// art a renderer keeps for them: a renderer measures an edit there holding none of the 3D art it
/// made to measure it, and as [`changed`] does.
#[test]
fn an_edit_measured_under_overprint_holds_no_art() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let mut old = Document::new(110.0, 80.0);
    let style = CharStyle { size: 30.0, fill: Paint::solid(Color::rgb(0.1, 0.2, 0.6)), ..Default::default() };
    let mut n = Node::new(old.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(40.0, 50.0), "K", style))));
    let extrude = |depth: f64| vectorcraft_doc::Effect {
        id: "threeD.extrude".into(),
        params: serde_json::json!({"depth": depth, "position": "isometricTop"}),
        visible: true,
    };
    n.appearance.effects.push(extrude(60.0));
    let l = old.layers[0].id;
    let id = old.insert(Some(l), 0, n).unwrap();
    let mut new = old.clone();
    new.node_mut(id).unwrap().appearance.effects[0] = extrude(5.0);
    let _fonts = crate::tests_fontchange::fonts_steady();
    let held = |opts: &RenderOptions| {
        crate::tests_fontchange::with_fonts_unchanged(|| {
            let mut r = Renderer::new();
            r.render(&old, W, H, view(), opts);
            (area(r.changed(&old, &new, opts)), r.measured_bytes())
        })
    };
    let (_, on_screen) = held(&RenderOptions::default());
    assert!(on_screen > 0, "the screen view holds the art it measured with");
    let (measured, overprinted) = held(&RenderOptions { overprint_preview: true, ..Default::default() });
    assert_eq!(overprinted, 0);
    // A consistency check: the area itself doesn't tell the branch taken.
    assert_eq!(measured, area(changed(&old, &new)), "as changed measures it");
}

/// Symbol editing mode on screen doesn't draw the instance it was entered from: an edit to that
/// instance changes nothing there, and changes where it draws in an export.
#[test]
fn an_edit_to_the_instance_symbol_editing_came_from_changes_nothing_on_screen() {
    use vectorcraft_doc::{Symbol, SymbolEdit};
    let mut old = Document::new(W as f64, H as f64);
    let art = rect(&mut old, Rect::new(20.0, 20.0, 50.0, 50.0), Color::rgb(0.0, 0.5, 0.0));
    old.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art.clone()) });
    let inst = Node::new(old.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let l = old.layers[0].id;
    let inst = old.insert(Some(l), 0, inst).unwrap();
    let layer = old.add_layer(Some("Square"));
    let copy = old.reid(&art);
    old.insert(Some(layer), usize::MAX, copy).unwrap();
    old.symbol_edit = Some(SymbolEdit {
        symbol: "Square".into(),
        layer,
        instance: Some(inst),
        xf: Affine::IDENTITY,
        group: false,
        changed: false,
        back_isolation: None,
        back_layer: None,
    });
    let mut new = old.clone();
    new.node_mut(inst).unwrap().transform(Affine::translate((30.0, 30.0)), false);
    let screen = RenderOptions { isolated: Some(layer), ..Default::default() };
    let mut r = Renderer::new();
    r.render(&old, W, H, view(), &screen);
    assert_eq!(r.changed(&old, &new, &screen), Changed::Nothing);
    let export = RenderOptions::default();
    let mut r = Renderer::new();
    r.render(&old, W, H, view(), &export);
    assert!(matches!(r.changed(&old, &new, &export), Changed::Area(_)), "an export draws it");
}

/// `doc` with each of `ids` moved by `by`.
pub(super) fn moved_by(doc: &Document, ids: &[NodeId], by: (f64, f64)) -> Document {
    let mut new = doc.clone();
    for &id in ids {
        new.node_mut(id).unwrap().transform(Affine::translate(by), false);
    }
    new
}

/// Objects that draw the same wherever they are, moved by one distance, are a rigid move: the
/// outermost objects that moved, in the order they are drawn, and the distance. A group moved
/// whole is one object, at half opacity too. Nothing moved is a move of no objects.
#[test]
fn objects_moved_by_one_distance_are_a_rigid_move() {
    let (old, [loose, _, _, _, other]) = document();
    let moved = moved_rigidly(&old, &moved_by(&old, &[other, loose], (7.0, 3.0))).expect("a rigid move");
    assert_eq!(moved.ids, [loose, other], "in the order they are drawn");
    assert!((moved.by - Vec2::new(7.0, 3.0)).hypot() < 1e-9, "{:?}", moved.by);
    let group = old.layers[0].children().unwrap()[1].id;
    let whole = moved_rigidly(&old, &moved_by(&old, &[group], (-4.0, 2.0))).map(|m| m.ids);
    assert_eq!(whole, Some(vec![group]), "the group at half opacity moved whole");
    assert_eq!(moved_rigidly(&old, &old.clone()).map(|m| m.ids), Some(vec![]), "nothing moved");
}

/// A move is not rigid when what moved draws differently elsewhere or with the art below it (a
/// drop shadow, Multiply), when it is in a group that does not draw its members as they are (at
/// half opacity, or clipped), when objects moved by different distances, when anything else
/// changed, and in a CMYK document.
#[test]
fn a_move_that_draws_differently_elsewhere_is_not_rigid() {
    let (old, [loose, member, clipped, shadowed, other]) = document();
    let mut multiply = old.clone();
    multiply.node_mut(loose).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
    let mut apart = moved_by(&old, &[loose], (7.0, 3.0));
    apart.node_mut(other).unwrap().transform(Affine::translate((7.0, 4.0)), false);
    let mut recolored = moved_by(&old, &[loose], (7.0, 3.0));
    *recolored.node_mut(other).unwrap().appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0);
    let mut cmyk = old.clone();
    cmyk.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let mut isolated = old.clone();
    let group = isolated.parent_of(member).unwrap();
    let g = isolated.node_mut(group).unwrap();
    (g.opacity, g.isolate) = (1.0, true);
    let cases = [
        ("a member of an isolated group", isolated.clone(), moved_by(&isolated, &[member], (7.0, 3.0))),
        ("a drop shadow", old.clone(), moved_by(&old, &[shadowed], (7.0, 3.0))),
        ("Multiply", multiply.clone(), moved_by(&multiply, &[loose], (7.0, 3.0))),
        ("a member of a group at half opacity", old.clone(), moved_by(&old, &[member], (7.0, 3.0))),
        ("clipped art", old.clone(), moved_by(&old, &[clipped], (7.0, 3.0))),
        ("two distances", old.clone(), apart),
        ("another change", old.clone(), recolored),
        ("CMYK", cmyk.clone(), moved_by(&cmyk, &[loose], (7.0, 3.0))),
    ];
    let rigid: Vec<&str> = cases.iter().filter(|(_, a, b)| moved_rigidly(a, b).is_some()).map(|(name, ..)| *name).collect();
    assert!(rigid.is_empty(), "taken as rigid moves: {rigid:?}");
}

/// The objects of a rigid move drawn on their own over the document without them give the pixels
/// of the document drawn whole, within two levels where their anti-aliased edges are rounded once
/// more. The document without them keeps every other object as it was. What the move covers is
/// measured with each object drawn after the first one that moved and did not move itself: the
/// members of the group at half opacity one by one, the clip group, the shadowed object, the purple
/// object and the members of the last group, and nothing after the last group. The last group is
/// marked as art that took the place of a symbol instance, which draws nothing.
#[test]
fn a_rigid_move_drawn_over_the_document_without_it_is_the_document() {
    let (mut old, [loose, _, _, _, other]) = document();
    let pieces = [Rect::new(34.0, 45.0, 42.0, 60.0), Rect::new(46.0, 50.0, 56.0, 65.0)].map(|r| Arc::new(rect(&mut old, r, Color::BLACK)));
    let mut marked = Node::group(old.alloc_id(), pieces.to_vec());
    marked.extras_mut().instance_art = true;
    let marked = old.insert(Some(old.layers[0].id), usize::MAX, marked).unwrap();
    let opts = RenderOptions::default();
    for (ids, after) in [(vec![other], 2), (vec![loose], 7), (vec![marked], 0)] {
        let new = moved_by(&old, &ids, (0.0, -3.0));
        let moved = moved_rigidly(&old, &new).expect("a rigid move");
        let DrawnAround { art, above, stacked } = Renderer::new().drawn_around(&new, &moved, &opts, 1.0 / 1.37);
        assert!(!stacked, "{ids:?} is opaque");
        let art = art.expect("the objects that moved draw");
        let bounds = new.node(ids[0]).and_then(Node::geometric_bounds).expect("bounds");
        assert!(art.contains(bounds.center()) && art.width() >= bounds.width(), "{ids:?}: {art:?} covers {bounds:?}");
        assert_eq!(above.len(), after, "{ids:?}: {above:?}");
        let without = moved.without(&new);
        let kept: Vec<bool> =
            new.layers[0].children().unwrap().iter().zip(without.layers[0].children().unwrap()).map(|(a, b)| Arc::ptr_eq(a, b)).collect();
        assert_eq!(kept.iter().filter(|k| !**k).count(), 1, "{ids:?}: only the object that moved changes: {kept:?}");
        let back = Renderer::new().render(&without, W, H, view(), &opts);
        let alone = RenderOptions { hidden: moved.others(&new), ..opts.clone() };
        let layer = Renderer::new().render(&new, W, H, view(), &alone);
        let whole = Renderer::new().render(&new, W, H, view(), &opts);
        // The levels off where the objects leave the rest clear or cover it whole, then at their edges.
        let mut off = [0; 2];
        for ((s, d), w) in layer.pixels.as_chunks::<4>().0.iter().zip(back.pixels.as_chunks::<4>().0).zip(whole.pixels.as_chunks::<4>().0) {
            let keep = 255 - u32::from(s[3]);
            let most = &mut off[usize::from((1..255).contains(&keep))];
            for i in 0..4 {
                let over = u32::from(s[i]) + (u32::from(d[i]) * keep + 127) / 255;
                *most = over.min(255).abs_diff(u32::from(w[i])).max(*most);
            }
        }
        assert!(off[0] == 0 && off[1] <= 2, "{ids:?}: drawn over the rest, the objects differ from the whole by {off:?} levels");
    }
}

/// A stretched hairline fits in the drag bounds of type drawn directly or in a symbol instance.
#[test]
fn drag_bounds_cover_a_hairline_on_stretched_type() {
    let mut old = Document::new(110.0, 80.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(5.0, 5.0, 25.0, 20.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let style = vectorcraft_doc::text::CharStyle {
        size: 40.0,
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 0.01,
        stroke_join: vectorcraft_doc::LineJoin::Round,
        ..Default::default()
    };
    let mut t = vectorcraft_doc::text::TextObject::point(Point::ZERO, "A", style);
    let ink = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).ink_bounds().expect("the type has ink");
    t.cached_bounds = Some(ink);
    let xf = Affine::translate((60.0 - 64.0 * ink.x0, 60.0)) * Affine::scale_non_uniform(64.0, 1.0 / 64.0);

    for as_symbol in [false, true] {
        let mut old = old.clone();
        let mut t = t.clone();
        let art = if as_symbol {
            let text = Node::new(old.alloc_id(), NodeKind::Text(Box::new(t)));
            old.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art: Arc::new(text) });
            let plain = Node::new(old.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::translate((200.0, 60.0)) });
            old.insert(Some(layer), 1, plain).unwrap();
            Node::new(old.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf })
        } else {
            t.xf = xf;
            Node::new(old.alloc_id(), NodeKind::Text(Box::new(t)))
        };
        old.insert(Some(layer), usize::MAX, art).unwrap();
        assert_drag_bounds_cover_leftmost_ink(&old, below, 1.0);
    }
}

/// The tip of a hairline miter on an area type frame fits in the drag bounds at a distant zoom.
#[test]
fn drag_bounds_cover_a_hairline_on_a_type_path() {
    let mut old = Document::new(16000.0, 12000.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(1000.0, 1000.0, 2000.0, 2000.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let anchors = [(8000.0, 3750.0), (4000.0, 4000.0), (8000.0, 4250.0)].into_iter().map(|(x, y)| Anchor::corner(Point::new(x, y))).collect();
    let mut t = vectorcraft_doc::text::TextObject::point(Point::ZERO, "", Default::default());
    t.kind = vectorcraft_doc::TextKind::Area { frame: PathData::single(SubPath::new(anchors, true)) };
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.01);
    let stroke = appearance.stroke_mut().unwrap();
    stroke.join = vectorcraft_doc::LineJoin::Miter;
    stroke.miter_limit = 20.0;
    t.type_path_paint = Some(Box::new(appearance));
    old.insert(Some(layer), 1, Node::new(NodeId(0), NodeKind::Text(Box::new(t)))).unwrap();
    assert_drag_bounds_cover_leftmost_ink(&old, below, 100.0);
}

/// Drag bounds cover an inline miter and fall back to a whole frame for inline stroked type.
#[test]
fn drag_bounds_cover_a_hairline_in_an_inline_graphic() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};

    let mut old = Document::new(16000.0, 12000.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(1000.0, 1000.0, 2000.0, 2000.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let anchors = [(8000.0, 3750.0), (4000.0, 4000.0), (8000.0, 4250.0)].into_iter().map(|(x, y)| Anchor::corner(Point::new(x, y))).collect();
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.01);
    let stroke = appearance.stroke_mut().unwrap();
    stroke.join = vectorcraft_doc::LineJoin::Miter;
    stroke.miter_limit = 20.0;
    let art = Node::path(old.alloc_id(), PathData::single(SubPath::new(anchors, false)), appearance);
    old.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });

    let style = CharStyle { size: old.symbol_art_bounds("Mark").unwrap().height(), ..Default::default() };
    let mut t = TextObject::point(Point::new(4000.0, 4000.0), "", style.clone());
    t.runs[0] = TextRun::inline(InlineArt::new("Mark"), style);
    let text = old.insert(Some(layer), 1, Node::new(NodeId(0), NodeKind::Text(Box::new(t)))).unwrap();
    let mut cache_bounds = |t: &mut TextObject| {
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
    };
    old.resolve_inline_art_with(&mut cache_bounds);

    let px = 100.0;
    let leftmost = assert_drag_bounds_cover_leftmost_ink(&old, below, px);
    let stored = Renderer::new().bounds_of(&old.symbol_boxes(), old.node_arc(text).unwrap()).unwrap();
    assert!(leftmost > 0.0 && leftmost + 1.0 < stored.x0 / px, "the tip at x {leftmost} extends past {stored:?}");

    let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 0.01, ..Default::default() };
    let mut t = TextObject::point(Point::ZERO, "A", style);
    cache_bounds(&mut t);
    old.symbols[0].art = Arc::new(Node::new(old.alloc_id(), NodeKind::Text(Box::new(t))));
    old.resolve_inline_art_with(&mut cache_bounds);
    let new = moved_by(&old, &[below], (4.0, 3.0));
    let moved = moved_rigidly(&old, &new).unwrap();
    let around = Renderer::new().drawn_around(&new, &moved, &RenderOptions::default(), px);
    assert!(around.above[0].x0 / px <= -1e9, "inline stroked type needs a whole frame");
}

/// Only the stroked type in a 9-slice symbol needs a whole frame.
#[test]
fn drag_bounds_fall_back_for_a_hairline_in_a_nine_slice_symbol() {
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let mut old = Document::new(160.0, 120.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let xf = Affine::translate((40.0, 60.0)) * Affine::scale_non_uniform(2.0, 1.0);
    let instance = Node::new(old.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf });
    old.insert(Some(layer), 1, instance).unwrap();
    old.set_symbol_nine_slice("Type", Some(vectorcraft_doc::SymbolNineSlice::default()));

    for stroke in [Paint::None, Paint::solid(Color::BLACK)] {
        let stroked = !stroke.is_none();
        let mut t = TextObject::point(Point::ZERO, "A", CharStyle { size: 40.0, stroke, stroke_width: 0.01, ..Default::default() });
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).ink_bounds().unwrap());
        let art = Arc::new(Node::new(old.alloc_id(), NodeKind::Text(Box::new(t))));
        old.symbols = vec![vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art }];
        assert!(old.symbol_slice_map("Type", xf).is_some());

        let new = moved_by(&old, &[below], (4.0, 3.0));
        let moved = moved_rigidly(&old, &new).unwrap();
        let around = Renderer::new().drawn_around(&new, &moved, &RenderOptions::default(), 1.0);
        assert_eq!(around.above[0].x0 <= -1e9, stroked);
    }
}

/// Stroked type in a repeat or blend needs a whole frame.
#[test]
fn drag_bounds_fall_back_for_a_hairline_in_a_repeat_or_blend() {
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let mut old = Document::new(160.0, 120.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 0.01, ..Default::default() };
    let mut text = |x| {
        let mut t = TextObject::point(Point::new(x, 60.0), "A", style.clone());
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).ink_bounds().unwrap());
        Arc::new(Node::new(old.alloc_id(), NodeKind::Text(Box::new(t))))
    };
    let first = text(40.0);
    let second = text(100.0);
    let repeat = NodeKind::Repeat(vectorcraft_doc::RepeatSpec::radial(vec![first.clone()], 4, Some(20.0)));
    let blend = NodeKind::Blend { children: vec![first, second], spec: Default::default() };
    let id = old.alloc_id();
    for kind in [repeat, blend] {
        let mut old = old.clone();
        old.insert(Some(layer), 1, Node::new(id, kind)).unwrap();

        let new = moved_by(&old, &[below], (4.0, 3.0));
        let moved = moved_rigidly(&old, &new).unwrap();
        let around = Renderer::new().drawn_around(&new, &moved, &RenderOptions::default(), 1.0);
        assert!(around.above[0].x0 <= -1e9);
    }
}

/// A new scale walks the symbol again and shares the budget with earlier walks.
#[test]
fn drag_bounds_fall_back_when_symbol_art_walks_spend_the_budget() {
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let mut old = Document::new(160.0, 120.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 0.01, ..Default::default() };
    let children = [Point::ZERO, Point::new(30.0, 0.0)]
        .into_iter()
        .map(|at| {
            let mut t = TextObject::point(at, "A", style.clone());
            t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).ink_bounds().unwrap());
            Arc::new(Node::new(old.alloc_id(), NodeKind::Text(Box::new(t))))
        })
        .collect();
    let art = Arc::new(Node::group(old.alloc_id(), children));
    old.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art });
    for (x, scale) in [(40.0, 1.0), (50.0, 1.0), (60.0, 2.0)] {
        let xf = Affine::translate((x, 60.0)) * Affine::scale(scale);
        let instance = Node::new(old.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf });
        old.insert(Some(layer), usize::MAX, instance).unwrap();
    }

    let new = moved_by(&old, &[below], (4.0, 3.0));
    let moved = moved_rigidly(&old, &new).unwrap();
    // Three nodes fit once, but the second scale needs another three.
    let around = Renderer::new().drawn_around_with_symbol_budget(&new, &moved, &RenderOptions::default(), 1.0, 5);
    assert!(around.above[0].x0.abs() < 1e9 && around.above[1].x0.abs() < 1e9);
    assert!(around.above[2].x0 <= -1e9);
}

/// An overridden instance can draw a hairline missing from its symbol, even inside another symbol.
#[test]
fn drag_bounds_fall_back_for_an_overridden_hairline_in_a_nested_symbol() {
    let mut old = Document::new(160.0, 120.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let mut art = rect(&mut old, Rect::new(40.0, 40.0, 60.0, 60.0), Color::BLACK);
    let stroke = art.appearance.stroke_mut().unwrap();
    stroke.paint = Paint::None;
    stroke.width = 0.01;
    old.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Mark".into(), art: Arc::new(art) });
    let instance = |id, name: &str| Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    let mut changed = instance(old.alloc_id(), "Mark");
    changed.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() });
    let mut hidden = changed.clone();
    hidden.id = old.alloc_id();
    hidden.visible = false;
    let visible = rect(&mut old, Rect::new(70.0, 40.0, 90.0, 60.0), Color::BLACK);
    let mut group = Node::group(old.alloc_id(), vec![Arc::new(visible), Arc::new(hidden)]);
    group.opacity = 0.5;
    old.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nested".into(), art: Arc::new(changed) });
    old.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Group".into(), art: Arc::new(group) });
    for name in ["Nested", "Mark", "Nested", "Group"] {
        let n = instance(old.alloc_id(), name);
        old.insert(Some(layer), usize::MAX, n).unwrap();
    }

    let new = moved_by(&old, &[below], (4.0, 3.0));
    let moved = moved_rigidly(&old, &new).unwrap();
    let around = Renderer::new().drawn_around(&new, &moved, &RenderOptions::default(), 100.0);
    assert!(around.above[0].x0 <= -1e9 && around.above[2].x0 <= -1e9);
    assert!(around.above[1].x0.abs() < 1e9, "the plain instance fits in drag layers");
    assert!(around.above[3].x0.abs() < 1e9, "the group with a hidden instance fits in drag layers");
}

/// A bounding crop can draw a widened hairline outside the placed document's box.
#[test]
fn drag_bounds_fall_back_for_a_hairline_in_a_bounding_crop() {
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument};

    let mut old = Document::new(160.0, 120.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let p = PlacedDocument {
        link: LinkInfo::new("drag-hairline.vectorcraft"),
        key: "drag-hairline".into(),
        bounding: true,
        page_box: Default::default(),
        width: 40.0,
        height: 20.0,
        xf: Affine::translate((40.0, 40.0)),
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", b"drag hairline".to_vec());
    let mut source = Document::new(40.0, 20.0);
    let mut art = rect(&mut source, Rect::new(0.0, 0.0, 40.0, 20.0), Color::BLACK);
    art.appearance.stroke_mut().unwrap().width = 0.01;
    vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (source, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
    old.images.insert(p.key.clone(), blob);
    old.insert(Some(layer), 1, Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(p)))).unwrap();

    let new = moved_by(&old, &[below], (4.0, 3.0));
    let moved = moved_rigidly(&old, &new).unwrap();
    let around = Renderer::new().drawn_around(&new, &moved, &RenderOptions::default(), 100.0);
    assert!(around.above[0].x0 <= -1e9, "the bounding crop needs a whole frame");
}

#[test]
fn drag_bounds_fall_back_for_a_plugin_effect_on_a_fill() {
    let mut old = Document::new(160.0, 120.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let mut above = rect(&mut old, Rect::new(40.0, 40.0, 60.0, 60.0), Color::BLACK);
    above.appearance.fill_mut().unwrap().effects.push(vectorcraft_doc::Effect {
        id: vectorcraft_plugins::effect::effect_id("test.render.drag-reach"),
        params: serde_json::json!({}),
        visible: true,
    });
    old.insert(Some(layer), 1, above).unwrap();

    let new = moved_by(&old, &[below], (4.0, 3.0));
    let moved = moved_rigidly(&old, &new).unwrap();
    let around = Renderer::new().drawn_around(&new, &moved, &RenderOptions::default(), 100.0);
    assert!(around.above[0].x0 <= -1e9, "the plug-in effect needs a whole frame");
}

/// Drag bounds include the miter limit of a hairline in brush art.
#[test]
fn drag_bounds_allow_a_hairline_brush_miter_above_500() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};

    let mut old = Document::new(16000.0, 12000.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(1000.0, 1000.0, 2000.0, 2000.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let mut art = rect(&mut old, Rect::new(0.0, 0.0, 40.0, 20.0), Color::BLACK);
    let stroke = art.appearance.stroke_mut().unwrap();
    stroke.width = 0.01;
    stroke.join = vectorcraft_doc::LineJoin::Miter;
    stroke.miter_limit = 1000.0;
    let zero_width = vectorcraft_doc::StrokeLayer { width: 0.0, miter_limit: 1e9, ..stroke.clone() };
    art.appearance.items.insert(1, vectorcraft_doc::AppearanceItem::Stroke(zero_width));
    let brush = Brush { name: "Hairline".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) };
    let mut brushed = rect(&mut old, Rect::new(4000.0, 4000.0, 8000.0, 5000.0), Color::BLACK);
    brushed.appearance.stroke_mut().unwrap().brush = Some(brush.name.clone());
    vectorcraft_brush::store(&mut old, &[brush]);
    let brushed = old.insert(Some(layer), 1, brushed).unwrap();

    let px = 100.0;
    let new = moved_by(&old, &[below], (4.0, 3.0));
    let moved = moved_rigidly(&old, &new).unwrap();
    let mut r = Renderer::new();
    let around = r.drawn_around(&new, &moved, &RenderOptions::default(), px);
    let stored = r.bounds_of(&new.symbol_boxes(), new.node_arc(brushed).unwrap()).unwrap();
    assert!(stored.x0 - around.above[0].x0 > px / 4.0 * 500.0);
    assert!(around.above[0].x0.abs() < 1e9, "the bounds fit in drag layers");
}

/// Check the last object above the moved rectangle against its rendered left edge.
fn assert_drag_bounds_cover_leftmost_ink(old: &Document, below: NodeId, px: f64) -> f64 {
    let new = moved_by(old, &[below], (4.0, 3.0));
    let moved = moved_rigidly(old, &new).unwrap();
    let mut r = Renderer::new();
    let view = Affine::scale(1.0 / px);
    let around = r.drawn_around(&new, &moved, &RenderOptions::default(), px);
    let bounds = view.transform_rect_bbox(*around.above.last().unwrap());
    assert!(bounds.x0.abs() < 1e9, "the bounds fit in drag layers");
    let alone = RenderOptions { hidden: [below].into_iter().collect(), ..Default::default() };
    let rendered = r.render(&new, W, H, view, &alone);
    let inked = rendered.pixels.as_chunks::<4>().0.iter().enumerate().filter(|(_, rgba)| rgba[3] != 0);
    let leftmost = inked.map(|(i, _)| i % W as usize).min().expect("the type draws") as f64;
    assert!(bounds.x0 <= leftmost + 1.0, "the type draws from x {leftmost}, outside {bounds:?}");
    leftmost
}

/// The rendered tip of a hairline miter fits in the drag bounds at a distant zoom, both when the
/// path moves and when it draws above the moved art.
#[test]
fn drag_bounds_cover_a_hairline_miter_at_a_distant_zoom() {
    let mut old = Document::new(16000.0, 12000.0);
    let layer = old.layers[0].id;
    let below = rect(&mut old, Rect::new(1000.0, 1000.0, 2000.0, 2000.0), Color::BLACK);
    let below = old.insert(Some(layer), 0, below).unwrap();
    let anchors = [(8000.0, 3750.0), (4000.0, 4000.0), (8000.0, 4250.0)].into_iter().map(|(x, y)| Anchor::corner(Point::new(x, y))).collect();
    let path = PathData::single(SubPath::new(anchors, false));
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.01);
    let stroke = appearance.stroke_mut().unwrap();
    stroke.join = vectorcraft_doc::LineJoin::Miter;
    stroke.miter_limit = 20.0;
    let miter = Node::path(old.alloc_id(), path, appearance);
    let miter = old.insert(Some(layer), 1, miter).unwrap();

    let px = 100.0;
    let view = Affine::scale(1.0 / px);
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    for id in [miter, below] {
        let new = moved_by(&old, &[id], (100.0, 0.0));
        let moved = moved_rigidly(&old, &new).unwrap();
        let around = r.drawn_around(&new, &moved, &opts, px);
        let bounds = if id == miter { around.art.unwrap() } else { around.above[0] };
        let device = view.transform_rect_bbox(bounds).inflate(1.0, 1.0);
        let pixels = Rect::new(device.x0.floor(), device.y0.floor(), device.x1.ceil(), device.y1.ceil());
        let alone = RenderOptions { hidden: [below].into_iter().collect(), ..opts.clone() };
        let rendered = r.render(&new, W, H, view, &alone);
        let leftmost = rendered
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, rgba)| rgba[3] != 0)
            .map(|(i, _)| Point::new((i % W as usize) as f64 + 0.5, (i / W as usize) as f64 + 0.5))
            .min_by(|a, b| a.x.total_cmp(&b.x))
            .expect("the hairline draws");
        assert!(pixels.contains(leftmost), "moved {id:?}: the rendered miter tip at {leftmost:?} lies outside {pixels:?}");
    }

    let measure = |old: &Document| {
        let new = moved_by(old, &[below], (100.0, 0.0));
        let moved = moved_rigidly(old, &new).unwrap();
        let mut r = Renderer::new();
        let bounds = r.drawn_around(&new, &moved, &opts, px).above[0];
        let stored = r.bounds_of(&new.symbol_boxes(), new.node_arc(miter).unwrap()).unwrap();
        (bounds.width(), bounds.width() - stored.width())
    };
    let (plain_width, plain_padding) = measure(&old);
    old.node_mut(miter).unwrap().appearance.stroke_mut().unwrap().profile =
        Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 2.0, 0.0), (1.0, 2.0, 0.0)] });
    let (profile_width, profile_padding) = measure(&old);
    assert!(profile_width > plain_width);
    // Compare padding too, since the profile can change the stored box.
    assert!(profile_padding > plain_padding + px);
}

/// What is drawn after the moved art is measured with the document's symbols as they are now: an
/// instance this renderer measured before its symbol grew is measured again.
#[test]
fn an_instance_over_moved_art_is_measured_again_when_its_symbol_changes() {
    let mut old = Document::new(W as f64, H as f64);
    let l = old.layers[0].id;
    let below = rect(&mut old, Rect::new(5.0, 5.0, 25.0, 25.0), Color::BLACK);
    let below = old.insert(Some(l), usize::MAX, below).unwrap();
    let art = rect(&mut old, Rect::new(60.0, 20.0, 70.0, 30.0), Color::WHITE);
    old.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(art) });
    let inst = Node::new(old.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
    old.insert(Some(l), usize::MAX, inst).unwrap();
    let mut r = Renderer::new();
    let mut above = |old: &Document| {
        let new = moved_by(old, &[below], (4.0, 3.0));
        let moved = moved_rigidly(old, &new).expect("a rigid move");
        let above = r.drawn_around(&new, &moved, &RenderOptions::default(), 1.0).above;
        assert_eq!(above.len(), 1, "the instance: {above:?}");
        above[0]
    };
    let small = above(&old);
    let mut grown = old.clone();
    let art = rect(&mut grown, Rect::new(10.0, 10.0, 90.0, 60.0), Color::WHITE);
    grown.symbols[0].art = Arc::new(art);
    let big = above(&grown);
    assert!(!small.contains(Point::new(15.0, 15.0)) && big.contains(Point::new(15.0, 15.0)), "{small:?}, then {big:?}");
}

/// Moved art is stacked when three of its translucent paints share a point: three objects at half
/// opacity, or one with a translucent fill and a member of a group among them. Two that overlap,
/// three apart from each other, three opaque ones, and three in a group that is itself at half
/// opacity, which draws as one, are not stacked. Nor are three of which one is hidden.
#[test]
fn moved_art_is_stacked_when_three_translucent_paints_share_a_point() {
    let stacked = |x: [f64; 3], change: &dyn Fn(&mut [Node; 3]), group: Option<f32>, hide_member: bool| {
        let mut d = Document::new(110.0, 80.0);
        let l = d.layers[0].id;
        let mut nodes = x.map(|x| rect(&mut d, Rect::new(x, 5.0, x + 20.0, 25.0), Color::BLACK));
        change(&mut nodes);
        let mut opts = RenderOptions::default();
        if hide_member {
            opts.hidden.insert(nodes[2].id);
        }
        let mut ids: Vec<NodeId> = nodes.iter().map(|n| n.id).collect();
        if let Some(opacity) = group {
            let mut g = Node::new(d.alloc_id(), NodeKind::Group { children: nodes.into_iter().map(Arc::new).collect(), clip: false });
            g.opacity = opacity;
            ids = vec![g.id];
            d.insert(Some(l), 0, g).unwrap();
        } else {
            for n in nodes {
                d.insert(Some(l), usize::MAX, n).unwrap();
            }
        }
        let new = moved_by(&d, &ids, (4.0, 3.0));
        let moved = moved_rigidly(&d, &new).expect("a rigid move");
        Renderer::new().drawn_around(&new, &moved, &opts, 1.0).stacked
    };
    let half = |nodes: &mut [Node; 3]| nodes.iter_mut().for_each(|n| n.opacity = 0.5);
    let faded_fill = |nodes: &mut [Node; 3]| {
        half(nodes);
        nodes[1].opacity = 1.0;
        for i in &mut nodes[1].appearance.items {
            if let vectorcraft_doc::AppearanceItem::Fill(f) = i {
                f.opacity = 0.5;
            }
        }
    };
    let one_hidden = |nodes: &mut [Node; 3]| {
        half(nodes);
        nodes[2].visible = false;
    };
    // Faded rows that draw nothing: a fill without paint, one at no opacity and a stroke of no width.
    let unpainted = |nodes: &mut [Node; 3]| {
        for n in nodes {
            let mut empty = vectorcraft_doc::FillLayer::new(Paint::None);
            empty.opacity = 0.5;
            let mut clear = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
            clear.opacity = 0.0;
            let mut thin = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
            thin.opacity = 0.5;
            n.appearance.items.extend([
                vectorcraft_doc::AppearanceItem::Fill(empty),
                vectorcraft_doc::AppearanceItem::Fill(clear),
                vectorcraft_doc::AppearanceItem::Stroke(thin),
            ]);
        }
    };
    let (over, apart) = ([5.0, 10.0, 15.0], [5.0, 40.0, 75.0]);
    assert!(!stacked(over, &unpainted, None, false), "rows that draw nothing");
    assert!(stacked(over, &half, None, false), "three at half opacity");
    assert!(stacked(over, &faded_fill, Some(1.0), false), "three in a group, one by its fill");
    assert!(!stacked([5.0, 10.0, 75.0], &half, None, false), "two overlap");
    assert!(!stacked(apart, &half, None, false), "apart");
    assert!(!stacked(over, &|_| {}, None, false), "opaque");
    assert!(!stacked(over, &half, Some(0.5), false), "a group at half opacity draws as one");
    assert!(!stacked(over, &one_hidden, Some(1.0), false), "one is hidden");
    assert!(!stacked(over, &half, Some(1.0), true), "the frame leaves one member out");
    let one_clear = |nodes: &mut [Node; 3]| {
        half(nodes);
        nodes[2].opacity = 0.0;
    };
    assert!(!stacked(over, &one_clear, Some(1.0), false), "one member is transparent");

    let mut d = Document::new(110.0, 80.0);
    let layer = d.layers[0].id;
    let bounds = Rect::new(5.0, 5.0, 25.0, 25.0);
    let mut mask = rect(&mut d, bounds, Color::WHITE);
    let mask_id = mask.id;
    mask.opacity = 0.5;
    let mut art = rect(&mut d, bounds, Color::BLACK);
    art.opacity = 0.5;
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
    let group = d.insert(Some(layer), 0, group).unwrap();
    let clip_stacked = |old: &Document| {
        let new = moved_by(old, &[group], (4.0, 3.0));
        let moved = moved_rigidly(old, &new).expect("a rigid move");
        Renderer::new().drawn_around(&new, &moved, &RenderOptions::default(), 1.0).stacked
    };
    assert!(clip_stacked(&d), "the clipping fill and stroke overlap the clipped art");
    d.node_mut(mask_id).unwrap().appearance.stroke_mut().unwrap().paint = Paint::None;
    assert!(!clip_stacked(&d), "only the clipping fill and clipped art overlap");
}

#[test]
fn moved_art_is_stacked_above_256_translucent_paints() {
    for (count, stacked) in [(256, false), (257, true)] {
        let mut old = Document::new(1040.0, 20.0);
        let layer = old.layers[0].id;
        let mut ids = Vec::new();
        for index in 0..count {
            let x = f64::from(index) * 4.0;
            let mut node = rect(&mut old, Rect::new(x, 1.0, x + 1.0, 2.0), Color::BLACK);
            node.opacity = 0.5;
            ids.push(old.insert(Some(layer), usize::MAX, node).unwrap());
        }
        let new = moved_by(&old, &ids, (0.0, 3.0));
        let moved = moved_rigidly(&old, &new).expect("a rigid move");
        let around = Renderer::new().drawn_around(&new, &moved, &RenderOptions::default(), 1.0);
        assert_eq!(around.stacked, stacked, "{count} separate translucent paints");
    }
}
