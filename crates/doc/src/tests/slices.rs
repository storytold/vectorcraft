//! Slice layout: object slices follow their objects, clipping, numbering and auto slices.

use std::sync::Arc;

use craft_geom::{BezPath, PathData, Point, Rect, shapes};
use proptest::prelude::*;

use crate::marks::TrimMarks;
use crate::slices::{auto_slices, valid_rect};
use crate::{Appearance, Document, EnvelopeKind, Node, NodeId, NodeKind, RepeatSpec, Slice, SliceOptions, SliceSource};

fn rect(d: &mut Document, r: Rect) -> crate::NodeId {
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::path(id, shapes::rectangle(r), Appearance::basic(crate::color::Paint::None, crate::color::Paint::None, 0.0)))
        .unwrap();
    id
}

fn user(d: &mut Document, r: Rect) -> crate::NodeId {
    let id = d.alloc_id();
    d.slices.push(Slice { id, rect: r, options: SliceOptions::default() });
    id
}

#[test]
fn a_slice_group_requires_trim_marks() {
    let mut d = Document::new(100.0, 100.0);
    let bounds = Rect::new(20.0, 20.0, 80.0, 80.0);
    let id = rect(&mut d, bounds);
    let mut object = d.remove(id).unwrap();
    Arc::make_mut(&mut object).extras_mut().slice = Some(Box::default());
    let marks = TrimMarks::default().group(bounds, &mut || d.alloc_id());

    let mut clipping = marks.clone();
    let NodeKind::Group { clip, .. } = &mut clipping.kind else { panic!("trim marks form a group") };
    *clip = true;
    let filled_path = Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::default_art());
    let mut filled = Node::group(d.alloc_id(), vec![Arc::new(filled_path)]);
    filled.name = Some(TrimMarks::GROUP_NAME.into());
    let mut empty = Node::group(d.alloc_id(), vec![]);
    empty.name = Some(TrimMarks::GROUP_NAME.into());

    for (marks, expected) in [(marks, Some(id)), (clipping, None), (filled, None), (empty, None)] {
        let group = Node::group(d.alloc_id(), vec![object.clone(), Arc::new(marks)]);
        assert_eq!(group.sliced().map(|node| node.id), expected);
    }
}

/// A moved object slice takes the crop marks around its object along, but none outside the isolated object.
#[test]
fn a_slice_moves_with_its_crop_marks_inside_the_isolation() {
    let mut d = Document::new(100.0, 100.0);
    let bounds = Rect::new(20.0, 20.0, 80.0, 80.0);
    let object = rect(&mut d, bounds);
    let plain = rect(&mut d, bounds);
    let own = user(&mut d, bounds);
    let mut node = d.remove(object).unwrap();
    Arc::make_mut(&mut node).extras_mut().slice = Some(Box::default());
    let mut groups = vec![];
    for _ in 0..2 {
        let marks = TrimMarks::default().group(bounds, &mut || d.alloc_id());
        let group = d.alloc_id();
        node = Arc::new(Node::group(group, vec![node, Arc::new(marks)]));
        groups.push(group);
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, Node::clone(&node)).unwrap();
    let [inner, outer] = groups[..] else { panic!("two groups") };
    for (isolation, expected) in
        [(None, outer), (Some(layer), outer), (Some(plain), outer), (Some(outer), outer), (Some(inner), inner), (Some(object), object)]
    {
        assert_eq!(d.slice_mover(object, isolation), expected, "{isolation:?}");
        assert_eq!([plain, own].map(|id| d.slice_mover(id, isolation)), [plain, own], "{isolation:?}");
    }
}

/// How many of `rects` hold point `p` (strictly inside).
fn holders(rects: &[Rect], p: Point) -> usize {
    rects.iter().filter(|r| r.x0 < p.x && p.x < r.x1 && r.y0 < p.y && p.y < r.y1).count()
}

#[test]
fn an_object_slice_follows_its_object_and_numbers_run_by_rows() {
    let mut d = Document::new(300.0, 200.0);
    let a = rect(&mut d, Rect::new(100.0, 50.0, 200.0, 150.0));
    // With Clip to Artboard on, the art is not measured.
    let layout = |d: &Document| d.slice_layout(|_| panic!("the artboard sets the region"));
    assert!(layout(&d).is_empty(), "no slices, no auto slices");
    d.node_mut(a).unwrap().extras_mut().slice = Some(Box::default());
    let lay = layout(&d);
    let own = lay.iter().find(|s| s.id == Some(a)).unwrap();
    assert_eq!((own.source, own.rect), (SliceSource::Object, Rect::new(100.0, 50.0, 200.0, 150.0)));
    // Three rows: the band above, the object's row (left, object, right) and the band below.
    assert_eq!(lay.len(), 5);
    assert_eq!(lay.iter().map(|s| s.number).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
    assert_eq!(own.number, 3);
    assert_eq!(d.slice_name(own, "project.v2"), "project.v2_03");
    // Moving the object moves its slice.
    d.node_mut(a).unwrap().transform(craft_geom::Affine::translate((-50.0, 0.0)), crate::Scaling::default());
    assert_eq!(layout(&d).iter().find(|s| s.id == Some(a)).unwrap().rect, Rect::new(50.0, 50.0, 150.0, 150.0));
    // Hidden objects have no slice.
    d.node_mut(a).unwrap().visible = false;
    assert!(layout(&d).is_empty());
}

/// Insert an empty layer in `parent` (`None`: the top level).
fn layer(d: &mut Document, parent: Option<crate::NodeId>) -> crate::NodeId {
    let id = d.alloc_id();
    d.insert(parent, usize::MAX, Node::layer(id, "L", crate::LayerColor::Preset(0))).unwrap()
}

fn rect_in(d: &mut Document, parent: crate::NodeId, r: Rect) -> crate::NodeId {
    let id = d.alloc_id();
    let paint = Appearance::basic(crate::color::Paint::None, crate::color::Paint::None, 0.0);
    d.insert(Some(parent), usize::MAX, Node::path(id, shapes::rectangle(r), paint)).unwrap()
}

fn set_template(d: &mut Document, id: crate::NodeId, on: bool) {
    let crate::NodeKind::Layer { template, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("not a layer") };
    *template = on;
}

#[test]
fn a_layer_slice_covers_the_art_the_layer_and_its_sublayers_show() {
    let mut d = Document::new(300.0, 200.0);
    let l = layer(&mut d, None);
    let sub = layer(&mut d, Some(l));
    let nested = layer(&mut d, Some(sub));
    let a = rect_in(&mut d, l, Rect::new(100.0, 50.0, 120.0, 70.0));
    let b = rect_in(&mut d, sub, Rect::new(150.0, 50.0, 170.0, 90.0));
    let c = rect_in(&mut d, nested, Rect::new(200.0, 100.0, 210.0, 110.0));
    d.node_mut(l).unwrap().extras_mut().slice = Some(Box::default());
    let own = |d: &Document| {
        let laid_out = d.slice_layout(Document::art_bounds).into_iter().find(|s| s.id == Some(l)).map(|s| s.rect);
        assert_eq!(laid_out, d.slice_bounds(l), "the layout and the bounds agree");
        laid_out
    };
    assert_eq!(own(&d), Some(Rect::new(100.0, 50.0, 210.0, 110.0)));
    // It follows its art.
    d.node_mut(a).unwrap().transform(craft_geom::Affine::translate((-50.0, 0.0)), crate::Scaling::default());
    assert_eq!(own(&d), Some(Rect::new(50.0, 50.0, 210.0, 110.0)));
    // Hidden objects, template sublayers and guides, at any depth in sublayers, add nothing.
    d.node_mut(a).unwrap().visible = false;
    assert_eq!(own(&d), Some(Rect::new(150.0, 50.0, 210.0, 110.0)));
    set_template(&mut d, nested, true);
    assert_eq!(own(&d), Some(Rect::new(150.0, 50.0, 170.0, 90.0)));
    set_template(&mut d, nested, false);
    let crate::NodeKind::Path { guide, .. } = &mut d.node_mut(c).unwrap().kind else { panic!("not a path") };
    *guide = true;
    assert_eq!(own(&d), Some(Rect::new(150.0, 50.0, 170.0, 90.0)));
    // A layer that shows no art has no slice area.
    d.node_mut(b).unwrap().visible = false;
    assert_eq!(own(&d), None);
    assert!(d.slice_layout(Document::art_bounds).is_empty());
    assert!(d.is_slice(l), "the layer keeps its slice options");
}

/// Hidden objects and guides in a group or an Intertwine group in the layer add nothing to its slice
/// either.
#[test]
fn a_layer_slice_leaves_out_hidden_objects_and_guides_in_groups() {
    for intertwined in [false, true] {
        let mut d = Document::new(300.0, 200.0);
        let l = layer(&mut d, None);
        let group = d.alloc_id();
        let kind =
            if intertwined { crate::NodeKind::Intertwine { children: vec![] } } else { crate::NodeKind::Group { children: vec![], clip: false } };
        d.insert(Some(l), usize::MAX, Node::new(group, kind)).unwrap();
        let a = rect_in(&mut d, group, Rect::new(10.0, 10.0, 60.0, 60.0));
        let hidden = rect_in(&mut d, group, Rect::new(200.0, 10.0, 220.0, 60.0));
        let guide = rect_in(&mut d, group, Rect::new(10.0, 150.0, 60.0, 160.0));
        d.node_mut(hidden).unwrap().visible = false;
        let crate::NodeKind::Path { guide: on, .. } = &mut d.node_mut(guide).unwrap().kind else { panic!("not a path") };
        *on = true;
        d.node_mut(l).unwrap().extras_mut().slice = Some(Box::default());
        assert_eq!(d.slice_bounds(l), Some(Rect::new(10.0, 10.0, 60.0, 60.0)), "intertwined: {intertwined}");
        d.node_mut(a).unwrap().visible = false;
        assert_eq!((d.slice_bounds(l), d.object_slices()), (None, vec![]), "intertwined: {intertwined}");
    }
}

/// The slice of a symbol instance, and of the layer it is in, covers the symbol's art.
#[test]
fn an_object_slice_measures_a_symbol_instance_by_its_art() {
    let mut d = Document::new(300.0, 200.0);
    let l = layer(&mut d, None);
    let paint = Appearance::basic(crate::color::Paint::None, crate::color::Paint::None, 0.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), paint);
    d.symbols.push(crate::Symbol { dynamic: false, name: "Box".into(), art: std::sync::Arc::new(art) });
    let id = d.alloc_id();
    let xf = craft_geom::Affine::translate((20.0, 30.0));
    d.insert(Some(l), usize::MAX, Node::new(id, crate::NodeKind::SymbolInstance { symbol: "Box".into(), xf })).unwrap();
    for n in [id, l] {
        d.node_mut(n).unwrap().extras_mut().slice = Some(Box::default());
    }
    let shown = Rect::new(20.0, 30.0, 120.0, 80.0);
    assert_eq!(d.object_slices(), [(l, shown), (id, shown)]);
    assert_eq!((d.slice_bounds(id), d.slice_bounds(l)), (Some(shown), Some(shown)));
}

/// No fill, and a black stroke `width` points wide, or none for 0.
fn stroked(width: f64) -> Appearance {
    let stroke = if width > 0.0 { crate::color::Paint::solid(crate::color::Color::BLACK) } else { crate::color::Paint::None };
    Appearance::basic(crate::color::Paint::None, stroke, width)
}

/// A sliced rectangle `id` with a stroke `width` points wide.
fn sliced(id: u64, r: Rect, width: f64) -> Arc<Node> {
    let mut n = Node::path(NodeId(id), shapes::rectangle(r), stroked(width));
    n.extras_mut().slice = Some(Box::default());
    Arc::new(n)
}

/// The slices of a document whose first layer holds `n`, each the same as the bounds of its slice.
fn slices_in(n: Node) -> Vec<(u64, Rect)> {
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
    let slices = d.object_slices();
    for (id, r) in &slices {
        assert_eq!(d.slice_bounds(*id), Some(*r), "slice {}", id.0);
    }
    slices.into_iter().map(|(id, r)| (id.0, r)).collect()
}

/// `got` holds the slices `want`, each side within a thousandth of a point.
fn assert_slices(what: &str, got: &[(u64, Rect)], want: &[(u64, [f64; 4])]) {
    let (got_ids, want_ids): (Vec<u64>, Vec<u64>) = (got.iter().map(|s| s.0).collect(), want.iter().map(|s| s.0).collect());
    assert_eq!(got_ids, want_ids, "{what}");
    for ((id, r), (_, sides)) in got.iter().zip(want) {
        for (g, w) in [r.x0, r.y0, r.x1, r.y1].iter().zip(sides) {
            assert!((g - w).abs() < 1e-3, "{what}, slice {id}: {r:?} is not {sides:?}");
        }
    }
}

/// A compound path or compound shape paints its members with its own stroke, not with theirs.
#[test]
fn a_slice_in_a_compound_covers_the_stroke_of_the_compound() {
    let members = || vec![sliced(101, Rect::new(100.0, 50.0, 200.0, 150.0), 0.0), sliced(102, Rect::new(300.0, 50.0, 400.0, 150.0), 40.0)];
    let path = Node::new(NodeId(100), NodeKind::Compound { children: members(), rule: craft_geom::FillRule::default() });
    let mut shape = Node::group(NodeId(100), members());
    shape.extras_mut().compound_shape = true;
    for (what, mut compound) in [("compound path", path), ("compound shape", shape)] {
        compound.appearance = stroked(10.0).into();
        assert_slices(what, &slices_in(compound), &[(101, [95.0, 45.0, 205.0, 155.0]), (102, [295.0, 45.0, 405.0, 155.0])]);
    }
}

/// An envelope that maps `content` onto `to`.
fn envelope_onto(id: u64, content: Vec<Arc<Node>>, to: Rect) -> Node {
    let kind = Box::new(EnvelopeKind::top_object(shapes::rectangle(to)));
    Node::new(
        NodeId(id),
        NodeKind::Envelope {
            content,
            kind,
            fidelity: 50.0,
            editing: false,
            options: crate::live::EnvelopeOptions::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        },
    )
}

/// The slice of a part of an envelope's contents is where the envelope draws the part, in a group and
/// through a second envelope too.
#[test]
fn a_slice_in_an_envelope_covers_the_part_where_the_envelope_draws_it() {
    let inner = |width: f64| {
        let left = sliced(101, Rect::new(0.0, 0.0, 50.0, 100.0), width);
        let right = Arc::new(Node::group(NodeId(110), vec![sliced(102, Rect::new(50.0, 0.0, 100.0, 100.0), width)]));
        envelope_onto(100, vec![left, right], Rect::new(200.0, 0.0, 400.0, 100.0))
    };
    assert_slices("one", &slices_in(inner(0.0)), &[(101, [200.0, 0.0, 300.0, 100.0]), (102, [300.0, 0.0, 400.0, 100.0])]);
    let outer = envelope_onto(120, vec![Arc::new(inner(0.0))], Rect::new(0.0, 200.0, 100.0, 400.0));
    assert_slices("two", &slices_in(outer), &[(101, [0.0, 200.0, 50.0, 400.0]), (102, [50.0, 200.0, 100.0, 400.0])]);
    let wide = slices_in(inner(10.0));
    assert_eq!(wide.len(), 2);
    for ((id, r), left) in wide.iter().zip([200.0, 300.0]) {
        assert!(
            r.inflate(1e-3, 1e-3).contains_rect(Rect::new(left - 5.0, -5.0, left + 105.0, 105.0)),
            "slice {id} leaves out some of the stroke: {r:?}"
        );
    }
    // With Distort Appearance the envelope makes the stroke twice as wide across, as it does the art.
    let mut bent = inner(10.0);
    if let NodeKind::Envelope { options, .. } = &mut bent.kind {
        *options = crate::live::EnvelopeOptions::NEW;
    }
    let bent = slices_in(bent);
    assert_eq!(bent.len(), 2);
    for ((id, r), left) in bent.iter().zip([200.0, 300.0]) {
        assert!(
            r.inflate(1e-3, 1e-3).contains_rect(Rect::new(left - 10.0, -5.0, left + 110.0, 105.0)),
            "slice {id} leaves out some of the bent stroke: {r:?}"
        );
    }
}

/// Point type `id` with a slice and a character stroke 4 points wide.
fn sliced_type(id: u64) -> Arc<Node> {
    let style = crate::CharStyle { stroke: crate::color::Paint::solid(crate::color::Color::BLACK), stroke_width: 4.0, ..Default::default() };
    let mut n = Node::new(NodeId(id), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(0.0, 0.0), "Ab", style))));
    n.extras_mut().slice = Some(Box::default());
    Arc::new(n)
}

/// An envelope that makes its contents twice as wide widens only the strokes that bend with the art:
/// those of a compound in it, and not those of type, of an envelope that keeps the stroke weight or
/// of a compound shape around it. The strokes reach up to the miter limit.
#[test]
fn a_slice_in_an_envelope_bends_only_the_strokes_that_the_envelope_bends() {
    let square = Rect::new(0.0, 0.0, 100.0, 100.0);
    let bending = crate::live::EnvelopeOptions::NEW;
    let envelope = |content: Arc<Node>, chosen: crate::live::EnvelopeOptions| {
        let mut envelope = envelope_onto(110, vec![content], Rect::new(200.0, 0.0, 400.0, 100.0));
        let NodeKind::Envelope { options, .. } = &mut envelope.kind else { panic!("an envelope") };
        *options = chosen;
        envelope
    };
    let mut compound = Node::new(NodeId(100), NodeKind::Compound { children: vec![sliced(101, square, 0.0)], rule: craft_geom::FillRule::default() });
    compound.appearance = stroked(2.0).into();
    let mut shape = Node::group(NodeId(100), vec![Arc::new(envelope(sliced(101, square, 0.0), bending))]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = stroked(2.0).into();
    let keeps = crate::live::EnvelopeOptions { keep_stroke_weight: true, ..bending };
    for (what, art, want) in [
        ("a compound in it", envelope(Arc::new(compound), bending), [180.0, -10.0, 420.0, 110.0]),
        ("type", envelope(sliced_type(101), bending), [198.0, -2.0, 402.0, 102.0]),
        ("a kept weight", envelope(sliced(101, square, 2.0), keeps), [190.0, -10.0, 410.0, 110.0]),
        ("a compound shape around it", shape, [190.0, -10.0, 410.0, 110.0]),
    ] {
        assert_slices(what, &slices_in(art), &[(101, want)]);
    }
}

/// The slice of a source of a Repeat holds all the copies of that source, and none of it lies past the
/// outline that clips them.
#[test]
fn a_slice_in_a_repeat_covers_the_copies() {
    let repeat = |spec: RepeatSpec| Node::new(NodeId(100), NodeKind::Repeat(spec));
    let two = vec![sliced(101, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0), sliced(102, Rect::new(30.0, 0.0, 40.0, 10.0), 0.0)];
    // Three rows 20 points apart and three columns 50 points apart.
    let grid = slices_in(repeat(RepeatSpec::grid(two.clone(), 10.0, 10.0)));
    assert_slices("grid", &grid, &[(101, [0.0, 0.0, 110.0, 50.0]), (102, [30.0, 0.0, 140.0, 50.0])]);
    // Copies that only move have the strokes as drawn: 2 points past three rows and columns 20 points apart.
    let square = Rect::new(0.0, 0.0, 10.0, 10.0);
    let mut compound = Node::new(NodeId(110), NodeKind::Compound { children: vec![sliced(101, square, 0.0)], rule: craft_geom::FillRule::default() });
    compound.appearance = stroked(4.0).into();
    for (what, source) in [("a stroked path", sliced(101, square, 4.0)), ("a stroked compound", Arc::new(compound))] {
        let got = slices_in(repeat(RepeatSpec::grid(vec![source], 10.0, 10.0)));
        assert_slices(what, &got, &[(101, [-2.0, -2.0, 52.0, 52.0])]);
    }
    // The mirror image across x = 40.
    let mirror = slices_in(repeat(RepeatSpec::mirror(two.clone(), 90.0, 0.0)));
    assert_slices("mirror", &mirror, &[(101, [0.0, 0.0, 80.0, 10.0]), (102, [30.0, 0.0, 50.0, 10.0])]);
    // Across x = 50, the image of the first tile is at 90, and the columns of its grid go right from there.
    let tiles = Node::new(NodeId(110), NodeKind::Repeat(RepeatSpec::grid(two[..1].to_vec(), 10.0, 10.0)));
    let nested = slices_in(repeat(RepeatSpec::mirror(vec![Arc::new(tiles)], 90.0, 0.0)));
    assert_slices("a grid in a mirror", &nested, &[(101, [0.0, 0.0, 140.0, 50.0])]);
    // Four copies round (5, 105), the first 100 points above it.
    let radial = slices_in(repeat(RepeatSpec::radial(two[..1].to_vec(), 4, Some(100.0))));
    assert_slices("radial", &radial, &[(101, [-100.0, 0.0, 110.0, 210.0])]);
    let outline = Rect::new(0.0, 0.0, 95.0, 65.0);
    let boundary = Arc::new(Node::path(NodeId(103), shapes::rectangle(outline), stroked(0.0)));
    let clipped = slices_in(repeat(RepeatSpec::repeater(vec![sliced(101, Rect::new(0.0, 0.0, 10.0, 10.0), 8.0)], boundary)));
    let [(101, r)] = clipped[..] else { panic!("one slice: {clipped:?}") };
    assert!(outline.inflate(1e-6, 1e-6).contains_rect(r), "{r:?} is past the outline");
    assert!(r.width() > 20.0 && r.height() > 20.0, "{r:?} holds one copy only");
}

/// The copies of a Repeater at 100% have the stroke as drawn, 5 points past the art, also where the place
/// of the Repeater rounds the size of its source, which makes their scale differ from 1 in the last digits.
#[test]
fn a_slice_in_a_moved_repeater_keeps_the_stroke_as_drawn() {
    let square = |width: f64| sliced(101, Rect::new(0.0, 0.0, 100.0, 100.0), width);
    let tiles = |width: f64| Arc::new(Node::new(NodeId(110), NodeKind::Repeat(RepeatSpec::grid(vec![square(width)], 10.0, 10.0))));
    for (what, sources) in [("a path", [square(0.0), square(10.0)]), ("a path in a grid", [tiles(0.0), tiles(10.0)])] {
        let [bare, stroke] = sources.map(|source| {
            let boundary = Arc::new(Node::path(NodeId(103), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 200.0)), stroked(0.0)));
            let mut spec = RepeatSpec::repeater(vec![source], boundary);
            let crate::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.content = 100.0;
            grid.clipped = false;
            let mut repeater = Node::new(NodeId(100), NodeKind::Repeat(spec));
            repeater.transform(craft_geom::Affine::translate((33.3, 0.0)), false);
            slices_in(repeater)
        });
        let [(101, r)] = bare[..] else { panic!("{what}: one slice: {bare:?}") };
        assert_slices(what, &stroke, &[(101, [r.x0 - 5.0, r.y0 - 5.0, r.x1 + 5.0, r.y1 + 5.0])]);
    }
}

/// The copies of a Repeater that samples colors are solid, so a slice of art with a contour gradient leaves
/// out what the gradient paints past the outline. It is the slice of the same art in black, for copies as
/// large as their source and for smaller ones.
#[test]
fn a_slice_in_a_repeater_that_samples_colors_leaves_out_the_paint_it_replaces() {
    use crate::color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let ramp = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let contour = Some(ContourGradient { distance: 20.0, direction: ContourDirection::Outward, ..Default::default() });
    let halo = Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(ramp) }));
    let square = Rect::new(0.0, 0.0, 100.0, 100.0);
    let path = |fill: &Paint| {
        let mut n = Node::clone(&sliced(101, square, 0.0));
        n.appearance = Appearance::basic(fill.clone(), Paint::None, 0.0).into();
        n
    };
    let compound = |fill: &Paint| {
        let children = vec![sliced(101, square, 0.0)];
        let mut n = Node::new(NodeId(110), NodeKind::Compound { children, rule: craft_geom::FillRule::default() });
        n.appearance = Appearance::basic(fill.clone(), Paint::None, 0.0).into();
        n
    };
    let slice = |source: Node, content: f64, samples: bool| {
        let boundary = Arc::new(Node::path(NodeId(103), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 200.0)), stroked(0.0)));
        let mut spec = RepeatSpec::repeater(vec![Arc::new(source)], boundary);
        let crate::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.content = content;
        grid.clipped = false;
        if samples {
            grid.backdrop.colorizer = crate::repeater::BackdropMode::BackdropContent;
        }
        let slices = slices_in(Node::new(NodeId(100), NodeKind::Repeat(spec)));
        let [(101, r)] = slices[..] else { panic!("one slice: {slices:?}") };
        r
    };
    for content in [100.0, 50.0] {
        for (what, [with_halo, black]) in
            [("a path", [&halo, &Paint::solid(Color::BLACK)].map(path)), ("a compound", [&halo, &Paint::solid(Color::BLACK)].map(compound))]
        {
            let want = slice(black, content, true);
            let own = slice(with_halo.clone(), content, false);
            assert!(own.width() > want.width() + 10.0, "{what} at {content}%: its own paint reaches past the outline: {own:?}, {want:?}");
            let sampled = slice(with_halo, content, true);
            assert_slices(&format!("{what} at {content}%"), &[(101, sampled)], &[(101, [want.x0, want.y0, want.x1, want.y1])]);
        }
    }
    // The boundary of a Repeater in the Repeater keeps its own paint.
    let inner = || {
        let source = Arc::new(Node::path(NodeId(104), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), stroked(0.0)));
        let mut spec = RepeatSpec::repeater(vec![source], Arc::new(path(&halo)));
        let crate::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = false;
        Node::new(NodeId(105), NodeKind::Repeat(spec))
    };
    let [own, sampled] = [false, true].map(|samples| slice(inner(), 100.0, samples));
    assert_slices("a boundary", &[(101, sampled)], &[(101, [own.x0, own.y0, own.x1, own.y1])]);
    let black = slice(path(&Paint::solid(Color::BLACK)), 100.0, true);
    assert!(own.height() > black.height() + 10.0, "its paint reaches past the outline: {own:?}, {black:?}");
}

/// The slice of 101 in `source`, in an unclipped Repeater that scales its copies to `content` percent,
/// and the box round the slices that each copy has by itself.
fn slices_of_scaled_copies(source: &Node, content: f64) -> (Vec<(u64, Rect)>, Rect) {
    let boundary = Arc::new(Node::path(NodeId(103), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 30.0)), stroked(0.0)));
    let mut spec = RepeatSpec::repeater(vec![Arc::new(source.clone())], boundary);
    let crate::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.content = content;
    grid.clipped = false;
    let alone = spec
        .transforms(None)
        .into_iter()
        .map(|transform| {
            assert!((transform.as_coeffs()[0] - content / 100.0).abs() < 1e-3, "{transform:?}");
            let mut copy = source.clone();
            copy.transform(transform, false);
            slices_in(copy)[0].1
        })
        .reduce(|a, b| a.union(b))
        .unwrap();
    (slices_in(Node::new(NodeId(100), NodeKind::Repeat(spec))), alone)
}

/// A zigzag of more anchors than the copies measured for one slice may have, as wide and high as `r`.
fn dense_path(id: u64, r: Rect) -> Arc<Node> {
    let last = 1 << 14;
    let mut path = BezPath::new();
    path.move_to(r.origin());
    for i in 1..=last {
        path.line_to((r.x0 + r.width() * f64::from(i) / f64::from(last), if i % 2 == 0 { r.y0 } else { r.y1 }));
    }
    let n = Node::path(NodeId(id), PathData::from_bezpath(&path), stroked(0.0));
    assert!(n.own_anchors() > 1 << 14);
    Arc::new(n)
}

/// A bent stroke keeps its width in a smaller copy, however much the envelope enlarges it, also when
/// there is too much art to measure each copy.
#[test]
fn a_slice_keeps_the_bent_stroke_in_smaller_repeater_copies() {
    let square = Rect::new(0.0, 0.0, 10.0, 10.0);
    for (what, content, to) in [
        ("measured copies", vec![sliced(101, square, 4.0)], square),
        ("dense copies", vec![sliced(101, square, 4.0), dense_path(102, square)], Rect::new(0.0, 0.0, 20.0, 10.0)),
    ] {
        let mut envelope = envelope_onto(110, content, to);
        let NodeKind::Envelope { options, .. } = &mut envelope.kind else { panic!("an envelope") };
        *options = crate::live::EnvelopeOptions::NEW;
        let (got, alone) = slices_of_scaled_copies(&envelope, 50.0);
        assert_slices(what, &got, &[(101, [alone.x0, alone.y0, alone.x1, alone.y1])]);
    }
}

/// A larger copy of type has a wider character stroke.
#[test]
fn a_slice_of_type_holds_the_wider_stroke_of_larger_repeater_copies() {
    let (got, alone) = slices_of_scaled_copies(&sliced_type(101), 200.0);
    let [(101, r)] = got[..] else { panic!("one slice: {got:?}") };
    assert!(r.inflate(1e-3, 1e-3).contains_rect(alone), "{r:?} leaves out some of the copies in {alone:?}");
}

#[test]
fn a_slice_in_a_distorted_repeater_uses_the_whole_repeat_box() {
    let outline = Rect::new(0.0, 0.0, 10.0, 10.0);
    let near = sliced(101, outline, 0.0);
    let far = sliced(102, Rect::new(200.0, 0.0, 210.0, 10.0), 0.0);
    let boundary = Arc::new(Node::path(NodeId(103), shapes::rectangle(outline), stroked(0.0)));
    let mut spec = RepeatSpec::repeater(vec![Arc::new(Node::group(NodeId(110), vec![near, far]))], boundary);
    let crate::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    grid.boundary_distortion = Some(Box::new(crate::repeater::BoundaryDistortion {
        outline: None,
        effects: vec![crate::Effect { id: "distort.twist".into(), params: serde_json::json!({"angle": 30}), visible: true }],
    }));
    let got = slices_in(Node::new(NodeId(100), NodeKind::Repeat(spec)));
    assert_eq!(got, vec![(101, outline), (102, outline)]);
}

/// A radial slice follows the thin path in each copy's axes.
#[test]
fn a_slice_in_a_radial_repeat_measures_the_turned_path() {
    let path = BezPath::from_svg("M 0 0 L 40 40 L 40 41 L 0 1 Z").unwrap();
    let mut n = Node::path(NodeId(101), PathData::from_bezpath(&path), stroked(0.0));
    n.extras_mut().slice = Some(Box::default());
    let spec = RepeatSpec::radial(vec![Arc::new(n)], 3, Some(100.0));
    let copies = spec.expand(None);
    assert_eq!(copies.len(), 3);
    let want = copies.iter().filter_map(Node::geometric_bounds).reduce(|a, b| a.union(b)).unwrap();
    let got = slices_in(Node::new(NodeId(100), NodeKind::Repeat(spec)));
    assert_slices("radial path", &got, &[(101, [want.x0, want.y0, want.x1, want.y1])]);
}

/// A dense grid source exceeds the slice's copy budget, and its slice still covers the mirrored grid.
#[test]
fn a_slice_in_a_dense_mirrored_grid_covers_the_relaid_copies() {
    let anchors = (1 << 14) + 1;
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    for i in 1..anchors {
        path.line_to((f64::from(i) / 1024.0, f64::from(i % 2)));
    }
    let mut n = Node::path(NodeId(101), PathData::from_bezpath(&path), stroked(0.0));
    assert!(n.own_anchors() > 1 << 14);
    n.extras_mut().slice = Some(Box::default());
    let grid = Node::new(NodeId(110), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(n)], 10.0, 10.0)));
    let spec = RepeatSpec::mirror(vec![Arc::new(grid)], 90.0, 0.0);
    let copies = spec.expand(None);
    assert_eq!(copies.len(), 2);
    let want = copies
        .iter()
        .flat_map(|copy| {
            let NodeKind::Repeat(grid) = &copy.children().unwrap()[0].kind else { panic!("a Grid") };
            let tiles = grid.expand(None);
            assert_eq!(tiles.len(), 9);
            tiles
        })
        .filter_map(|tile| tile.geometric_bounds())
        .reduce(|a, b| a.union(b))
        .unwrap();
    let got = slices_in(Node::new(NodeId(100), NodeKind::Repeat(spec)));
    let [(101, r)] = got[..] else { panic!("one slice: {got:?}") };
    assert!(r.inflate(1e-6, 1e-6).contains_rect(want), "{r:?} leaves out some of the copies in {want:?}");
}

/// The slice of an object in a clipped Repeater holds the parts of its copies that show in the outline,
/// and an object with no such part has no slice.
#[test]
fn a_slice_in_a_clipped_repeater_leaves_out_the_copies_that_do_not_show() {
    for (far, outline) in
        [(200.0, Rect::new(0.0, 0.0, 10.0, 10.0)), (200.0, Rect::new(95.0, 0.0, 115.0, 10.0)), (30.0, Rect::new(3.0, 4.0, 150.0, 90.0))]
    {
        let pair = vec![sliced(101, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0), sliced(102, Rect::new(far, 0.0, far + 10.0, 10.0), 0.0)];
        let boundary = Arc::new(Node::path(NodeId(103), shapes::rectangle(outline), stroked(0.0)));
        let spec = RepeatSpec::repeater(vec![Arc::new(Node::group(NodeId(110), pair))], boundary);
        let mut want: Vec<(u64, Option<Rect>)> = vec![(101, None), (102, None)];
        for art in spec.expand(None) {
            art.walk(&mut |n| {
                // Each copy of the group.
                let Some(copy) = n.children().filter(|c| c.len() == 2 && c.iter().all(|c| matches!(c.kind, NodeKind::Path { .. }))) else { return };
                for ((_, shown), member) in want.iter_mut().zip(copy) {
                    let b = member.geometric_bounds().expect("a square").intersect(outline);
                    if valid_rect(b) {
                        *shown = Some(shown.map_or(b, |shown| shown.union(b)));
                    }
                }
            });
        }
        let want: Vec<(u64, [f64; 4])> = want.into_iter().filter_map(|(id, r)| r.map(|r| (id, [r.x0, r.y0, r.x1, r.y1]))).collect();
        let got = slices_in(Node::new(NodeId(100), NodeKind::Repeat(spec)));
        assert_slices(&format!("{far}, {outline:?}"), &got, &want);
    }
}

#[test]
fn a_hidden_or_template_layer_has_no_slice_area() {
    let mut d = Document::new(300.0, 200.0);
    let l = layer(&mut d, None);
    let sub = layer(&mut d, Some(l));
    rect_in(&mut d, sub, Rect::new(100.0, 50.0, 120.0, 70.0));
    d.node_mut(sub).unwrap().extras_mut().slice = Some(Box::default());
    let shown = Rect::new(100.0, 50.0, 120.0, 70.0);
    assert_eq!(d.slice_bounds(sub), Some(shown));
    // The layer itself, then the layer it is in.
    for id in [sub, l] {
        d.node_mut(id).unwrap().visible = false;
        assert_eq!((d.slice_bounds(sub), d.object_slices()), (None, vec![]));
        d.node_mut(id).unwrap().visible = true;
        set_template(&mut d, id, true);
        assert_eq!((d.slice_bounds(sub), d.object_slices()), (None, vec![]));
        set_template(&mut d, id, false);
        assert_eq!((d.slice_bounds(sub), d.object_slices()), (Some(shown), vec![(sub, shown)]));
    }
}

#[test]
fn clip_to_artboard_clips_slices_and_off_covers_the_art() {
    let mut d = Document::new(100.0, 100.0);
    let s = user(&mut d, Rect::new(50.0, 50.0, 150.0, 150.0));
    let layout = |d: &Document| d.slice_layout(Document::art_bounds);
    let own = |d: &Document| layout(d).into_iter().find(|a| a.id == Some(s)).unwrap().rect;
    assert_eq!(own(&d), Rect::new(50.0, 50.0, 100.0, 100.0));
    let lay = layout(&d);
    let autos: Vec<Rect> = lay.iter().filter(|a| a.source == SliceSource::Auto).map(|a| a.rect).collect();
    assert_eq!(autos.iter().map(|r| r.area()).sum::<f64>(), 100.0 * 100.0 - 50.0 * 50.0);
    d.slices_clip_to_artboard = false;
    assert_eq!(own(&d), Rect::new(50.0, 50.0, 150.0, 150.0));
    // The region is now the slice itself (no art): nothing left for auto slices.
    assert_eq!(layout(&d).len(), 1);
    rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0));
    let total: f64 = layout(&d).iter().map(|a| a.rect.area()).sum();
    assert_eq!(total, 150.0 * 150.0);
    // The region is as large as the art the caller measures. The slice stays where it is.
    let wide = d.slice_layout(|_| Some(Rect::new(-50.0, 0.0, 20.0, 20.0)));
    assert_eq!(wide.iter().map(|a| a.rect.area()).sum::<f64>(), 200.0 * 150.0);
    assert_eq!(wide.iter().find(|a| a.id == Some(s)).unwrap().rect, own(&d));
}

#[test]
fn slices_survive_a_native_round_trip_and_old_files_load() {
    let mut d = Document::new(100.0, 100.0);
    let a = rect(&mut d, Rect::new(10.0, 10.0, 20.0, 20.0));
    d.node_mut(a).unwrap().extras_mut().slice =
        Some(Box::new(SliceOptions { kind: crate::SliceKind::NoImage, text: "<b>hi</b>".into(), ..Default::default() }));
    let s = user(&mut d, Rect::new(30.0, 30.0, 60.0, 60.0));
    d.slice_mut(s).unwrap().options.url = "https://example.com".into();
    d.slices_clip_to_artboard = false;
    let json = serde_json::to_string(&d).unwrap();
    let back: Document = serde_json::from_str(&json).unwrap();
    assert_eq!(back.slices, d.slices);
    assert_eq!(back.node(a).unwrap().extras().slice, d.node(a).unwrap().extras().slice);
    assert!(!back.slices_clip_to_artboard);
    // A document without slices writes none of the new keys (older readers see what they knew).
    let plain = serde_json::to_string(&Document::new(10.0, 10.0)).unwrap();
    assert!(!plain.contains("slice"), "{plain}");
    let old: Document = serde_json::from_str(&plain).unwrap();
    assert!(old.slices.is_empty() && old.slices_clip_to_artboard);
}

#[test]
fn auto_slices_fill_around_a_slice_in_rows() {
    let autos = auto_slices(Rect::new(0.0, 0.0, 90.0, 90.0), &[Rect::new(30.0, 30.0, 60.0, 60.0)]);
    let mut got: Vec<(f64, f64, f64, f64)> = autos.iter().map(|r| (r.x0, r.y0, r.x1, r.y1)).collect();
    got.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    assert_eq!(got, [(0.0, 0.0, 90.0, 30.0), (0.0, 30.0, 30.0, 60.0), (60.0, 30.0, 90.0, 60.0), (0.0, 60.0, 90.0, 90.0)]);
    // Spans that continue down one column merge.
    let autos = auto_slices(Rect::new(0.0, 0.0, 90.0, 90.0), &[Rect::new(30.0, 0.0, 60.0, 40.0), Rect::new(30.0, 40.0, 60.0, 90.0)]);
    assert_eq!(autos.len(), 2, "{autos:?}");
}

fn arb_rect() -> impl Strategy<Value = Rect> {
    (-20.0..120.0f64, -20.0..120.0f64, 1.0..80.0f64, 1.0..80.0f64).prop_map(|(x, y, w, h)| Rect::new(x, y, x + w, y + h))
}

proptest! {
    /// Auto slices never overlap each other or the slices, and with the slices they cover the
    /// whole region.
    #[test]
    fn auto_slices_cover_without_overlap(cut in prop::collection::vec(arb_rect(), 0..8)) {
        let region = Rect::new(0.0, 0.0, 100.0, 100.0);
        let autos = auto_slices(region, &cut);
        for r in &autos {
            prop_assert!(r.x0 >= region.x0 && r.y0 >= region.y0 && r.x1 <= region.x1 && r.y1 <= region.y1, "{r:?} leaves the region");
        }
        // Sample off every edge (edges are at integers plus random fractions; the samples sit at
        // odd 1/8ths, which a random float edge practically never hits).
        for i in 0..50 {
            for j in 0..50 {
                let p = Point::new(i as f64 * 2.0 + 0.125 * 7.0, j as f64 * 2.0 + 0.125 * 3.0);
                let in_cut = holders(&cut, p) > 0;
                let in_auto = holders(&autos, p);
                prop_assert!(in_auto <= 1, "{p:?} in {in_auto} auto slices");
                prop_assert!(in_cut != (in_auto == 1), "{p:?}: in a slice {in_cut}, in an auto slice {in_auto}");
            }
        }
    }
}

/// Many columns of cuts that start and end at different heights leave many spans that continue
/// from one band to the next: each is matched to the slice above it by its left edge, and the
/// slices still cover exactly what the cuts leave.
#[test]
fn auto_slices_match_many_continuing_spans() {
    let n = 1500;
    let cut: Vec<Rect> = (0..n).map(|i| Rect::new(4.0 * i as f64 + 1.0, i as f64, 4.0 * i as f64 + 2.0, i as f64 + 600.0)).collect();
    let region = Rect::new(0.0, 0.0, 4.0 * n as f64, n as f64 + 600.0);
    let autos = auto_slices(region, &cut);
    assert!(!autos.is_empty() && autos.len() < 10_000, "{}", autos.len());
    let area = |r: &Rect| r.width() * r.height();
    let covered: f64 = autos.iter().map(area).sum::<f64>() + cut.iter().map(area).sum::<f64>();
    assert!((covered - area(&region)).abs() < 1e-3, "{covered} of {}", area(&region));
}

#[test]
fn continued_spans_only_count_once_against_the_slice_limit() {
    // 999 columns in ten rows. A cut inside an existing strip divides the last
    // row into two bands with the same spans, all of which must continue.
    let mut cuts: Vec<_> = (1..999).map(|i| Rect::new(2.0 * i as f64 - 1.0, 0.0, 2.0 * i as f64, 20.0)).collect();
    cuts.extend((1..10).map(|i| Rect::new(0.0, 2.0 * i as f64 - 1.0, 1997.0, 2.0 * i as f64)));
    cuts.push(Rect::new(1.0, 19.0, 2.0, 20.0));
    let slices = auto_slices(Rect::new(0.0, 0.0, 1997.0, 20.0), &cuts);
    assert_eq!(slices.len(), 9990);
    assert_eq!(slices.iter().filter(|r| r.y1 == 20.0).count(), 999);
    // The shortened last column starts another slice after all earlier spans continued.
    cuts.push(Rect::new(1996.5, 19.0, 1997.0, 20.0));
    let split = auto_slices(Rect::new(0.0, 0.0, 1997.0, 20.0), &cuts);
    assert_eq!(split.len(), 9991);
    assert!(split.contains(&Rect::new(1996.0, 19.0, 1996.5, 20.0)));
}

#[test]
fn a_grid_covers_the_region_until_the_band_that_fills_the_slice_limit() {
    let region = Rect::new(0.0, 0.0, 201.0, 201.0);
    let mut cuts: Vec<_> = (0..100).map(|i| Rect::new(f64::from(2 * i + 1), 0.0, f64::from(2 * i + 2), 201.0)).collect();
    cuts.extend((0..98).map(|i| Rect::new(0.0, f64::from(2 * i + 1), 201.0, f64::from(2 * i + 2))));
    cuts.push(Rect::new(1.25, 197.0, 1.75, 198.0));
    let slices = auto_slices(region, &cuts);
    assert_eq!(slices.len(), 9999);
    assert_eq!(slices.iter().map(|r| r.area()).sum::<f64>(), (201.0 - 100.0) * (201.0 - 98.0));

    // The shorter last column starts the final slice in the band that ends at 198.
    cuts.push(Rect::new(200.5, 197.0, 201.0, 198.0));
    let slices = auto_slices(region, &cuts);
    assert_eq!(slices.len(), 10_000);
    assert!(slices.iter().all(|r| r.y1 <= 198.0));
}
