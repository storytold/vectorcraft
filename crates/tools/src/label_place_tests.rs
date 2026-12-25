//! In a view turned with Rotate View, a tool's measurement label stays right of and below the pointer
//! (or the box it measures) on screen, as in a view that is not turned.

use craft_geom::{PathData, Point, Rect, SubPath, shapes};
use vectorcraft_doc::{Appearance, Document, Node, Selection, Slice};

use crate::select::past_box;
use crate::testutil::{check_label_beside_box, check_label_beside_point, cx, doc_with_rect, paint, turned_view};
use crate::{Mods, PointerEvent, PointerKind, Tool, ToolContext, create};

fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
    PointerEvent::new(kind, x, y)
}

/// A press at `from` and a drag to `to`.
fn drag(from: (f64, f64), to: (f64, f64)) -> [PointerEvent; 2] {
    [ev(PointerKind::Down, from.0, from.1), ev(PointerKind::Drag, to.0, to.1)]
}

/// Tool `id` after `events` in `c`.
fn after(id: &str, events: &[PointerEvent], c: &ToolContext) -> Box<dyn Tool> {
    let mut t = create(id);
    for e in events {
        t.pointer(c, e);
    }
    t
}

/// The label of tool `id` after `events` belongs to the pointer's last place.
fn check_beside_pointer(what: &str, id: &str, c: &ToolContext, events: &[PointerEvent]) {
    let pointer = events[events.len() - 1].pos;
    check_label_beside_point(what, c, |c| (after(id, events, c), pointer));
}

/// A document holding only `path`.
fn doc_with(path: PathData) -> Document {
    let mut d = Document::new(500.0, 500.0);
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::path(id, path, Appearance::default_art())).unwrap();
    d
}

#[test]
fn a_drawing_or_measuring_drags_label_stays_beside_the_pointer_in_a_turned_view() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    for id in ["box3d", "parametricShape", "blobBrush", "measure", "measureInspect"] {
        check_beside_pointer(id, id, &c, &drag((300.0, 300.0), (380.0, 340.0)));
    }
    // Off the artboard, so that the drag draws a new one.
    check_beside_pointer("a new artboard", "artboard", &c, &drag((900.0, 300.0), (1000.0, 400.0)));
}

#[test]
fn a_hovers_label_stays_beside_the_pointer_in_a_turned_view() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    check_beside_pointer("the position before a circle", "circle", &c, &[ev(PointerKind::Move, 300.0, 340.0)]);
    let on_side = ev(PointerKind::Move, 130.0, 100.0);
    check_beside_pointer("a path's readouts", "measureInspect", &c, &[on_side]);
    check_beside_pointer("a side's length", "dimension", &c, &[on_side]);
    let alt = Mods { alt: true, ..Mods::default() };
    check_beside_pointer("an object's size", "dimension", &c, &[on_side.with_mods(alt)]);
    // The pointer is on the circle, where the radius line ends.
    let d = doc_with(shapes::ellipse(Rect::new(100.0, 100.0, 300.0, 300.0)));
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    check_beside_pointer("a curve's radius", "curvatureCircle", &c, &[ev(PointerKind::Move, 300.0, 200.0)]);
}

#[test]
fn a_transforms_label_stays_beside_the_pointer_in_a_turned_view() {
    let (d, id) = doc_with_rect();
    let (mut s, p) = (Selection::default(), paint());
    s.set([id]);
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    for id in ["freeTransform", "rotate"] {
        check_beside_pointer(id, id, &c, &drag((200.0, 200.0), (170.0, 240.0)));
    }
    check_beside_pointer("reshape", "reshape", &c, &drag((100.0, 150.0), (130.0, 150.0)));
}

/// The Extend Path tool's label belongs to the end the drag took hold of.
#[test]
fn an_extended_ends_label_stays_beside_the_end_in_a_turned_view() {
    let end = Point::new(200.0, 100.0);
    let d = doc_with(PathData::single(SubPath::polyline(&[Point::new(100.0, 100.0), end], false)));
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let events = drag((200.0, 100.0), (240.0, 100.0));
    check_label_beside_point("extendPath", &c, |c| (after("extendPath", &events, c), end));
}

/// In a view turned 135° a box's top corners show equally far right and down, and rounding differs
/// with the size: the label stays by one of them as the box is resized.
#[test]
fn a_boxs_label_keeps_to_one_corner_while_it_is_resized() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { screen: turned_view(135.0), ..cx(&d, &s, &p) };
    let label = |step: f64| past_box(&c, Rect::new(0.0, 0.0, 500.0 + 1.37 * step, 500.0 + 0.91 * step));
    let first = label(0.0);
    for step in 1..12 {
        let at = label(f64::from(step));
        assert!(at.distance(first) < 0.01, "step {step}: {at:?}, not {first:?}");
    }
}

#[test]
fn a_slices_and_an_artboards_label_stay_outside_their_box_in_a_turned_view() {
    let (mut d, _) = doc_with_rect();
    let (slice, r) = (d.alloc_id(), Rect::new(10.0, 10.0, 60.0, 40.0));
    d.slices.push(Slice { id: slice, rect: r, options: Default::default() });
    let p = paint();
    let mut s = Selection::default();
    s.set_slices([slice]);
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let resize = drag((60.0, 40.0), (80.0, 50.0));
    check_label_beside_box("a slice's resize", &c, r, |c| after("sliceSelection", &resize, c));
    let moved = drag((20.0, 20.0), (30.0, 25.0));
    check_label_beside_box("a slice's move", &c, r, |c| after("sliceSelection", &moved, c));
    let s = Selection::default();
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let resize = drag((500.0, 500.0), (520.0, 520.0));
    check_label_beside_box("an artboard's resize", &c, d.artboards[0].rect, |c| after("artboard", &resize, c));
}
