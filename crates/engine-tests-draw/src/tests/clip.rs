//! Clipping sets with any clip shape (M3.26): Make Clipping Mask takes a compound path or text on
//! top and Release gives it back; compound holes, even-odd fills, text outlines and imported
//! multi-shape clip paths clip on screen, and the SVG and PDF output clip the same way.

use craft_geom::Rect;
use serde_json::json;
use vectorcraft_doc::{Appearance, Node};
use vectorcraft_render::Rendered;

use crate::*;

pub(crate) use vectorcraft_engine_test_support::clip::{id_of, render, select, session};

fn ellipse(s: &mut Session, x: f64, w: f64) -> NodeId {
    id_of(&s.execute("shape.ellipse", &json!({"x": x, "y": x, "width": w, "height": w})).unwrap())
}

pub(crate) fn opaque(r: &Rendered, x: u32, y: u32) -> bool {
    r.pixel(x, y)[3] > 128
}

/// The document exported as `format` and opened again, rendered.
fn reopened(s: &mut Session, format: &str) -> Rendered {
    let data = s.execute("document.export", &json!({"format": format, "preserveEditing": false})).unwrap()["dataBase64"].clone();
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": format!("clip.{format}"), "dataBase64": data})).unwrap();
    render(&o)
}

/// The same probes are opaque on screen and in the SVG and PDF output.
pub(crate) fn assert_outputs_agree(s: &mut Session, probes: &[(u32, u32)]) {
    let screen = render(s);
    for format in ["svg", "pdf"] {
        let out = reopened(s, format);
        for &(x, y) in probes {
            assert_eq!(opaque(&out, x, y), opaque(&screen, x, y), "{format} at ({x}, {y})");
        }
    }
}

/// The leaf a click at (`x`, `y`) hits.
pub(crate) fn hit(s: &Session, x: f64, y: f64) -> Option<NodeId> {
    vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, craft_geom::Point::new(x, y), Default::default()).map(|h| h.leaf)
}

/// Art under the whole artboard, then a donut (compound path with a real hole) on top.
fn art_and_donut(s: &mut Session) -> (NodeId, NodeId) {
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let (outer, inner) = (ellipse(s, 10.0, 80.0), ellipse(s, 35.0, 30.0));
    select(s, &[inner]);
    s.execute("path.reverse", &json!({})).unwrap();
    select(s, &[outer, inner]);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let donut = s.doc().unwrap().selection.objects[0];
    (art, donut)
}

/// A group with a live Pathfinder effect as the clipping path: the screen, clicks and the SVG and PDF
/// output all clip by what the effect leaves.
#[test]
fn a_clipping_groups_pathfinder_effect_shapes_the_clip_everywhere() {
    let mut s = session();
    let mut rect = |x: f64, y: f64, w: f64, h: f64| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap());
    let art = rect(0.0, 0.0, 100.0, 100.0);
    let (back, front) = (rect(10.0, 10.0, 80.0, 80.0), rect(50.0, 10.0, 40.0, 80.0));
    select(&mut s, &[back, front]);
    let mask = id_of(&s.execute("object.group", &json!({})).unwrap());
    select(&mut s, &[art, mask]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"ids": [mask.0], "effect": "pathfinder.subtract"})).unwrap();
    let r = render(&s);
    assert!(opaque(&r, 30, 50), "the back square less the front one");
    assert!(!opaque(&r, 70, 50), "what the front square takes away");
    assert_eq!((hit(&s, 30.0, 50.0), hit(&s, 70.0, 50.0)), (Some(art), None));
    assert_outputs_agree(&mut s, &[(5, 50), (30, 50), (70, 50), (95, 50)]);
}

/// A clipping path that paints through Vector Halftone clips by its outline in the SVG and PDF output
/// too, not by its dots.
#[test]
fn a_clipping_paths_halftone_dots_do_not_clip_the_output() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap());
    select(&mut s, &[art, mask]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.edit("fill", |d, _| {
        let gray = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.7, 0.7, 0.7));
        d.node_mut(art).unwrap().appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
        d.node_mut(mask).unwrap().appearance.set_fill(gray);
        Ok(())
    })
    .unwrap();
    s.execute("effect.apply", &json!({"ids": [mask.0], "effect": "addon.color.halftone", "params": {"frequency": 5}})).unwrap();
    // Closer together than the dots, whose cells are 14.4 pt wide.
    let probes: Vec<(u32, u32)> = (25..76).step_by(5).flat_map(|x| (25..76).step_by(5).map(move |y| (x, y))).collect();
    assert_eq!(probes.len(), 121);
    let r = render(&s);
    assert!(probes.iter().all(|&(x, y)| opaque(&r, x, y)), "the art fills the clip on the canvas");
    assert_outputs_agree(&mut s, &probes);
    assert_outputs_agree(&mut s, &[(10, 50), (90, 50)]);
}

#[test]
fn compound_clip_keeps_its_hole_and_release_gives_the_compound_back() {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let wire = s.execute("document.node", &json!({"id": g.0})).unwrap();
    let decoded: Node = serde_json::from_value(wire).unwrap();
    assert_eq!(decoded.clipping_path().map(|c| c.id), Some(donut), "the full node round-trips its compound mask");
    let wire = s.execute("document.json", &json!({})).unwrap();
    let decoded: Document = serde_json::from_value(wire).unwrap();
    assert_eq!(decoded.node(g).unwrap().clipping_path().map(|c| c.id), Some(donut), "the full document keeps the same mask identity");
    assert_eq!(child_ids(&s, g), [art, donut], "JSON queries leave the live display order unchanged");
    let d = &s.doc().unwrap().doc;
    let NodeKind::Group { children, clip: true } = &d.node(g).unwrap().kind else { panic!("a clip group") };
    assert_eq!(children[1].id, donut, "on top");
    assert!(matches!(children[1].kind, NodeKind::Compound { .. }) && children[1].appearance.fill_paint().is_none());
    let r = render(&s);
    assert!(opaque(&r, 20, 50), "the ring shows the art");
    assert!(!opaque(&r, 50, 50), "the hole stays transparent");
    assert!(!opaque(&r, 3, 3), "outside the ring");
    assert_outputs_agree(&mut s, &[(20, 50), (50, 50), (3, 3), (80, 50)]);
    // Clicks hit the art only where it shows.
    assert_eq!(hit(&s, 20.0, 50.0), Some(art));
    assert_eq!(hit(&s, 50.0, 50.0), None, "the hole");
    // Release: the clip group goes, the compound path back on top of the art, unpainted.
    select(&mut s, &[g]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    assert_eq!(layer_top(&s), [art, donut]);
    let d = &s.doc().unwrap().doc;
    assert!(matches!(d.node(donut).unwrap().kind, NodeKind::Compound { .. }) && d.node(donut).unwrap().appearance.fill_paint().is_none());
    assert!(opaque(&render(&s), 50, 50), "nothing clips any more");
}

#[test]
fn text_on_top_clips_by_its_glyphs() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    let b = s.doc().unwrap().doc.node(t).unwrap().geometric_bounds().unwrap();
    select(&mut s, &[art, t]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let wire = s.execute("document.json", &json!({})).unwrap();
    let decoded: Document = serde_json::from_value(wire).unwrap();
    assert_eq!(decoded.node(g).unwrap().clipping_path().map(|c| c.id), Some(t), "the full document keeps the type mask");
    assert_eq!(child_ids(&s, g), [art, t], "the live type mask stays on top");
    let d = &s.doc().unwrap().doc;
    let NodeKind::Text(text) = &d.node(t).unwrap().kind else { panic!("still text") };
    assert!(text.runs.iter().all(|r| r.style.fill.is_none() && r.style.stroke.is_none()), "the clipping path loses its paint");
    // Across the middle of the "O": clear, ring, the counter (clear), ring, clear.
    let cy = ((b.y0 + b.y1) / 2.0) as u32;
    let r = render(&s);
    let row: Vec<bool> = (0..100).map(|x| opaque(&r, x, cy)).collect();
    assert_eq!(row.windows(2).filter(|w| w[0] != w[1]).count(), 4, "{row:?}");
    assert!((b.x0 as u32 + 1..b.x1 as u32 + 1).any(|x| opaque(&r, x, cy)), "the ring shows art");
    let probes: Vec<(u32, u32)> = (0..100).step_by(3).map(|x| (x, cy)).collect();
    assert_outputs_agree(&mut s, &probes);
    // Clicks reach the art where the letters show it.
    let [counter, ring] = counter_and_ring(&s.doc().unwrap().doc, t);
    let picks = |s: &Session| [counter, ring].map(|p| hit(s, p.x, p.y));
    assert_eq!(picks(&s), [None, Some(art)]);
    assert!(b.x1 < 95.0, "{b:?}");
    assert_eq!(hit(&s, b.x1 + 3.0, (b.y0 + b.y1) / 2.0), None, "beside the text");
    // An effect that does not reshape it, such as a drop shadow, leaves clicks on its letters.
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": {}, "ids": [t.0], "item": null})).unwrap();
    assert_eq!(picks(&s), [None, Some(art)], "with a drop shadow");
    // Release gives the text back.
    select(&mut s, &[g]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.node(t).unwrap().kind, NodeKind::Text(_)));
}

/// Two points across the middle of the "O" that `t` holds: one in its counter and one on its left stroke.
fn counter_and_ring(d: &Document, t: NodeId) -> [craft_geom::Point; 2] {
    use craft_geom::Shape as _;

    let (outline, rule) = vectorcraft_render::effects::clip_outline(d.node(t).unwrap()).unwrap();
    let r = outline.bounding_box();
    let points = [r.center(), craft_geom::Point::new(r.x0 + 0.04 * r.width(), r.center().y)];
    assert_eq!(points.map(|p| craft_geom::hit::fill_contains(&outline, rule, p)), [false, true], "the letter is a ring in {r:?}");
    points
}

/// Clicks, marquees and the Select Behind list pass the hole of a letter that clips, to what shows there.
/// The selection tools still pick the clipping type on its baseline beside the letters, and Outline view,
/// which draws the clipped art whole, reaches it in the hole.
#[test]
fn clicks_and_marquees_pass_the_hole_of_a_letter_that_clips() {
    use craft_geom::Point;
    use vectorcraft_doc::hit::{HitOptions, hit_test, marquee, objects_at};

    let mut s = session();
    let below = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    let [counter, ring] = counter_and_ring(&s.doc().unwrap().doc, t);
    let mut square = |p: Point| id_of(&s.execute("shape.rectangle", &json!({"x": p.x - 1.0, "y": p.y - 1.0, "width": 2, "height": 2})).unwrap());
    let (hidden, shown) = (square(counter), square(ring));
    s.execute("object.arrange.bringToFront", &json!({"ids": [t.0]})).unwrap();
    select(&mut s, &[hidden, shown, t]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let d = &s.doc().unwrap().doc;

    let leaf = |p: Point, opt: HitOptions| hit_test(d, p, opt).map(|h| h.leaf);
    let selecting = HitOptions { clip_outlines: true, tol: 1.0, ..Default::default() };
    for opt in [HitOptions::default(), selecting] {
        assert_eq!([counter, ring].map(|p| leaf(p, opt)), [Some(below), Some(shown)]);
    }
    let outline = HitOptions { outline: true, ..Default::default() };
    assert_eq!(leaf(Point::new(counter.x + 1.0, counter.y), outline), Some(hidden), "Outline view");
    assert_eq!([counter, ring].map(|p| objects_at(d, p, selecting, None)), [vec![below], vec![g, below]]);

    // The left end of the baseline lies below the round of the letter, outside it.
    let beside = Point::new(ring.x, 80.0);
    assert_eq!([HitOptions { tol: 1.0, ..Default::default() }, selecting].map(|opt| leaf(beside, opt)), [Some(below), Some(t)]);

    let around = |p: Point| marquee(d, Rect::from_center_size(p, (4.0, 4.0)), None, true);
    assert!(!around(counter).contains(&hidden), "{:?}", around(counter));
    assert!(around(ring).contains(&shown), "{:?}", around(ring));
}

/// A marquee and a click can reach clipped art through uncached type on a straight path.
#[test]
fn a_marquee_reaches_letters_outside_an_uncached_type_path() {
    use craft_geom::{BezPath, PathData, Point, Vec2};
    use vectorcraft_doc::hit::{HitOptions, hit_test, marquee};
    use vectorcraft_doc::{CharStyle, NodeKind, TextKind, TextObject};

    let s = session();
    let mut d = (*s.doc().unwrap().doc).clone();
    let mut baseline = BezPath::new();
    baseline.move_to((5.0, 80.0));
    baseline.line_to((145.0, 80.0));
    let mut text = TextObject::point(Point::ZERO, "O", CharStyle { size: 60.0, ..Default::default() });
    text.kind = TextKind::OnPath { path: PathData::from_bezpath(&baseline), start: 0.0, end: None };
    assert!(text.cached_bounds.is_none() && text.letters_box().is_none());
    let id = d.alloc_id();
    let mask = Node::new(id, NodeKind::Text(Box::new(text)));
    let art = d.alloc_id();
    let layer = d.layers[0].id;
    let mut alone = d.clone();
    alone.insert(Some(layer), 0, mask.clone()).unwrap();
    let [hole, ring] = counter_and_ring(&alone, id);
    let around = |p| Rect::from_center_size(p, (1.0, 1.0));
    assert!(!craft_geom::hit::intersects_rect(&PathData::from_bezpath(&baseline), around(ring)));
    // A marquee takes a path by its edges, not by its fill: the art's top edge runs through both points.
    let rect = craft_geom::shapes::rectangle(Rect::new(0.0, hole.y, 150.0, 150.0));
    assert_eq!([hole, ring].map(|p| craft_geom::hit::intersects_rect(&rect, around(p))), [true, true]);
    for grouped in [false, true] {
        let mut d = d.clone();
        let mut clip = mask.clone();
        if grouped {
            clip = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
            clip.extras_mut().clip_pieces = true;
        }
        let clipped = Node::path(art, rect.clone(), Appearance::default_art());
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
        group.set_clips(true);
        d.insert(Some(layer), 0, group).unwrap();

        assert!(marquee(&d, around(ring), None, true).contains(&art), "grouped: {grouped}");
        assert!(!marquee(&d, around(hole), None, true).contains(&art), "grouped: {grouped}");
        // Just below the top edge of the art.
        let clicked = [hole, ring].map(|p| hit_test(&d, p + Vec2::new(0.0, 1.0), HitOptions::default()).map(|h| h.leaf));
        assert_eq!(clicked, [None, Some(art)], "grouped: {grouped}");
    }
}

#[test]
fn the_type_tool_reaches_clipping_type_through_its_hole_and_frame() {
    use craft_geom::Point;
    use vectorcraft_doc::hit::{HitOptions, hit_test, hit_test_passing};

    for area in [false, true] {
        let mut s = session();
        let square = json!({"x": 0, "y": 0, "width": 100, "height": 100});
        let below = id_of(&s.execute("shape.rectangle", &square).unwrap());
        let art = id_of(&s.execute("shape.rectangle", &square).unwrap());
        let mut params = json!({"x": 5, "y": 75, "text": "O", "size": 60});
        if area {
            params["y"] = json!(5);
            params["area"] = json!({"width": 85, "height": 90});
        }
        let t = id_of(&s.execute("text.create", &params).unwrap());
        select(&mut s, &[art, t]);
        let mask = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        let mut d = (*s.doc().unwrap().doc).clone();
        let [hole, ring] = counter_and_ring(&d, t);
        let opt = HitOptions { area_type_interior: true, tol: 0.5, ..Default::default() };
        for pieces in [false, true] {
            if pieces {
                let text = d.remove(t).unwrap();
                let mut group = Node::group(d.alloc_id(), vec![text]);
                group.extras_mut().clip_pieces = true;
                d.insert(Some(mask), 0, group).unwrap();
            }
            let at = |p| hit_test(&d, p, opt).map(|h| (h.leaf, h.ancestry));
            assert_eq!(at(hole), Some((t, d.ancestry(t).unwrap())));
            assert_eq!(at(ring), Some((art, d.ancestry(art).unwrap())));
            if area {
                assert_eq!(at(Point::new(80.0, 80.0)), Some((t, d.ancestry(t).unwrap())));
            }
            assert_eq!(hit_test_passing(&d, hole, opt, &|id| id == t).map(|h| h.leaf), Some(below));
        }
    }
}

/// A stroke of a letter that clips reaches past the letter into its hole, where it takes clicks.
#[test]
fn clicks_pick_the_stroke_of_a_letter_that_clips_in_its_hole() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    let [counter, ring] = counter_and_ring(&s.doc().unwrap().doc, t);
    let (outline, rule) = vectorcraft_render::effects::clip_outline(s.doc().unwrap().doc.node(t).unwrap()).unwrap();
    let filled = |x: f64| craft_geom::hit::fill_contains(&outline, rule, craft_geom::Point::new(x, counter.y));
    let edge = (0..1000).map(|i| ring.x + 0.1 * f64::from(i)).find(|x| !filled(*x)).unwrap();
    select(&mut s, &[art, t]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let near_edge = |s: &Session| {
        let opt = vectorcraft_doc::hit::HitOptions { tol: 0.5, ..Default::default() };
        let p = craft_geom::Point::new(edge + 2.0, counter.y);
        vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, p, opt).map(|h| h.leaf)
    };
    assert_eq!(near_edge(&s), None);
    s.edit("Stroke the letter", |d, _| {
        let Some(NodeKind::Text(text)) = d.node_mut(t).map(|n| &mut n.kind) else { panic!("still text") };
        let style = &mut text.runs[0].style;
        (style.stroke, style.stroke_width) = (vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK), 6.0);
        Ok(())
    })
    .unwrap();
    assert_eq!(near_edge(&s), Some(t), "3 pt of the stroke lie in the hole");
    assert_eq!(hit(&s, counter.x, counter.y), None, "past the stroke");
}

/// The stroke of clipping type is picked where its own or its appearance item's Transform draws it.
#[test]
fn clicks_follow_transforms_of_clipping_type_strokes() {
    use craft_geom::{Point, Shape as _};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::hit::{HitOptions, hit_test};
    use vectorcraft_doc::{AppearanceItem, StrokeLayer};

    for item in [None, Some(0)] {
        let mut s = session();
        let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
        let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
        let (outline, _) = vectorcraft_render::effects::clip_outline(s.doc().unwrap().doc.node(t).unwrap()).unwrap();
        let bounds = outline.bounding_box();
        let original = Point::new(bounds.x0 - 2.0, bounds.center().y);
        let moved = Point::new(original.x + 120.0, original.y);
        select(&mut s, &[art, t]);
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        s.edit("Stroke the type", |d, _| {
            let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 8.0));
            d.node_mut(t).unwrap().appearance = Appearance { items: vec![stroke], ..Default::default() }.into();
            Ok(())
        })
        .unwrap();
        let at = |s: &Session, p| hit_test(&s.doc().unwrap().doc, p, HitOptions { tol: 0.5, ..Default::default() }).map(|h| h.leaf);
        assert_eq!(at(&s, original), Some(t));
        s.execute("effect.apply", &json!({"ids": [t.0], "item": item, "effect": "distort.transform", "params": {"moveH": 120}})).unwrap();
        assert_eq!([original, moved].map(|p| at(&s, p)), [None, Some(t)], "item {item:?}");
    }
}

/// An unstroked run cannot be hit past its letter edge when another run has a stroke.
#[test]
fn clicks_past_clipping_letters_require_stroke_paint_on_that_run() {
    use craft_geom::{Point, Shape as _};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::hit::{HitOptions, hit_test};

    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 75, "text": "OO", "size": 55})).unwrap());
    select(&mut s, &[art, t]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.edit("Stroke the first letter", |d, _| {
        let NodeKind::Text(text) = &mut d.node_mut(t).unwrap().kind else { panic!("still text") };
        let first = text.runs.first_mut().unwrap();
        let mut second = first.clone();
        first.text = "O".into();
        (first.style.stroke, first.style.stroke_width) = (Paint::solid(Color::BLACK), 8.0);
        second.text = "O".into();
        second.style.stroke = Paint::None;
        text.runs.push(second);
        text.cached_bounds = None;
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    let (outline, _) = vectorcraft_render::effects::clip_outline(d.node(t).unwrap()).unwrap();
    let bounds = outline.bounding_box();
    let points = [bounds.x0 - 0.25, bounds.x1 + 0.25].map(|x| {
        (0..=100)
            .map(|i| Point::new(x, bounds.y0 + bounds.height() * f64::from(i) / 100.0))
            .find(|p| craft_geom::hit::stroke_contains(&outline, 0.0, 0.5, *p))
            .unwrap()
    });
    let opt = HitOptions { tol: 1.0, ..Default::default() };
    assert_eq!(points.map(|p| hit_test(d, p, opt).map(|h| h.leaf)), [Some(t), None]);
}

#[test]
fn a_hidden_member_of_a_clipping_group_leaves_clicks_on_the_letters() {
    // The clipping path is a group of an "O" and a hidden rectangle with a Transform effect. The
    // hidden rectangle does not clip, so clicks inside the clip group still count the type by its
    // letters.
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    let b = s.doc().unwrap().doc.node(t).unwrap().geometric_bounds().unwrap();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 10, "height": 10})).unwrap());
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 20}, "ids": [r.0], "item": null})).unwrap();
    select(&mut s, &[art, t]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    // Make Clipping Mask takes no group on top, so the group goes in place of the type.
    let mut d = (*s.doc().unwrap().doc).clone();
    let mut rect = (*d.remove(r).unwrap()).clone();
    rect.visible = false;
    let text = d.remove(t).unwrap();
    let group = vectorcraft_doc::Node::group(d.alloc_id(), vec![text, Arc::new(rect)]);
    d.insert(Some(g), 0, group).unwrap();
    let leaf = |x: f64, y: f64| vectorcraft_doc::hit::hit_test(&d, craft_geom::Point::new(x, y), Default::default()).map(|h| h.leaf);
    let [counter, ring] = counter_and_ring(&d, t);
    assert_eq!([counter, ring].map(|p| leaf(p.x, p.y)), [None, Some(art)]);
    assert_eq!(leaf(b.x1 + 3.0, counter.y), None, "beside the text");
}

#[test]
fn clicks_follow_the_region_a_clipping_paths_effects_give_it() {
    // Art from 10 to 90 pt, clipped by the artboard's left half, which a Transform effect moves
    // 50 pt right: the art shows on the right half, as clicks find it.
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap());
    let clip = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 100})).unwrap());
    select(&mut s, &[art, clip]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 50}, "ids": [clip.0], "item": null})).unwrap();
    let r = render(&s);
    assert!(opaque(&r, 75, 50) && !opaque(&r, 25, 50), "the canvas clips by the moved region");
    assert_eq!(hit(&s, 75.0, 50.0), Some(art), "where the effect moved the clipping path");
    assert_eq!(hit(&s, 25.0, 50.0), None, "the clipping path's own place");
    let d = &s.doc().unwrap().doc;
    let at = |x: f64| vectorcraft_doc::hit::objects_at(d, craft_geom::Point::new(x, 50.0), Default::default(), None);
    assert_eq!(at(75.0), [g]);
    assert!(at(25.0).is_empty());
    // A marquee across the art's edge reaches it within the moved region only.
    let marquee = |x0: f64, x1: f64| vectorcraft_doc::hit::marquee(d, craft_geom::Rect::new(x0, 40.0, x1, 60.0), None, true);
    assert_eq!(marquee(85.0, 95.0), [art], "the right edge, in the moved region");
    assert!(marquee(5.0, 15.0).is_empty(), "the left edge, in the clipping path's own place");

    // The same with a sublayer that clips by its first object.
    let mut d = (**d).clone();
    let members: Vec<_> = d.node(g).unwrap().children().unwrap().to_vec();
    let top = d.layers[0].id;
    d.remove(g).unwrap();
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    if let NodeKind::Layer { children, clip, .. } = &mut sublayer.kind {
        (*children, *clip) = (members, true);
    }
    d.insert(Some(top), 0, sublayer).unwrap();
    let leaf = |x: f64| vectorcraft_doc::hit::hit_test(&d, craft_geom::Point::new(x, 50.0), Default::default()).map(|h| h.leaf);
    assert_eq!(leaf(75.0), Some(art));
    assert_eq!(leaf(25.0), None);
}

#[test]
fn make_refuses_a_top_object_that_cannot_clip() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let (a, b) = (ellipse(&mut s, 10.0, 20.0), ellipse(&mut s, 50.0, 20.0));
    let inner = group_of(&mut s, &[a, b]);
    let c = ellipse(&mut s, 30.0, 20.0);
    let outer = group_of(&mut s, &[inner, c]);
    let before = s.doc().unwrap().doc.clone();
    select(&mut s, &[art, outer]);
    let err = s.execute("object.clippingMask.make", &json!({})).unwrap_err();
    assert!(err.to_string().contains("only paths, compound paths and text"), "a group in the group: {err}");
    assert_eq!(*s.doc().unwrap().doc, *before, "the refused Make leaves the members painted and the document as it was");

    // A group whose members are all hidden has nothing to clip by.
    let hidden = ellipse(&mut s, 60.0, 20.0);
    let lone = group_of(&mut s, &[hidden]);
    select(&mut s, &[hidden]);
    s.execute("object.hide", &json!({})).unwrap();
    select(&mut s, &[art, lone]);
    let err = s.execute("object.clippingMask.make", &json!({})).unwrap_err();
    assert!(err.to_string().contains("needs a visible"), "{err}");

    // A clip group is not a plain group.
    let (p, q) = (ellipse(&mut s, 5.0, 20.0), ellipse(&mut s, 8.0, 20.0));
    select(&mut s, &[p, q]);
    let clip_group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(&mut s, &[art, clip_group]);
    let err = s.execute("object.clippingMask.make", &json!({})).unwrap_err();
    assert!(err.to_string().contains("path, compound path, text object or plain group"), "{err}");
}

/// `ids` grouped by Object › Group.
fn group_of(s: &mut Session, ids: &[NodeId]) -> NodeId {
    select(s, ids);
    id_of(&s.execute("object.group", &json!({})).unwrap())
}

/// The ids of the objects directly in the first layer, bottom first.
fn layer_top(s: &Session) -> Vec<NodeId> {
    let d = &s.doc().unwrap().doc;
    d.layers[0].children().unwrap().iter().map(|n| n.id).collect()
}

/// Art across the artboard under a group of two rectangles 20 pt high at y 40: one from x 10 to
/// 60 and one from x `second` to `second` + 50. Make Clipping Mask runs with the group on top.
fn group_mask(s: &mut Session, second: f64) -> (NodeId, NodeId, [NodeId; 2], NodeId) {
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let rect = |s: &mut Session, x: f64| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 40, "width": 50, "height": 20})).unwrap());
    let members = [rect(s, 10.0), rect(s, second)];
    let mask = group_of(s, &members);
    select(s, &[art, mask]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    (art, mask, members, g)
}

#[test]
fn a_new_group_mask_clips_where_its_members_overlap() {
    let mut s = session();
    // The members overlap from x 40 to 60.
    let (art, mask, members, g) = group_mask(&mut s, 40.0);
    let d = &s.doc().unwrap().doc;
    for m in members {
        assert!(d.node(m).unwrap().appearance.fill_paint().is_none(), "the members lose their paint");
    }
    let r = render(&s);
    assert!(opaque(&r, 50, 50), "the overlap shows the art");
    assert!(!opaque(&r, 20, 50) && !opaque(&r, 80, 50), "each member alone does not");
    assert!(!opaque(&r, 50, 30), "outside both");
    assert_outputs_agree(&mut s, &[(50, 50), (20, 50), (80, 50), (50, 30), (42, 45), (58, 55)]);
    // Clicks and the clip group's box follow the overlap too.
    assert_eq!(hit(&s, 50.0, 50.0), Some(art));
    assert_eq!(hit(&s, 20.0, 50.0), None);
    assert_eq!(hit(&s, 80.0, 50.0), None);
    let b = s.doc().unwrap().doc.node(g).unwrap().geometric_bounds().unwrap();
    let mask_box = s.doc().unwrap().doc.node(mask).unwrap().geometric_bounds().unwrap();
    assert!(b.x0 >= 40.0 - 1e-6 && b.x1 <= 60.0 + 1e-6, "{b:?} lies in the overlap");
    assert!(b.width() < mask_box.width(), "{b:?} is narrower than the group of both members, {mask_box:?}");
    // In outline view, clicks still need the overlap.
    let d = &s.doc().unwrap().doc;
    let outline = vectorcraft_doc::hit::HitOptions { outline: true, ..Default::default() };
    let leaf = |x: f64| vectorcraft_doc::hit::hit_test(d, craft_geom::Point::new(x, 50.0), outline).map(|h| h.leaf);
    assert_eq!(leaf(20.0), None, "outline view, one member only");

    // Without the mark Make sets, the same group clips by the union of its members, as before.
    let mut legacy = (**d).clone();
    if let Some(n) = legacy.node_mut(mask) {
        n.extras_mut().clip_intersect = false;
    }
    let r = vectorcraft_render::Renderer::new().render(&legacy, 100, 100, Affine::IDENTITY, &Default::default());
    assert!(opaque(&r, 20, 50) && opaque(&r, 80, 50) && opaque(&r, 50, 50), "a group without the mark clips by its union");
}

#[test]
fn a_new_group_mask_of_members_that_do_not_overlap_clips_everything_away() {
    let mut s = session();
    // From x 10 to 60 and from x 70 to 120: no overlap.
    let (art, mask, members, g) = group_mask(&mut s, 70.0);
    let r = render(&s);
    for x in [20, 50, 80, 95] {
        assert!(!opaque(&r, x, 50), "nothing shows at x {x}");
    }
    assert_outputs_agree(&mut s, &[(20, 50), (80, 50)]);
    assert_eq!(hit(&s, 20.0, 50.0), None);
    assert_eq!(hit(&s, 80.0, 50.0), None);
    // Release still takes it apart.
    select(&mut s, &[g]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    assert_eq!(layer_top(&s), [art, mask]);
    assert_eq!(child_ids(&s, mask), members);
    assert!(opaque(&render(&s), 50, 50), "nothing clips any more");
}

#[test]
fn a_new_group_mask_of_round_members_whose_boxes_overlap_has_no_bounds_when_they_do_not() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    // Circles of radius 10 at (30, 30) and (45, 45): their boxes share (35, 35)–(40, 40), the
    // circles themselves nothing.
    let circle =
        |s: &mut Session, c: f64| id_of(&s.execute("shape.ellipse", &json!({"x": c - 10.0, "y": c - 10.0, "width": 20, "height": 20})).unwrap());
    let members = [circle(&mut s, 30.0), circle(&mut s, 45.0)];
    let mask = group_of(&mut s, &members);
    select(&mut s, &[art, mask]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert!(!opaque(&render(&s), 37, 37), "nothing shows");
    assert_eq!(s.doc().unwrap().doc.node(g).unwrap().geometric_bounds(), None, "the bounds follow the empty overlap, not the boxes");
    assert_eq!(s.doc().unwrap().doc.node(g).unwrap().visual_bounds(), None);
}

#[test]
fn a_transform_effect_on_a_new_group_mask_copies_the_overlap() {
    let mut s = session();
    // The overlap runs from x 40 to 60; one copy moved 30 pt right runs from 70 to 90.
    let (_, mask, _, _) = group_mask(&mut s, 40.0);
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 30, "copies": 1}, "ids": [mask.0], "item": null})).unwrap();
    let r = render(&s);
    assert!(opaque(&r, 50, 50) && opaque(&r, 80, 50), "the overlap and its copy show");
    assert!(!opaque(&r, 20, 50) && !opaque(&r, 65, 50), "outside both");
    assert_outputs_agree(&mut s, &[(50, 50), (80, 50), (20, 50), (65, 50)]);
}

#[test]
fn a_new_group_mask_with_a_hole_and_a_scaled_member_clips_by_their_overlap() {
    let mut s = session();
    // A donut (ring 10..90 with a hole 35..65) and a band across its middle, scaled to twice its
    // height from y 45..55 to 40..60.
    let (art, donut) = art_and_donut(&mut s);
    let band = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 45, "width": 100, "height": 10})).unwrap());
    select(&mut s, &[band]);
    s.execute("object.scale", &json!({"sx": 100, "sy": 200})).unwrap();
    let mask = group_of(&mut s, &[donut, band]);
    select(&mut s, &[art, mask]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let r = render(&s);
    assert!(opaque(&r, 20, 50) && opaque(&r, 80, 50), "the ring inside the band");
    assert!(!opaque(&r, 50, 50), "the hole stays transparent");
    assert!(!opaque(&r, 50, 20) && !opaque(&r, 50, 80), "the ring outside the band");
    assert!(opaque(&r, 20, 42), "the band was scaled from its centre");
    assert_outputs_agree(&mut s, &[(20, 50), (80, 50), (50, 50), (50, 20), (50, 80), (20, 42)]);
    assert_eq!(hit(&s, 50.0, 50.0), None, "the hole");
    assert_eq!(hit(&s, 20.0, 50.0), Some(art));
}

#[test]
fn release_takes_apart_a_new_clip_group_in_one_undo_step() {
    let mut s = session();
    let (art, mask, members, g) = group_mask(&mut s, 40.0);
    let below = id_of(&s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap());
    select(&mut s, &[below]);
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    assert_eq!(layer_top(&s), [below, g]);
    let made = s.doc().unwrap().doc.clone();
    select(&mut s, &[g]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    // The members take the clip group's place, the group on top of the art as before Make, with
    // their own ids, and become the selection.
    assert_eq!(layer_top(&s), [below, art, mask]);
    assert_eq!(child_ids(&s, mask), members);
    let st = s.doc().unwrap();
    assert!(st.doc.node(g).is_none(), "the clip group is gone");
    assert_eq!(st.selection.objects, [art, mask]);
    let m = st.doc.node(mask).unwrap();
    assert!(matches!(m.kind, NodeKind::Group { clip: false, .. }) && !m.extras().clip_intersect, "the group is a plain group again");
    assert!(opaque(&render(&s), 20, 50), "nothing clips any more");
    // One undo step gives the clip group back, and redo takes it apart again.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *made);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(layer_top(&s), [below, art, mask]);
}

#[test]
fn release_keeps_clip_groups_it_did_not_make_as_plain_groups() {
    // An imported clip group stays a group, as before.
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "clips.svg", "dataBase64": vectorcraft_format::base64_encode(SVG.as_bytes())})).unwrap();
    let mut clips = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if n.clips() {
            clips.push(n.id);
        }
    });
    select(&mut s, &clips);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    for g in &clips {
        assert!(matches!(d.node(*g).unwrap().kind, NodeKind::Group { clip: false, .. }), "imported clip group {g:?} stays a group");
    }

    // A clip group Make made, given an opacity of its own, stays a group too: taking it apart
    // would lose the opacity.
    let mut s = session();
    let (_, mask, _, g) = group_mask(&mut s, 40.0);
    let order = child_ids(&s, g);
    select(&mut s, &[g]);
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    select(&mut s, &[g]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let n = d.node(g).expect("the clip group stays");
    assert!(matches!(n.kind, NodeKind::Group { clip: false, .. }) && (n.opacity - 0.5).abs() < 1e-6);
    assert_eq!(child_ids(&s, g), order, "the released group keeps its member order");
    assert!(!d.node(mask).unwrap().extras().clip_intersect);

    // So does one given a text wrap of its own.
    let mut s = session();
    let (_, _, _, g) = group_mask(&mut s, 40.0);
    select(&mut s, &[g]);
    s.execute("object.textWrap.make", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(g).unwrap().extras().wrap.is_some());
    select(&mut s, &[g]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    let n = s.doc().unwrap().doc.node(g).expect("the clip group with a text wrap stays");
    assert!(matches!(n.kind, NodeKind::Group { clip: false, .. }) && n.extras().wrap.is_some());
}

#[test]
fn a_new_group_mask_and_its_release_survive_saving_and_opening() {
    let mut s = session();
    let (art, mask, _, g) = group_mask(&mut s, 40.0);
    let saved = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap()["dataBase64"].clone();
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "mask.vectorcraft", "dataBase64": saved})).unwrap();
    let r = render(&o);
    assert!(opaque(&r, 50, 50) && !opaque(&r, 20, 50) && !opaque(&r, 80, 50), "the overlap still clips");
    select(&mut o, &[g]);
    o.execute("object.clippingMask.release", &json!({})).unwrap();
    assert_eq!(layer_top(&o), [art, mask], "the reopened clip group is still taken apart");
}

/// An SVG clip path made of several shapes (imported as one multi-subpath clipping path) and an
/// even-odd star clip path.
const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100">
<defs>
  <clipPath id="two"><rect x="0" y="0" width="30" height="40"/><rect x="60" y="0" width="30" height="40"/></clipPath>
  <clipPath id="star"><path clip-rule="evenodd" d="M70 49 L84.7 94.2 L46.2 66.3 L93.8 66.3 L55.3 94.2 Z"/></clipPath>
</defs>
<g clip-path="url(#two)"><rect x="0" y="0" width="100" height="45" fill="#000"/></g>
<g clip-path="url(#star)"><rect x="40" y="45" width="60" height="55" fill="#000"/></g>
</svg>"##;

#[test]
fn imported_multi_shape_and_even_odd_clip_paths_clip() {
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "clips.svg", "dataBase64": vectorcraft_format::base64_encode(SVG.as_bytes())})).unwrap();
    let d = &s.doc().unwrap().doc;
    let mut kinds = vec![];
    d.walk(|n| {
        if let NodeKind::Group { children, clip: true } = &n.kind {
            kinds.push(children[0].kind_label());
        }
    });
    assert_eq!(kinds.len(), 2, "two clip groups");
    let r = render(&s);
    assert!(opaque(&r, 15, 20) && opaque(&r, 75, 20), "inside both shapes of the clip path");
    assert!(!opaque(&r, 45, 20), "between them");
    assert!(!opaque(&r, 15, 43), "below them");
    // The star's arms cross: the centre of the crossing is outside under even-odd.
    assert!(opaque(&r, 70, 56), "an arm");
    assert!(!opaque(&r, 70, 75), "the even-odd centre");
    assert_outputs_agree(&mut s, &[(15, 20), (75, 20), (45, 20), (15, 43), (70, 56), (70, 75)]);
}

/// The children of node `g`, bottom first.
fn child_ids(s: &Session, g: NodeId) -> Vec<NodeId> {
    s.doc().unwrap().doc.children(Some(g)).unwrap().iter().map(|n| n.id).collect()
}

/// The clip group's clipping path, by its mark or place.
fn clips_by(s: &Session, g: NodeId) -> Option<NodeId> {
    s.doc().unwrap().doc.node(g).unwrap().clipping_path().map(|c| c.id)
}

#[test]
fn arranging_inside_a_clip_group_moves_the_art_and_the_clipping_path_and_the_clip_stays() {
    // #3188: Send to Back on clipped art made it the clipping path, and the group showed nothing.
    // Arrange now puts art below the clipping path and the clipping path over the art, and the
    // clip group still clips by the same path.
    let mut s = session();
    let rect =
        |s: &mut Session, x: f64, y: f64, w: f64| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": w})).unwrap());
    let a = rect(&mut s, 0.0, 0.0, 50.0);
    let b = rect(&mut s, 50.0, 50.0, 50.0);
    let clip = ellipse(&mut s, 20.0, 60.0);
    select(&mut s, &[a, b, clip]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert_eq!(child_ids(&s, g), [a, b, clip], "the clipping path on top");
    let send = |s: &mut Session, ids: &[NodeId], cmd: &str| {
        select(s, ids);
        s.execute(cmd, &json!({})).unwrap();
    };

    let clipped = |s: &Session| {
        let r = render(s);
        // Both pieces of art show inside the clip, and nothing outside it.
        opaque(&r, 40, 40) && opaque(&r, 60, 60) && !opaque(&r, 5, 5)
    };
    assert!(clipped(&s));

    send(&mut s, &[b], "object.arrange.sendToBack");
    assert_eq!(child_ids(&s, g), [b, a, clip], "the art goes to the back");
    assert_eq!(clips_by(&s, g), Some(clip));
    assert!(clipped(&s));
    send(&mut s, &[clip], "object.arrange.sendToBack");
    assert_eq!(child_ids(&s, g), [clip, b, a], "the clipping path goes under the art");
    assert_eq!(clips_by(&s, g), Some(clip));
    assert!(clipped(&s));
    send(&mut s, &[clip], "object.arrange.bringForward");
    assert_eq!(child_ids(&s, g), [b, clip, a]);
    send(&mut s, &[a, b], "object.arrange.bringToFront");
    assert_eq!(child_ids(&s, g), [clip, b, a], "several pieces of art keep their order");
    send(&mut s, &[clip, a], "object.arrange.bringToFront");
    assert_eq!(child_ids(&s, g), [b, clip, a], "the clipping path and art move together");
    assert_eq!(clips_by(&s, g), Some(clip));
    assert!(clipped(&s));
}

/// A clip group finds its clipping path by the mark, not by its place: on top of the art, where
/// Make Clipping Mask leaves it and where the first member, the art, would clip by its place, the
/// ring clips the art, on screen, in clicks, in its bounds and in the SVG and PDF output.
#[test]
fn a_marked_clipping_path_clips_wherever_it_sits_in_its_group() {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert_eq!(child_ids(&s, g), [art, donut], "on top");
    let bounds = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds();
    let r = render(&s);
    assert!(opaque(&r, 20, 50), "the ring shows the art");
    assert!(!opaque(&r, 50, 50), "the hole stays transparent");
    assert!(!opaque(&r, 3, 3), "outside the ring");
    assert_eq!(bounds(&s, g), bounds(&s, donut), "the ring's bounds");
    assert_eq!(hit(&s, 20.0, 50.0), Some(art));
    assert_eq!(hit(&s, 50.0, 50.0), None, "the hole");
    // The SVG and PDF drawings, without the native document, which would reopen in their place.
    assert_outputs_agree(&mut s, &[(20, 50), (50, 50), (3, 3), (80, 50)]);
}

/// The donut clip of [`art_and_donut`] shows: the art in the ring, nothing in the hole or outside.
fn shows_the_ring(s: &Session) -> bool {
    let r = render(s);
    opaque(&r, 20, 50) && !opaque(&r, 50, 50) && !opaque(&r, 3, 3)
}

/// The clipping path stays the clipping path wherever it goes among the members of its clip group
/// (the Layers panel's moves), and so does one without a mark, first among the members (as a clip
/// built in code has it), when art goes below it.
#[test]
fn the_clipping_path_stays_the_clipping_path_wherever_it_goes_among_the_members() {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert!(shows_the_ring(&s));
    s.execute("layer.move", &json!({"ids": [donut.0], "target": art.0, "place": "below"})).unwrap();
    assert_eq!(child_ids(&s, g), [donut, art], "under the art");
    assert_eq!(clips_by(&s, g), Some(donut));
    assert!(shows_the_ring(&s));
    s.execute("layer.move", &json!({"ids": [donut.0], "target": art.0, "place": "above"})).unwrap();
    assert_eq!(child_ids(&s, g), [art, donut], "back over it");
    assert!(shows_the_ring(&s));

    // Without its mark, first: the clip clips by its first member.
    s.execute("layer.move", &json!({"ids": [donut.0], "target": art.0, "place": "below"})).unwrap();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(donut).unwrap().set_clipping_path(false);
    assert_eq!(clips_by(&s, g), Some(donut));
    // Art moved below it: it stays the clipping path, now marked.
    s.execute("layer.move", &json!({"ids": [art.0], "target": donut.0, "place": "below"})).unwrap();
    assert_eq!(child_ids(&s, g), [art, donut]);
    assert_eq!(clips_by(&s, g), Some(donut));
    assert!(s.doc().unwrap().doc.node(donut).unwrap().is_clipping_path());
    assert!(shows_the_ring(&s));
}

/// An edit that leaves a mark on other art and none on the clipping path does not change what
/// clips: the clipping path is marked again and the other mark comes off.
#[test]
fn a_mark_left_on_other_art_does_not_make_it_the_clipping_path() {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.edit("Swap the marks", |d, _| {
        d.node_mut(art).unwrap().set_clipping_path(true);
        d.node_mut(donut).unwrap().set_clipping_path(false);
        Ok(())
    })
    .unwrap();
    let marked = |id: NodeId| s.doc().unwrap().doc.node(id).unwrap().is_clipping_path();
    assert_eq!((marked(art), marked(donut)), (false, true));
    assert_eq!(clips_by(&s, g), Some(donut));
    assert!(shows_the_ring(&s));
}

/// An edit that deletes the clipping path and puts new art marked as one in the clip keeps it
/// clipping by the new art.
#[test]
fn new_art_marked_as_the_clipping_path_replaces_a_deleted_one() {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let new = s
        .edit("Replace the clipping path", |d, _| {
            d.remove(donut)?;
            let mut path = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), Appearance::default_art());
            path.set_clipping_path(true);
            let id = path.id;
            d.insert(Some(g), 1, path)?;
            Ok(id)
        })
        .unwrap();
    assert_eq!(clips_by(&s, g), Some(new));
    let r = render(&s);
    assert!(opaque(&r, 50, 50) && !opaque(&r, 20, 50));
}

/// Draw Inside a clip whose clipping path was moved under its art puts new art on top of the art
/// and leaves the clipping path where it is.
#[test]
fn drawing_inside_a_clip_with_its_clipping_path_under_the_art_goes_on_top() {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(&mut s, &[donut]);
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    let drawn = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
    assert_eq!(child_ids(&s, g), [donut, art, drawn]);
    assert_eq!(clips_by(&s, g), Some(donut));
}

/// The ids of the members of object `id` in saved native JSON `v`, in the file's order.
fn saved_members(v: &Value, id: NodeId) -> Vec<u64> {
    fn find(v: &Value, id: u64) -> Option<&Value> {
        match v {
            Value::Object(o) if o.get("id").and_then(Value::as_u64) == Some(id) && o.contains_key("kind") => Some(v),
            Value::Object(o) => o.values().find_map(|c| find(c, id)),
            Value::Array(a) => a.iter().find_map(|c| find(c, id)),
            _ => None,
        }
    }
    fn children(v: &Value) -> Option<&Vec<Value>> {
        let o = v.as_object()?;
        o.get("children").and_then(Value::as_array).or_else(|| o.get("kind").and_then(children))
    }
    children(find(v, id.0).unwrap()).unwrap().iter().map(|c| c["id"].as_u64().unwrap()).collect()
}

/// Make Clipping Mask leaves the clipping path on top of the clip group. A file keeps it first,
/// under the art, wherever it is in the document (a compound path too, whose mark files don't keep),
/// and opening the file puts it back on top, marked: the clip clips as it did. A document opened
/// from another format has its clipping paths on top too.
#[test]
fn the_clipping_path_is_on_top_in_a_document_and_first_in_its_file() {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    let small = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
    select(&mut s, &[donut]);
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    select(&mut s, &[art, small, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert_eq!(child_ids(&s, g), [art, small, donut], "the clipping path stays on top");
    // Moved between the art.
    s.execute("layer.move", &json!({"ids": [donut.0], "target": small.0, "place": "below"})).unwrap();
    assert_eq!(child_ids(&s, g), [art, donut, small]);
    assert!(shows_the_ring(&s));
    let saved: Value = serde_json::from_slice(&vectorcraft_format::save(&s.doc().unwrap().doc, true)).unwrap();
    assert_eq!(saved_members(&saved, g), [donut.0, art.0, small.0], "first in the file");
    assert_eq!(child_ids(&s, g), [art, donut, small], "the document stays as it is");

    // Opened again: on top, marked.
    let data = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap()["dataBase64"].clone();
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "clip.vectorcraft", "dataBase64": data})).unwrap();
    assert_eq!(child_ids(&o, g), [art, small, donut]);
    assert_eq!(clips_by(&o, g), Some(donut));
    assert!(o.doc().unwrap().doc.node(donut).unwrap().is_clipping_path());
    assert!(shows_the_ring(&o));

    // From SVG.
    let data = s.execute("document.export", &json!({"format": "svg"})).unwrap()["dataBase64"].clone();
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "clip.svg", "dataBase64": data})).unwrap();
    let mut clips = vec![];
    o.doc().unwrap().doc.walk(|n| {
        if n.clips() {
            clips.push(n.clone());
        }
    });
    assert!(!clips.is_empty());
    for c in clips {
        let last = c.children().unwrap().len() - 1;
        assert_eq!(c.clipping_path_index(), Some(last), "on top");
        assert!(c.children().unwrap()[last].is_clipping_path(), "marked");
    }
    assert!(shows_the_ring(&o));
}

/// Deleting the clipping path, or moving it out of its clip group (into the layer, or into a group
/// made of it and some of the art inside the clip), releases the clip: no other member becomes the clipping
/// path, and the art shows whole. The path moved out is a plain path, and stays one when it goes
/// back. The same for a clipping layer.
#[test]
fn deleting_the_clipping_path_or_moving_it_out_releases_the_clip() {
    let clips = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().clips();
    let marked = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().is_clipping_path();
    let whole = |s: &Session| {
        let r = render(s);
        opaque(&r, 3, 3) && opaque(&r, 50, 50)
    };
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    let top = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
    select(&mut s, &[donut]);
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    select(&mut s, &[art, top, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert!(clips(&s, g) && !whole(&s));

    // Deleted.
    s.execute("edit.clear", &json!({"ids": [donut.0]})).unwrap();
    assert!(!clips(&s, g), "released");
    assert_eq!(child_ids(&s, g), [art, top]);
    assert!(!marked(&s, art) && !marked(&s, top));
    assert!(whole(&s));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(clips(&s, g) && shows_the_ring(&s));

    // Moved out into the layer, then back in.
    s.execute("layer.move", &json!({"ids": [donut.0], "target": g.0, "place": "above"})).unwrap();
    assert!(!clips(&s, g), "released");
    assert!(!marked(&s, donut), "a plain path");
    assert!(whole(&s));
    s.execute("layer.move", &json!({"ids": [donut.0], "target": g.0, "place": "inside"})).unwrap();
    assert!(!clips(&s, g) && !marked(&s, donut), "back in, still released");
    assert!(whole(&s));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(clips(&s, g) && marked(&s, donut));

    // `node.move` out.
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("node.move", &json!({"id": donut.0, "parent": layer.0})).unwrap();
    assert!(!clips(&s, g) && !marked(&s, donut));
    s.execute("edit.undo", &json!({})).unwrap();

    // Grouped with art inside the clip.
    select(&mut s, &[top, donut]);
    let inner = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(inner), Some(g));
    assert!(!clips(&s, g) && !marked(&s, donut));
    assert!(whole(&s));

    // A clipping layer.
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let clip = id_of(&s.execute("shape.rectangle", &json!({"x": 25, "y": 25, "width": 50, "height": 50})).unwrap());
    s.execute("select.none", &json!({})).unwrap();
    s.execute("layer.clippingMask.toggle", &json!({})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    assert!(clips(&s, layer) && !whole(&s));
    s.execute("edit.clear", &json!({"ids": [clip.0]})).unwrap();
    assert!(!clips(&s, layer), "released");
    assert!(!marked(&s, art));
    assert!(whole(&s));
}

#[test]
fn moving_the_only_mask_out_of_a_layer_with_a_ruler_guide_releases_it() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let mask = ellipse(&mut s, 25.0, 50.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 50})).unwrap();
    s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
    assert_eq!(clips_by(&s, layer), Some(mask));
    let other = id_of(&s.execute("layer.new", &json!({})).unwrap());
    s.execute("node.move", &json!({"id": mask.0, "parent": other.0})).unwrap();
    let d = &s.doc().unwrap().doc;
    let n = d.node(layer).unwrap();
    assert!(matches!(n.kind, NodeKind::Layer { clip: false, .. }), "the stored flag is released");
    let guide = n.children().unwrap()[0].id;
    assert!(d.node(guide).unwrap().is_ruler_guide());
    assert!(!d.node(mask).unwrap().is_clipping_path());
    s.execute("layer.setCurrent", &json!({"id": layer.0})).unwrap();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let d = &s.doc().unwrap().doc;
    assert!(!d.node(layer).unwrap().clips());
    assert_eq!(d.parent_of(art), Some(layer));
    assert!(d.node(guide).unwrap().is_ruler_guide());
    assert!(!d.node(guide).unwrap().is_clipping_path() && !d.node(art).unwrap().is_clipping_path());
    let r = render(&s);
    assert!(opaque(&r, 3, 3) && opaque(&r, 50, 50), "new art shows whole");
}

/// The clipping path wrapped alone inside its clip, in a group or a compound path, gives the
/// wrapper its place: the clip clips by the same shape, on the canvas, in the SVG and PDF output
/// and in its file opened again, and undo gives the path back. Wrapped together with some of the art, it
/// releases the clip ([`deleting_the_clipping_path_or_moving_it_out_releases_the_clip`]).
#[test]
fn the_clipping_path_wrapped_alone_in_a_group_or_a_compound_path_still_clips() {
    let node = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().clone();
    let clipped = |s: &Session| {
        let r = render(s);
        opaque(&r, 50, 50) && !opaque(&r, 3, 3)
    };
    for wrap in ["object.group", "object.compoundPath.make"] {
        let mut s = session();
        let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
        let circle = ellipse(&mut s, 10.0, 80.0);
        select(&mut s, &[art, circle]);
        let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        assert!(clipped(&s));
        select(&mut s, &[circle]);
        let w = id_of(&s.execute(wrap, &json!({})).unwrap());
        assert_eq!(s.doc().unwrap().doc.parent_of(circle), Some(w), "{wrap}");
        assert_eq!(child_ids(&s, g), [art, w], "{wrap}: in the circle's place");
        assert!(node(&s, g).clips(), "{wrap}: the clip stays");
        assert_eq!(clips_by(&s, g), Some(w), "{wrap}");
        assert!(node(&s, w).is_clipping_path() && !node(&s, circle).is_clipping_path(), "{wrap}");
        assert!(clipped(&s), "{wrap}: clipped by the circle");
        assert_eq!(hit(&s, 50.0, 50.0), Some(art), "{wrap}");
        assert_eq!(hit(&s, 3.0, 3.0), None, "{wrap}: clipped away");
        assert_outputs_agree(&mut s, &[(50, 50), (3, 3), (12, 12), (88, 50)]);

        // Opened again: the wrapper, first in the file, is the clipping path on top.
        let data = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap()["dataBase64"].clone();
        let mut o = Session::new();
        o.execute("document.open", &json!({"name": "clip.vectorcraft", "dataBase64": data})).unwrap();
        assert_eq!(child_ids(&o, g), [art, w], "{wrap}: opened again");
        assert_eq!(clips_by(&o, g), Some(w), "{wrap}: opened again");
        assert!(clipped(&o), "{wrap}: opened again");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, g), Some(circle), "{wrap}: undone");
        assert!(node(&s, circle).is_clipping_path() && clipped(&s), "{wrap}: undone");
    }

    // A clipping layer's clipping path, grouped alone.
    let mut s = session();
    id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let circle = ellipse(&mut s, 10.0, 80.0);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("layer.clippingMask.toggle", &json!({})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    assert!(clipped(&s));
    select(&mut s, &[circle]);
    let w = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert!(node(&s, layer).clips(), "the layer still clips");
    assert_eq!(clips_by(&s, layer), Some(w));
    assert!(clipped(&s));
}

/// Two rectangles that reach past a circle over them, colored apart, with the circle painted after it became
/// their clipping path. Returns the clip group and the rectangles and the circle in it, bottom first.
fn painted_clip(s: &mut Session) -> (NodeId, [NodeId; 3]) {
    let mut rect = |x: f64, color: &str| {
        let id = id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 30, "width": 40, "height": 60})).unwrap());
        s.execute("paint.setFill", &json!({"ids": [id.0], "color": color})).unwrap();
        id
    };
    let (left, right) = (rect(5.0, "#ff0000"), rect(50.0, "#0000ff"));
    let circle = ellipse(s, 15.0, 65.0);
    select(s, &[left, right, circle]);
    let clip = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [circle.0], "color": "#ffff00"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [circle.0], "color": "#00ff00"})).unwrap();
    (clip, [left, right, circle])
}

/// Group of the clipping path and all the art it clips makes a clip group of them in their old one,
/// and what shows stays the same (#16985), in one undo step. A hidden member and a guide left out do not count.
#[test]
fn grouping_the_clipping_path_with_all_its_art_keeps_the_clip() {
    for left_out in [false, true] {
        let mut s = session();
        let (clip, members) = painted_clip(&mut s);
        let mut others = vec![];
        if left_out {
            let hidden = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 9, "height": 9})).unwrap());
            // The art covers the guide, whose place in the paint order changes.
            let guide = id_of(&s.execute("shape.rectangle", &json!({"x": 25, "y": 50, "width": 9, "height": 9})).unwrap());
            s.edit("Hidden member and guide", |d, _| {
                d.move_node(hidden, Some(clip), 0)?;
                d.move_node(guide, Some(clip), 1)?;
                d.node_mut(hidden).unwrap().visible = false;
                let NodeKind::Path { guide, .. } = &mut d.node_mut(guide).unwrap().kind else { panic!("still a path") };
                *guide = true;
                Ok(())
            })
            .unwrap();
            others = vec![hidden, guide];
        }
        let before = render(&s);
        assert!(!opaque(&before, 7, 32) && opaque(&before, 30, 50), "clipped at first");
        let steps = s.doc().unwrap().history.undo.len();
        let group = group_of(&mut s, &members);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        assert_eq!(child_ids(&s, group), members);
        assert_eq!(clips_by(&s, group), Some(members[2]));
        assert_eq!(child_ids(&s, clip), [others.as_slice(), &[group]].concat());
        assert_eq!(clips_by(&s, clip), None, "the old clip group is a plain group");
        assert_eq!(render(&s).pixels, before.pixels, "left out: {left_out}");
        assert_outputs_agree(&mut s, &[(7, 32), (30, 50), (88, 88)]);

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, clip), Some(members[2]), "undone");
        assert_eq!(render(&s).pixels, before.pixels, "undone");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(render(&s).pixels, before.pixels, "redone");
        // Ungroup of the plain group around it leaves the new clip group.
        select(&mut s, &[clip]);
        s.execute("object.ungroup", &json!({})).unwrap();
        assert_eq!(clips_by(&s, group), Some(members[2]), "ungrouped");
        assert_eq!(render(&s).pixels, before.pixels, "ungrouped");
    }
}

#[test]
fn grouping_selected_art_in_a_subgroup_keeps_the_clip_when_all_of_it_is_selected() {
    for complete in [false, true] {
        let mut s = session();
        let (clip, [left, right, mask]) = painted_clip(&mut s);
        let subgroup = group_of(&mut s, &[left, right]);
        let before = render(&s);
        assert!(!opaque(&before, 7, 32) && opaque(&before, 30, 50));

        let members = if complete { vec![left, right, mask] } else { vec![left, mask] };
        let group = group_of(&mut s, &members);
        assert_eq!(child_ids(&s, group), members);
        assert_eq!(clips_by(&s, clip), None);
        assert_eq!(clips_by(&s, group), complete.then_some(mask));
        let after = render(&s);
        if complete {
            assert_eq!(after.pixels, before.pixels);
        } else {
            assert_eq!(child_ids(&s, subgroup), [right]);
            assert!(opaque(&after, 7, 32));
        }
    }
}

/// The same for a clipping layer, whose members go in a clip group: the new group, or one in it when art of
/// another layer is grouped too, which stays unclipped.
#[test]
fn grouping_a_clipping_layers_path_with_all_its_art_keeps_the_clip() {
    for with_other in [false, true] {
        let mut s = session();
        let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 60})).unwrap());
        let circle = ellipse(&mut s, 20.0, 60.0);
        s.execute("select.none", &json!({})).unwrap();
        s.execute("layer.clippingMask.toggle", &json!({})).unwrap();
        let layer = s.doc().unwrap().doc.layers[0].id;
        assert_eq!(clips_by(&s, layer), Some(circle));
        s.execute("layer.new", &json!({})).unwrap();
        let other = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 80, "width": 100, "height": 15})).unwrap());
        let before = render(&s);
        assert!(!opaque(&before, 3, 3) && opaque(&before, 50, 50) && opaque(&before, 3, 85));
        let mut ids = vec![art, circle];
        ids.extend(with_other.then_some(other));
        let group = group_of(&mut s, &ids);
        let inner = if with_other { child_ids(&s, group)[0] } else { group };
        assert_eq!((child_ids(&s, inner), clips_by(&s, inner)), (vec![art, circle], Some(circle)), "with other art: {with_other}");
        if with_other {
            assert_eq!((child_ids(&s, group), clips_by(&s, group)), (vec![inner, other], None));
        }
        assert!(matches!(s.doc().unwrap().doc.node(layer).unwrap().kind, NodeKind::Layer { clip: false, .. }));
        assert_eq!(render(&s).pixels, before.pixels, "with other art: {with_other}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, layer), Some(circle), "undone");
    }
}

/// Grouped with objects outside it, a clip group whose members are all selected goes into the new group whole. In
/// a clip group inside another, the members of both are grouped as the inner clip group and the rest of the outer
/// one, which goes on clipping them.
#[test]
fn grouping_a_whole_clip_with_other_objects_keeps_each_clip() {
    let mut s = session();
    let (clip, members) = painted_clip(&mut s);
    let other = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 10})).unwrap());
    let before = render(&s);
    let mut ids = members.to_vec();
    ids.push(other);
    let group = group_of(&mut s, &ids);
    assert_eq!((child_ids(&s, group), clips_by(&s, group)), (vec![clip, other], None));
    assert_eq!((child_ids(&s, clip), clips_by(&s, clip)), (members.to_vec(), Some(members[2])));
    assert_eq!(render(&s).pixels, before.pixels);
    s.execute("edit.undo", &json!({})).unwrap();

    let window = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 100})).unwrap());
    select(&mut s, &[clip, other, window]);
    let outer = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let before = render(&s);
    assert!(opaque(&before, 50, 50) && !opaque(&before, 70, 50) && !opaque(&before, 70, 5));
    ids.push(window);
    let group = group_of(&mut s, &ids);
    assert_eq!((child_ids(&s, group), clips_by(&s, group)), (vec![clip, other, window], Some(window)));
    assert_eq!((child_ids(&s, clip), clips_by(&s, clip)), (members.to_vec(), Some(members[2])));
    assert_eq!((child_ids(&s, outer), clips_by(&s, outer)), (vec![group], None));
    assert_eq!(render(&s).pixels, before.pixels);
}

#[test]
fn grouping_two_sibling_clips_keeps_loose_art_between_them() {
    let mut s = session();
    let (back_clip, back) = painted_clip(&mut s);
    let loose = id_of(&s.execute("shape.rectangle", &json!({"x": 20, "y": 45, "width": 65, "height": 10})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [loose.0], "color": "#ff00ff"})).unwrap();
    let (front_clip, front) = painted_clip(&mut s);
    s.execute("object.move", &json!({"ids": [front_clip.0], "dx": 15, "dy": 10})).unwrap();
    assert_eq!(layer_top(&s), [back_clip, loose, front_clip]);
    let before = render(&s);

    let group = group_of(&mut s, &[back.as_slice(), &[loose], front.as_slice()].concat());
    assert_eq!(child_ids(&s, group), [back_clip, loose, front_clip]);
    assert_eq!(clips_by(&s, group), None);
    for (clip, members) in [(back_clip, back), (front_clip, front)] {
        assert_eq!(child_ids(&s, clip), members);
        assert_eq!(clips_by(&s, clip), Some(members[2]));
    }
    assert_eq!(render(&s).pixels, before.pixels);
}

/// A command that puts one live or generated object in the place of the clipping path alone keeps
/// the clip, which clips by that object.
#[test]
fn one_object_made_of_the_clipping_path_alone_clips_in_its_place() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50"><path d="M0 0H50V50H0Z"/></svg>"#;
    let placed = json!({"name": "square.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes()), "replace": true});
    for (cmd, params) in [
        ("object.envelope.makeWithWarp", json!({})),
        ("object.envelope.makeWithMesh", json!({})),
        ("object.repeat.radial", json!({"instances": 4})),
        ("object.expandBrush", json!({})),
        ("file.place", placed),
    ] {
        let mut s = session();
        let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
        let mut circle = ellipse(&mut s, 30.0, 40.0);
        if cmd == "object.expandBrush" {
            // Brushes go on a compound path that clips, not on a plain clipping path.
            let hole = ellipse(&mut s, 45.0, 10.0);
            select(&mut s, &[circle, hole]);
            circle = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
        }
        select(&mut s, &[art, circle]);
        let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        select(&mut s, &[circle]);
        if cmd == "object.expandBrush" {
            s.execute("brush.apply", &json!({"name": "3 pt. Round"})).unwrap();
        }
        s.execute(cmd, &params).unwrap_or_else(|e| panic!("{cmd}: {e}"));
        let members = child_ids(&s, g);
        assert_eq!((members.len(), members[0]), (2, art), "{cmd}");
        assert_ne!(members[1], circle, "{cmd}: a new object");
        assert_eq!(clips_by(&s, g), Some(members[1]), "{cmd}");
        assert!(s.doc().unwrap().doc.node(members[1]).unwrap().is_clipping_path(), "{cmd}");
        assert!(!opaque(&render(&s), 1, 1), "{cmd}: the corner stays clipped away");
    }
}

/// A clipping path scribbled into a Shaper Group and released again clips throughout, and so do the
/// clip group that Mask makes of an image that clips and the mosaic that takes its place.
#[test]
fn a_released_shaper_group_a_masked_image_and_a_mosaic_clip_in_the_clipping_paths_place() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let circles = [ellipse(&mut s, 10.0, 30.0), ellipse(&mut s, 60.0, 30.0)];
    select(&mut s, &circles);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let mask = s.doc().unwrap().selection.objects[0];
    select(&mut s, &[art, mask]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [mask.0], "color": "#00ff00"})).unwrap();
    let scribble = json!({"points": [[15, 20], [35, 22], [15, 26], [35, 30]], "ids": [mask.0]});
    let shaper = id_of(&s.execute("shaper.scribble", &scribble).unwrap());
    assert_eq!((child_ids(&s, g), clips_by(&s, g)), (vec![art, shaper], Some(shaper)));
    s.execute("shaper.release", &json!({"id": shaper.0})).unwrap();
    assert_eq!((child_ids(&s, g), clips_by(&s, g)), (vec![art, mask], Some(mask)));

    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let square = id_of(&s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 40, "height": 40})).unwrap());
    select(&mut s, &[square]);
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    let image = s.doc().unwrap().selection.objects[0];
    // Make Clipping Mask takes no image, so the clip group an image clips is built directly.
    let g = s
        .edit("Clip by the image", |d, _| {
            let members: Vec<_> = [art, image].map(|id| d.node(id).unwrap().clone()).into_iter().map(Arc::new).collect();
            let mut clip = Node::group(d.alloc_id(), members);
            Arc::make_mut(&mut clip.children_mut().unwrap()[1]).set_clipping_path(true);
            clip.set_clips(true);
            d.remove(art)?;
            d.remove(image)?;
            Ok(d.insert(d.default_layer(), usize::MAX, clip)?)
        })
        .unwrap();
    assert_eq!((child_ids(&s, g), clips_by(&s, g)), (vec![art, image], Some(image)));
    select(&mut s, &[image]);
    // Mask puts the image in a clip group of its own, which clips in its place.
    let masked = s.execute("object.maskImage", &json!({})).unwrap();
    let (inner, path) = (id_of(&masked), NodeId(masked["path"].as_u64().unwrap()));
    assert_eq!((child_ids(&s, g), clips_by(&s, g)), (vec![art, inner], Some(inner)));
    assert_eq!((child_ids(&s, inner), clips_by(&s, inner)), (vec![image, path], Some(path)));
    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[image]);
    let mosaic = id_of(&s.execute("object.createObjectMosaic", &json!({"columns": 2, "rows": 2, "deleteRaster": true})).unwrap());
    assert_eq!((child_ids(&s, g), clips_by(&s, g)), (vec![art, mosaic], Some(mosaic)));
}

/// A copy of the clipping path alone is a plain object: pasted on its own, or into its clip group
/// behind it, where the clip keeps its clipping path.
#[test]
fn a_copy_of_the_clipping_path_alone_is_a_plain_object() {
    let marked = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().is_clipping_path();
    let pasted = |v: Value| NodeId(v["ids"][0].as_u64().unwrap());
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(&mut s, &[donut]);
    s.execute("edit.copy", &json!({})).unwrap();
    let copy = pasted(s.execute("edit.paste", &json!({})).unwrap());
    assert!(!marked(&s, copy));
    select(&mut s, &[donut]);
    let behind = pasted(s.execute("edit.pasteInBack", &json!({})).unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(behind), Some(g));
    assert!(!marked(&s, behind));
    assert_eq!(clips_by(&s, g), Some(donut));
    assert!(shows_the_ring(&s));
}

/// `document.inspect` and `document.node` name a clip's clipping path wherever it is among the
/// members: the clip group reports its id as `clippingPathId`, and its own entry
/// `clippingPath: true`, as the Layers panel underlines its name.
#[test]
fn inspect_names_the_clipping_path_wherever_it_is() {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    let small = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
    select(&mut s, &[donut]);
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    select(&mut s, &[art, small, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("layer.move", &json!({"ids": [donut.0], "target": small.0, "place": "below"})).unwrap();
    assert_eq!(child_ids(&s, g), [art, donut, small], "between the art");
    fn find(v: &Value, id: NodeId) -> Option<&Value> {
        match v {
            Value::Object(o) if o.get("id").and_then(Value::as_u64) == Some(id.0) && o.contains_key("kind") => Some(v),
            Value::Object(o) => o.values().find_map(|c| find(c, id)),
            Value::Array(a) => a.iter().find_map(|c| find(c, id)),
            _ => None,
        }
    }
    let v = s.execute("document.inspect", &json!({})).unwrap();
    let group = find(&v["layers"], g).unwrap();
    assert_eq!(group["clippingPathId"], json!(donut.0));
    let flagged: Vec<u64> =
        group["children"].as_array().unwrap().iter().filter(|c| c["clippingPath"] == json!(true)).map(|c| c["id"].as_u64().unwrap()).collect();
    assert_eq!(flagged, [donut.0], "only the clipping path says so");
    // One node at a time, and listed by id.
    let node = |s: &mut Session, id: NodeId| s.execute("document.node", &json!({"id": id.0, "summary": true})).unwrap();
    assert_eq!(node(&mut s, donut)["clippingPath"], json!(true));
    assert!(node(&mut s, art).get("clippingPath").is_none());
    let listed = s.execute("document.inspect", &json!({"ids": [donut.0, small.0]})).unwrap();
    let nodes = listed["nodes"].as_array().unwrap();
    assert_eq!((nodes[0]["clippingPath"].clone(), nodes[1].get("clippingPath")), (json!(true), None));
    // Released: neither.
    select(&mut s, &[g]);
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    let v = s.execute("document.inspect", &json!({})).unwrap();
    let group = find(&v["layers"], g).unwrap();
    assert!(group.get("clippingPathId").is_none());
    let children = group["children"].as_array().unwrap();
    assert_eq!(children.len(), 3, "the released group keeps its three paths");
    assert!(children.iter().all(|c| c.get("clippingPath").is_none()));
}

/// A half transparent image whose warp envelope is expanded into pieces, each a clip group of a
/// triangle and the image, saved and opened again: each triangle goes on top of its image, and the
/// pieces are still found as the pieces of one image. The SVG output keeps masking where they
/// overlap, so the image keeps its alpha there, and draws one copy of the image, as before saving.
#[test]
fn mesh_warp_pieces_saved_and_opened_again_are_still_pieces_of_one_image() {
    let img = craft_image_codecs::Image::from_raw(
        20,
        20,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        [255, 0, 0, 128].repeat(400),
    )
    .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let mut s = session();
    s.execute("file.place", &json!({"name": "half.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [50, 50]})).unwrap();
    s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap();
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let svg = |s: &mut Session| {
        let v = s.execute("document.export", &json!({"format": "svg"})).unwrap();
        String::from_utf8(vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).unwrap()
    };
    let before = svg(&mut s);
    let masks = before.matches("<mask").count();
    assert!(masks > 0, "the overlaps are masked");
    assert_eq!(before.matches("data:image/png;base64,").count(), 1);

    let data = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap()["dataBase64"].clone();
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "warp.vectorcraft", "dataBase64": data})).unwrap();
    let mut pieces = vec![];
    o.doc().unwrap().doc.walk(|n| {
        if n.extras().warp_piece {
            pieces.push(n.clone());
        }
    });
    assert!(pieces.len() > 1);
    for p in &pieces {
        assert_eq!(p.clipping_path_index(), Some(1), "the triangle on top");
        assert!(p.warp_piece_image().is_some(), "the image found below it");
    }
    let after = svg(&mut o);
    assert_eq!(after.matches("<mask").count(), masks, "still masked");
    assert_eq!(after.matches("data:image/png;base64,").count(), 1, "still one copy");
}

/// Type on top of its art as the clipping path, in a clip group with a geometry effect of its own:
/// the type's outlines take its place and still clip, on the canvas and in the SVG and PDF output.
#[test]
fn type_on_top_still_clips_when_its_clip_groups_effect_outlines_it() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    let b = s.doc().unwrap().doc.node(t).unwrap().geometric_bounds().unwrap();
    select(&mut s, &[art, t]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 1}, "ids": [g.0], "item": null})).unwrap();
    let cy = ((b.y0 + b.y1) / 2.0) as u32;
    let r = render(&s);
    assert!(b.x1 < 94.0, "{b:?}");
    assert!(!opaque(&r, (b.x1 + 4.0) as u32, cy), "beside the type, the art is clipped away");
    assert!(!opaque(&r, ((b.x0 + b.x1) / 2.0 + 1.0) as u32, cy), "in the counter too");
    assert!((b.x0 as u32 + 1..b.x1 as u32 + 1).any(|x| opaque(&r, x, cy)), "the translated ring shows art");
    let probes: Vec<(u32, u32)> = (0..100).step_by(3).map(|x| (x, cy)).collect();
    assert_outputs_agree(&mut s, &probes);
}

/// A clip group whose Transform effect makes a copy of its clipping path, on top of the art: the
/// copies, a compound path, still clip, and the art shows only inside the circle and its copy.
#[test]
fn a_clipping_path_on_top_still_clips_when_a_transform_effect_copies_it() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let circle = ellipse(&mut s, 10.0, 30.0);
    select(&mut s, &[art, circle]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 50, "copies": 1}, "ids": [g.0], "item": null})).unwrap();
    let r = render(&s);
    assert!(opaque(&r, 25, 25) && opaque(&r, 75, 25), "inside the circle and its copy");
    assert!(!opaque(&r, 25, 75) && !opaque(&r, 50, 25), "elsewhere the art is clipped away");
}

/// A file as versions that took a clip's first member as its clipping path saved it, with a
/// compound clipping path (a file keeps no mark on one) and a path left marked among the art,
/// beyond the canvas: opened, the compound path still clips and the art stays. Only the path beyond
/// the canvas goes, not the clip with it.
#[test]
fn a_mark_left_beyond_the_canvas_takes_neither_the_clip_nor_its_art() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap());
    let far = id_of(&s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 0}, {"x": 10, "y": 0}, {"x": 10, "y": 10}]})).unwrap());
    let (a, b) = (ellipse(&mut s, 20.0, 20.0), ellipse(&mut s, 50.0, 20.0));
    select(&mut s, &[a, b]);
    let holes = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    select(&mut s, &[art, far, holes]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let mut v: Value = serde_json::from_slice(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let members = node_json_mut(&mut v, g).unwrap()["kind"]["children"].as_array().unwrap();
    assert_eq!(members.iter().map(|c| c["id"].as_u64().unwrap()).collect::<Vec<_>>(), [holes.0, art.0, far.0], "first in the file");
    let stray = node_json_mut(&mut v, far).unwrap();
    stray["kind"]["clipping"] = json!(true);
    stray["kind"]["path"] = json!({"subpaths": [{"anchors": [{"p": [5.0e6, 5.0e6]}, {"p": [5.0e6 + 10.0, 5.0e6]}, {"p": [5.0e6 + 10.0, 5.0e6 + 10.0]}], "closed": true}]});
    let data = vectorcraft_format::base64_encode(&serde_json::to_vec(&v).unwrap());
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "old.vectorcraft", "dataBase64": data})).unwrap();
    assert!(o.doc().unwrap().doc.node(g).is_some(), "the clip stays");
    assert_eq!(child_ids(&o, g), [art, holes], "the art stays; the path beyond the canvas goes");
    assert_eq!(clips_by(&o, g), Some(holes), "the compound path still clips");
}

/// Flattening transparency in a clip group whose clipping path is type on top of the art: the
/// type's outlines still clip the flattened art.
#[test]
fn type_on_top_still_clips_when_its_clip_group_is_flattened() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    s.execute("transparency.set", &json!({"ids": [art.0], "opacity": 70})).unwrap();
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    let b = s.doc().unwrap().doc.node(t).unwrap().geometric_bounds().unwrap();
    select(&mut s, &[art, t]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let cy = ((b.y0 + b.y1) / 2.0) as u32;
    let ring = |r: &Rendered| (b.x0 as u32..b.x1 as u32).any(|x| opaque(r, x, cy));
    let before = render(&s);
    assert!(ring(&before) && !opaque(&before, (b.x1 + 4.0) as u32, cy));
    let flattened = s.execute("object.flattenTransparency", &json!({"ids": [g.0]})).unwrap();
    assert!(flattened["rasterized"].as_u64().unwrap() + flattened["vector"].as_u64().unwrap() > 0, "{flattened}");
    assert!(s.doc().unwrap().doc.node(t).is_none(), "live mask was flattened");
    let after = render(&s);
    assert!(ring(&after), "the ring shows the art");
    assert!(!opaque(&after, (b.x1 + 4.0) as u32, cy), "beside the type, the art is clipped away");
    assert!(!opaque(&after, ((b.x0 + b.x1) / 2.0) as u32, cy), "in the counter too");
}

/// The object `id` in `v`, a document as its file writes it.
fn node_json_mut(v: &mut Value, id: NodeId) -> Option<&mut Value> {
    if v.get("id").and_then(Value::as_u64) == Some(id.0) && v.get("kind").is_some() {
        return Some(v);
    }
    match v {
        Value::Object(o) => o.values_mut().find_map(|c| node_json_mut(c, id)),
        Value::Array(a) => a.iter_mut().find_map(|c| node_json_mut(c, id)),
        _ => None,
    }
}

/// A file as versions that took a clip's first member as its clipping path saved it after the
/// clipping path's row was dragged up within its clip, and another path's row out of its clip:
/// both paths kept their marks. Opened, the clip clips by its first member, as such a version
/// showed it, the path outside is a plain path, and Make Clipping Mask with it selected takes the
/// topmost object.
#[test]
fn marks_a_file_kept_off_a_clips_first_member_come_off() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap());
    let circle = ellipse(&mut s, 20.0, 40.0);
    select(&mut s, &[art, circle]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let stray = ellipse(&mut s, 0.0, 10.0);
    let mut v: Value = serde_json::from_slice(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    // The circle, marked, above the art; the stray path marked.
    let members = node_json_mut(&mut v, g).unwrap()["kind"]["children"].as_array_mut().unwrap();
    assert_eq!(members.iter().map(|c| c["id"].as_u64().unwrap()).collect::<Vec<_>>(), [circle.0, art.0], "first in the file");
    members.reverse();
    node_json_mut(&mut v, stray).unwrap()["kind"]["clipping"] = json!(true);
    let data = vectorcraft_format::base64_encode(&serde_json::to_vec(&v).unwrap());
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "old.vectorcraft", "dataBase64": data})).unwrap();
    let marked = |o: &Session, id: NodeId| o.doc().unwrap().doc.node(id).unwrap().is_clipping_path();
    assert_eq!(clips_by(&o, g), Some(art), "the first member clips");
    assert_eq!(child_ids(&o, g), [circle, art], "on top");
    assert!(!marked(&o, circle) && !marked(&o, stray));
    let top = id_of(&o.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap());
    select(&mut o, &[stray, top]);
    let made = id_of(&o.execute("object.clippingMask.make", &json!({})).unwrap());
    assert_eq!(clips_by(&o, made), Some(top));
}

/// Make Clipping Mask with a clip group's clipping path, dragged below the art at the top of the
/// clip, and that art selected: the topmost selected object clips the new clip, and the old
/// clipping path is art in it.
#[test]
fn make_takes_the_topmost_object_and_not_a_clipping_path_selected_below_it() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let small = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
    let circle = ellipse(&mut s, 10.0, 80.0);
    select(&mut s, &[art, small, circle]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("layer.move", &json!({"ids": [circle.0], "target": small.0, "place": "below"})).unwrap();
    assert_eq!((child_ids(&s, g), clips_by(&s, g)), (vec![art, circle, small], Some(circle)), "it still clips");
    select(&mut s, &[circle, small]);
    let made = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert_eq!(child_ids(&s, made), [circle, small]);
    assert_eq!(clips_by(&s, made), Some(small), "the topmost object clips");
    assert!(!s.doc().unwrap().doc.node(circle).unwrap().is_clipping_path());
}

/// The Layers panel's clipping button on a group with a member that carries a clipping path mark
/// (one the edit before the button left there): the topmost member alone clips.
#[test]
fn the_layers_panels_clipping_button_clips_by_the_topmost_member_alone() {
    let mut s = session();
    let rect = |s: &mut Session, x: u32| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": x, "width": 50, "height": 50})).unwrap());
    let (a, b, c) = (rect(&mut s, 0), rect(&mut s, 20), rect(&mut s, 40));
    select(&mut s, &[a, b, c]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(a).unwrap().set_clipping_path(true);
    s.execute("layer.clippingMask.toggle", &json!({"id": g.0})).unwrap();
    assert_eq!(clips_by(&s, g), Some(c), "the topmost member clips");
    assert!(!s.doc().unwrap().doc.node(a).unwrap().is_clipping_path());
}

/// An art brush made from a clip group whose clipping path, on top, is a compound path, whose mark
/// the brush's stored art doesn't keep: the brush keeps the clipping path first, made or replaced,
/// and a stroke it paints, its art placed back on the canvas and its expanded art all clip by the
/// compound path, on top and marked.
#[test]
fn a_brush_made_from_a_clip_with_a_compound_clipping_path_clips_by_it() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let (a, b) = (ellipse(&mut s, 10.0, 30.0), ellipse(&mut s, 60.0, 30.0));
    select(&mut s, &[a, b]);
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    select(&mut s, &[art, compound]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(&mut s, &[g]);
    s.execute("brush.new", &json!({"type": "art", "name": "Clip"})).unwrap();
    let first = |s: &mut Session| s.execute("brush.get", &json!({"name": "Clip"})).unwrap()["art"]["kind"]["children"][0]["kind"]["type"].clone();
    assert_eq!(first(&mut s), json!("compound"), "kept first");
    // Replaced by the same clip group, which takes it as it is.
    select(&mut s, &[g]);
    s.execute("brush.replaceArt", &json!({"name": "Clip"})).unwrap();
    assert_eq!(first(&mut s), json!("compound"), "kept first when replaced");
    fn clip_in(n: &Node) -> Option<Node> {
        if n.clips() {
            return Some(n.clone());
        }
        n.children()?.iter().find_map(|c| clip_in(c))
    }
    fn clips_by_the_compound(c: &Node) {
        let last = c.children().unwrap().len() - 1;
        assert_eq!(c.clipping_path_index(), Some(last), "on top");
        let path = c.clipping_path().unwrap();
        assert!(matches!(path.kind, NodeKind::Compound { .. }) && path.is_clipping_path(), "the compound path, marked");
    }
    let line = id_of(&s.execute("shape.line", &json!({"x1": 0, "y1": 50, "x2": 100, "y2": 50})).unwrap());
    s.execute("brush.apply", &json!({"name": "Clip", "ids": [line.0]})).unwrap();
    let d = s.doc().unwrap().doc.clone();
    let pieces = vectorcraft_brush::node_pieces(&d, d.node(line).unwrap()).unwrap();
    clips_by_the_compound(&pieces.iter().find_map(clip_in).unwrap());
    let placed = id_of(&s.execute("brush.placeArt", &json!({"name": "Clip"})).unwrap());
    clips_by_the_compound(&clip_in(s.doc().unwrap().doc.node(placed).unwrap()).unwrap());
    select(&mut s, &[line]);
    let expanded = s.execute("object.expandBrush", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    clips_by_the_compound(&clip_in(s.doc().unwrap().doc.node(NodeId(expanded)).unwrap()).unwrap());
}

/// Synthetic, locally authored brush art: no images, a dynamic instance overriding a real named
/// path, and a compound mask whose role must survive serialization without a clipping mark.
#[test]
fn stored_brush_overrides_follow_symbol_art_without_changing_the_brush_mask() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, DOC_KEY, stored_art::StoredArt};
    use vectorcraft_doc::{ClippingPathAt, Symbol, SymbolOverride};

    let mut native = Document::new(100.0, 100.0);
    let rect = |id| Node::path(id, craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 80.0, 80.0)), Appearance::default_art());
    let mask = Node::new(native.alloc_id(), NodeKind::Compound { children: vec![Arc::new(rect(native.alloc_id()))], rule: Default::default() });
    let mask_id = mask.id;
    let mut target = rect(native.alloc_id());
    target.name = Some("Petal".into());
    let target_id = target.id;
    let symbol = Node::new(native.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask.clone()), Arc::new(target)], clip: true });
    native.symbols.push(Symbol { name: "Flower".into(), art: Arc::new(symbol), dynamic: true });
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let mut instance = Node::new(native.alloc_id(), NodeKind::SymbolInstance { symbol: "Flower".into(), xf: Affine::IDENTITY });
    instance.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![1], fill: Some(red.clone()), ..Default::default() }];
    let instance_id = instance.id;
    let mut brush_mask = mask;
    brush_mask.id = native.alloc_id();
    brush_mask.children_mut().unwrap()[0] = Arc::new(rect(native.alloc_id()));
    let brush_mask_id = brush_mask.id;
    let brush_art = Node::new(native.alloc_id(), NodeKind::Group { children: vec![Arc::new(brush_mask), Arc::new(instance.clone())], clip: true });
    let brush = Brush { name: "Flower stroke".into(), kind: BrushKind::Art(ArtBrush { art: brush_art, ..Default::default() }) };
    let plain = Brush { name: "Plain".into(), kind: BrushKind::Art(ArtBrush { art: rect(native.alloc_id()), ..Default::default() }) };
    vectorcraft_brush::store(&mut native, &[brush, plain]);
    let malformed = json!({"type": "future-brush", "payload": [1, 2, 3]});
    native.unknown.get_mut(DOC_KEY).unwrap().as_array_mut().unwrap().push(malformed.clone());
    native.unknown.get_mut(DOC_KEY).unwrap().as_array_mut().unwrap().push(Value::Null);
    let original_library = native.unknown[DOC_KEY].clone();
    assert!(StoredArt::read(&native).is_empty(), "the file-only projection excludes this fixture");

    let check = |d: &Document, path: &[u32]| {
        let brush = vectorcraft_brush::find(d, "Flower stroke").unwrap();
        let root = brush.art()[0];
        assert_eq!(root.clipping_path_index(), Some(0), "stored compound mask stays first");
        assert_eq!(root.clipping_path().unwrap().id, brush_mask_id);
        let inst = &root.children().unwrap()[1];
        assert_eq!(inst.id, instance_id, "normalization never renumbers art");
        assert_eq!(inst.extras().symbol_overrides[0].path, path);
        let art = &d.symbols[0].art;
        let named = vectorcraft_doc::symbol_overrides::part(art, path).unwrap();
        assert_eq!((named.id, named.name.as_deref()), (target_id, Some("Petal")));
        let drawn = vectorcraft_doc::symbol_overrides::dynamic_art(art, inst);
        assert_eq!(vectorcraft_doc::symbol_overrides::part(&drawn, path).unwrap().appearance.fill_paint(), red);
        assert_eq!(d.symbols[0].art.clipping_path().unwrap().id, mask_id);
        assert_eq!(d.unknown[DOC_KEY][1], original_library[1], "non-clipping brush unchanged");
        assert_eq!(d.unknown[DOC_KEY][2], malformed, "unrecognized entry preserved");
        assert!(d.unknown[DOC_KEY][3].is_null(), "malformed entry preserved");
    };
    check(&native, &[1]);
    let mut display = native.clone();
    vectorcraft_format::put_clipping_paths(&mut display, ClippingPathAt::Top);
    check(&display, &[0]);
    let unchanged = display.unknown[DOC_KEY].clone();
    vectorcraft_format::put_clipping_paths(&mut display, ClippingPathAt::Top);
    assert_eq!(display.unknown[DOC_KEY], unchanged, "no rewrite when symbols do not move");

    let bytes = vectorcraft_format::save(&display, false);
    let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
    let stored_instance = node_json_mut(&mut wire, instance_id).unwrap().clone();
    let stored_instance: Node = serde_json::from_value(stored_instance).unwrap();
    assert_eq!(stored_instance.extras().symbol_overrides[0].path, [1], "save follows the wire symbol order");
    let loaded = vectorcraft_format::load(&bytes).unwrap();
    check(&loaded, &[0]);
    check(&vectorcraft_format::load(&vectorcraft_format::save(&native, false)).unwrap(), &[0]);

    let owner = json!({"kind": "test-owner", "name": "mounted instance"});
    let mut mounted = native.clone();
    mounted.mounted_art.push((Arc::new(instance), owner.clone()));
    vectorcraft_format::put_clipping_paths(&mut mounted, ClippingPathAt::Top);
    check(&mounted, &[0]);
    assert_eq!(mounted.mounted_art.len(), 1);
    assert_eq!(mounted.mounted_art[0].1, owner);
    assert_eq!(mounted.mounted_art[0].0.extras().symbol_overrides[0].path, [0]);

    let mut mounted = native.clone();
    StoredArt::read_all(&mounted).mount_as_stored(&mut mounted);
    let owners: Vec<Value> = mounted.mounted_art.iter().map(|(_, owner)| owner.clone()).collect();
    vectorcraft_format::put_clipping_paths(&mut mounted, ClippingPathAt::Top);
    check(&mounted, &[0]);
    assert_eq!(mounted.mounted_art.iter().map(|(_, owner)| owner.clone()).collect::<Vec<_>>(), owners);
    let root = &mounted.mounted_art[0].0;
    assert_eq!(root.clipping_path().unwrap().id, brush_mask_id);
    assert_eq!(root.children().unwrap()[0].extras().symbol_overrides[0].path, [0], "already mounted brush instance follows once");

    let mut s = Session::new();
    let index = s.add_document(native.clone(), None);
    check(&s.doc().unwrap().doc, &[0]);
    assert!(s.replace_document(index, native));
    check(&s.doc().unwrap().doc, &[0]);
    let full: Document = serde_json::from_value(s.execute("document.json", &json!({})).unwrap()).unwrap();
    check(&full, &[1]);
    check(&s.doc().unwrap().doc, &[0]);
}

/// Drawing into a clip group's clipping path reuses the group and its existing painted mask.
#[test]
fn drawing_inside_a_clipping_path_keeps_the_one_existing_mask() {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(&mut s, &[donut]);
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    let drawn = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(drawn), Some(group));
    let members = child_ids(&s, group);
    assert_eq!(members, [art, drawn, donut], "new art goes right under the clipping path");
    let marked: Vec<NodeId> = members.iter().copied().filter(|id| d.node(*id).unwrap().is_clipping_path()).collect();
    assert_eq!(marked, [donut]);
    assert_eq!(clips_by(&s, group), Some(donut));
}

/// A compound clipping path released with another compound path of its clip in one command: the
/// bottom path of the clipping path clips, as it does released alone, wherever the other release
/// put it.
#[test]
fn a_compound_clipping_path_released_with_another_keeps_its_bottom_path_clipping() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let (b1, b2) = (ellipse(&mut s, 2.0, 10.0), ellipse(&mut s, 14.0, 10.0));
    select(&mut s, &[b1, b2]);
    let b = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let m1 = id_of(&s.execute("shape.ellipse", &json!({"x": 30, "y": 30, "width": 30, "height": 30})).unwrap());
    let m2 = id_of(&s.execute("shape.ellipse", &json!({"x": 65, "y": 30, "width": 30, "height": 30})).unwrap());
    select(&mut s, &[m1, m2]);
    let m = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    select(&mut s, &[art, b, m]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert_eq!(clips_by(&s, g), Some(m));
    select(&mut s, &[b, m]);
    s.execute("object.compoundPath.release", &json!({})).unwrap();
    assert_eq!(child_ids(&s, g), [art, b1, b2, m1, m2]);
    assert_eq!(clips_by(&s, g), Some(m1), "the clipping path's bottom path");
    assert!(s.doc().unwrap().doc.node(m1).unwrap().is_clipping_path());
}

/// Type on top as the clipping path, made into outlines: the outlines take its place and clip.
#[test]
fn type_outlines_take_the_types_place_as_the_clipping_path() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    let b = s.doc().unwrap().doc.node(t).unwrap().geometric_bounds().unwrap();
    select(&mut s, &[art, t]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(&mut s, &[t]);
    let outlines = NodeId(s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
    assert_eq!(clips_by(&s, g), Some(outlines));
    let cy = ((b.y0 + b.y1) / 2.0) as u32;
    let r = render(&s);
    assert!((b.x0 as u32..b.x1 as u32).any(|x| opaque(&r, x, cy)), "the ring shows the art");
    assert!(!opaque(&r, (b.x1 + 4.0) as u32, cy), "beside the type, the art is clipped away");
}

/// A blend of two clip groups, each a square clipped by a circle on top (one with its circle moved
/// to the bottom): the step between clips its square by its circle, on the canvas and expanded,
/// where the circle is on top, marked.
#[test]
fn a_blend_of_two_clip_groups_clips_each_step_by_its_clipping_path() {
    for moved in [false, true] {
        let mut s = session();
        let clip = |s: &mut Session, x: f64| {
            let sq = id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 30, "height": 30})).unwrap());
            let c = id_of(&s.execute("shape.ellipse", &json!({"x": x + 5.0, "y": 5, "width": 20, "height": 20})).unwrap());
            select(s, &[sq, c]);
            (id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap()), c)
        };
        let (a, circle) = clip(&mut s, 0.0);
        let (b, _) = clip(&mut s, 70.0);
        if moved {
            s.execute("node.move", &json!({"id": circle.0, "parent": a.0, "index": 0})).unwrap();
            assert_eq!(clips_by(&s, a), Some(circle));
        }
        select(&mut s, &[a, b]);
        let blend = id_of(&s.execute("object.blend.make", &json!({"steps": 1})).unwrap());
        let r = render(&s);
        assert!(opaque(&r, 50, 15), "moved {moved}: inside the step's circle");
        assert!(!opaque(&r, 37, 2), "moved {moved}: the step's square is clipped by its circle");
        select(&mut s, &[blend]);
        let expanded = NodeId(s.execute("object.blend.expand", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
        let d = &s.doc().unwrap().doc;
        let steps: Vec<_> = d.node(expanded).unwrap().children().unwrap().to_vec();
        assert_eq!(steps.len(), 3, "moved {moved}");
        let step = &steps[1];
        let last = step.children().unwrap().len() - 1;
        assert_eq!(step.clipping_path_index(), Some(last), "moved {moved}: on top");
        let path = step.clipping_path().unwrap();
        assert!(path.is_clipping_path() && path.geometric_bounds().unwrap().width() < 25.0, "moved {moved}: the circle, marked");
    }
}

#[test]
fn replacing_a_deleted_mask_with_unrelated_art_releases_the_clip() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":100})).unwrap());
    let mask = ellipse(&mut s, 10.0, 80.0);
    select(&mut s, &[art, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let before = s.doc().unwrap().doc.clone();
    let failed: Result<()> = s.edit("Failed replacement", |d, _| {
        d.remove(mask)?;
        Err(EngineError::NoNode(mask))
    });
    assert!(failed.is_err());
    assert_eq!(serde_json::to_value(&s.doc().unwrap().doc).unwrap(), serde_json::to_value(&before).unwrap());
    s.edit("Replace unrelated art", |d, _| {
        d.remove(mask)?;
        let replacement = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)), Appearance::default_art());
        d.insert(Some(group), 1, replacement)?;
        Ok(())
    })
    .unwrap();
    assert!(!s.doc().unwrap().doc.node(group).unwrap().clips());
    assert!(opaque(&render(&s), 3, 3), "unrelated art cannot become a mask");
}

#[test]
fn releasing_empty_compound_mask_with_other_compounds_releases_the_clip() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":100})).unwrap());
    let (a, b) = (ellipse(&mut s, 10.0, 20.0), ellipse(&mut s, 40.0, 20.0));
    select(&mut s, &[a, b]);
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let mask = s
        .edit("Empty mask", |d, _| {
            let mask = d.alloc_id();
            d.insert(d.default_layer(), usize::MAX, Node::new(mask, NodeKind::Compound { children: vec![], rule: Default::default() }))?;
            Ok(mask)
        })
        .unwrap();
    select(&mut s, &[art, compound, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(&mut s, &[compound, mask]);
    s.execute("object.compoundPath.release", &json!({})).unwrap();
    assert!(!s.doc().unwrap().doc.node(group).unwrap().clips());
    assert!(opaque(&render(&s), 3, 3));
}

#[test]
fn outlining_a_compound_mask_keeps_its_replacement_as_the_mask() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":100})).unwrap());
    let (a, b) = (ellipse(&mut s, 10.0, 20.0), ellipse(&mut s, 50.0, 20.0));
    select(&mut s, &[a, b]);
    let mask = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    select(&mut s, &[art, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("paint.setFill", &json!({"ids":[mask.0],"color":"#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[mask.0],"color":"#000000"})).unwrap();
    select(&mut s, &[mask]);
    s.execute("stroke.set", &json!({"weight":2})).unwrap();
    // Check the replacement before session cleanup, which could otherwise hide a lost mark.
    let mut d = (*s.doc().unwrap().doc).clone();
    let mut source = d.node(mask).unwrap().clone();
    for marked in [false, true] {
        source.set_clipping_path(marked);
        let outlined = vectorcraft_flatten::outline::try_outline_strokes(&mut d, &[], &source).unwrap().unwrap();
        assert_eq!(outlined.is_clipping_path(), marked);
        let mut marks = 0;
        outlined.walk(&mut |n| marks += usize::from(n.is_clipping_path()));
        assert_eq!(marks, usize::from(marked), "paint copies must not inherit the mask role");
    }
    source.appearance = Appearance::default().into();
    assert!(vectorcraft_flatten::outline::try_outline_strokes(&mut d, &[], &source).unwrap().is_none(), "no stroke produces no replacement");
    s.execute("object.path.outlineStroke", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let replacement = d.node(group).unwrap().clipping_path().unwrap();
    assert_ne!(replacement.id, art);
    assert!(replacement.is_clipping_path());
    assert!(matches!(replacement.kind, NodeKind::Group { .. }));
    assert!(!opaque(&render(&s), 3, 3));
}

#[test]
fn kept_type_mask_outlines_still_clip_pdf_page_content() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":100})).unwrap());
    let mask = id_of(&s.execute("text.create", &json!({"x":5,"y":80,"text":"O","size":90})).unwrap());
    select(&mut s, &[art, mask]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let screen = render(&s);
    let data = s
        .execute("document.export", &json!({"format":"pdf","compatibility":"1.3","preserveEditing":false,"flattener":{"textToOutlines":true}}))
        .unwrap()["dataBase64"]
        .clone();
    let mut reopened = Session::new();
    reopened.execute("document.open", &json!({"name":"mask.pdf","dataBase64":data})).unwrap();
    let out = render(&reopened);
    let mut visible = 0;
    for y in (5..95).step_by(5) {
        for x in (5..95).step_by(5) {
            assert_eq!(opaque(&screen, x, y), opaque(&out, x, y), "at {x},{y}");
            visible += usize::from(opaque(&out, x, y));
        }
    }
    assert!(visible > 0);
    assert!(!opaque(&out, 3, 3));
}

/// Conversions identify their replacement even when its fresh id and shape differ from the mask.
fn check_mask_conversion(command: &str, params: Value) {
    for convert_mask in [true, false] {
        let mut s = session();
        let (art, mask) = art_and_donut(&mut s);
        select(&mut s, &[art, mask]);
        let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        let source = if convert_mask { mask } else { art };
        select(&mut s, &[source]);
        // Mask paint is normally absent. Sampling conversions still need a visible source.
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        s.execute(command, &params).unwrap();
        let replacement = s.doc().unwrap().selection.objects[0];
        assert_ne!(replacement, source, "{command} must replace the source");
        let expected = if convert_mask { replacement } else { mask };
        assert_eq!(clips_by(&s, group), Some(expected), "{command}");
        assert_eq!(s.doc().unwrap().doc.node(replacement).unwrap().is_clipping_path(), convert_mask, "{command}");
        let rendered = render(&s);
        assert!(!opaque(&rendered, 2, 2), "{command} must not expose art outside its new mask");
        assert!((20..80).any(|x| (20..80).any(|y| opaque(&rendered, x, y))), "{command} must retain visible art");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, group), Some(mask), "undo {command}");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, group), Some(expected), "redo {command}");
    }
}

/// One object made of the clipping path and some of the art it clips is art, as a group of them is: the
/// clip is released, so the rest of its art still shows.
#[test]
fn an_object_made_of_the_clipping_path_and_clipped_art_releases_the_clip() {
    for (command, params) in [
        ("object.rasterize", json!({"ppi": 72, "background": "white", "padding": 0})),
        ("object.pathfinder.unite", json!({})),
        ("object.compoundPath.make", json!({})),
        ("livePaint.make", json!({})),
        ("object.path.splitIntoGrid", json!({"rows": 2, "columns": 2, "gutter": 4})),
    ] {
        let mut s = session();
        let (art, mask) = art_and_donut(&mut s);
        let top = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
        select(&mut s, &[mask]);
        s.execute("object.arrange.bringToFront", &json!({})).unwrap();
        select(&mut s, &[art, top, mask]);
        let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        assert!(!opaque(&render(&s), 3, 3), "{command}: the art is clipped at first");
        select(&mut s, &[top, mask]);
        s.execute(command, &params).unwrap();
        let d = &s.doc().unwrap().doc;
        let members = d.node(group).unwrap().children().unwrap();
        assert!(d.node(mask).is_none_or(|mask| d.parent_of(mask.id) != Some(group)), "{command} takes the clipping path");
        assert_eq!(members[0].id, art, "{command}");
        assert!(!d.node(group).unwrap().clips(), "{command} releases the clip");
        assert!(members.iter().all(|n| !n.is_clipping_path()), "{command} leaves no clipping path");
        assert!(opaque(&render(&s), 3, 3), "{command}: the other art shows whole");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, group), Some(mask), "undo {command}");
    }
}

/// When a Live Paint clipping path takes in outside art, the clip is released and the added art and
/// the other art of the clip show. Merge and moves into the group or its sources release the clip.
/// A path drawn in the group or moved within it keeps the clip.
#[test]
fn a_live_paint_clipping_path_that_takes_in_other_art_releases_the_clip() {
    use vectorcraft_tools::builder::sources;

    for (in_layer, from_outside) in [(false, false), (false, true), (true, false)] {
        let what = format!("clipping layer: {in_layer}, art from outside the clip: {from_outside}");
        let mut s = session();
        let rect = |s: &mut Session, x: i32, y: i32, width: i32, height: i32| {
            id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap())
        };
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (added, art, mask) = (rect(&mut s, 60, 0, 40, 20), rect(&mut s, 0, 0, 40, 100), rect(&mut s, 20, 40, 40, 40));
        let clip = if in_layer {
            s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
            layer
        } else {
            let clipped = [added, art, mask];
            select(&mut s, &clipped[usize::from(from_outside)..]);
            id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap())
        };
        select(&mut s, &[mask]);
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        let paint = id_of(&s.execute("livePaint.make", &json!({})).unwrap());
        assert!(!opaque(&render(&s), 10, 10), "{what}: the art is clipped at first");

        s.execute("object.isolate", &json!({"id": paint.0})).unwrap();
        rect(&mut s, 30, 50, 10, 10);
        s.execute("object.exitIsolation", &json!({})).unwrap();
        assert_eq!(clips_by(&s, clip), Some(paint), "{what}: the drawn path joins the clipping path");

        let src = sources(s.doc().unwrap().doc.node(paint).unwrap()).unwrap().id;
        for (command, params) in [
            ("livePaint.merge", json!({"ids": [added.0, paint.0]})),
            ("layer.move", json!({"ids": [added.0], "target": paint.0})),
            ("layer.move", json!({"ids": [added.0], "target": paint.0, "copy": true})),
            ("node.move", json!({"id": added.0, "parent": paint.0})),
            ("layer.move", json!({"ids": [added.0], "target": src.0})),
            ("node.move", json!({"id": added.0, "parent": src.0})),
        ] {
            let what = format!("{what}, {command} {params}");
            s.execute(command, &params).unwrap();
            let d = &s.doc().unwrap().doc;
            assert!(!d.node(clip).unwrap().clips(), "{what}");
            assert!(!d.node(paint).unwrap().is_clipping_path(), "{what}");
            let shown = render(&s);
            // The added art, the other art of the clip, and the group's own face.
            for (x, y) in [(80, 10), (10, 10), (50, 60)] {
                assert!(opaque(&shown, x, y), "{what}: ({x}, {y})");
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(clips_by(&s, clip), Some(paint), "{what}: undo");
        }

        s.execute("object.isolate", &json!({"id": paint.0})).unwrap();
        let drawn = rect(&mut s, 45, 50, 10, 10);
        assert_eq!(s.doc().unwrap().doc.parent_of(drawn), Some(paint), "{what}");
        s.execute("node.move", &json!({"id": drawn.0, "parent": src.0})).unwrap();
        let d = &s.doc().unwrap().doc;
        let src = sources(d.node(paint).unwrap()).unwrap().id;
        assert_eq!(d.parent_of(drawn), Some(src), "{what}: the drawn path moved into the sources");
        assert_eq!(clips_by(&s, clip), Some(paint), "{what}: the move within the group keeps the clip");
    }
}

/// A Live Paint clipping path holds another Live Paint group among its paths. Art from outside that goes into the paths
/// of the inner group releases the clip, and it shows. A path of the outer group that goes there keeps the clip.
#[test]
fn moving_art_into_nested_live_paint_releases_the_outer_clip_only_from_outside() {
    use vectorcraft_tools::builder::sources;

    let mut s = session();
    let rect = |s: &mut Session, x: i32, y: i32, width: i32, height: i32| {
        id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap())
    };
    let live = |s: &mut Session, path: NodeId| {
        select(s, &[path]);
        id_of(&s.execute("livePaint.make", &json!({})).unwrap())
    };
    let source_group = |s: &Session, group: NodeId| sources(s.doc().unwrap().doc.node(group).unwrap()).unwrap().id;
    let art = rect(&mut s, 0, 0, 60, 100);
    let outside = rect(&mut s, 75, 5, 20, 20);
    let within = rect(&mut s, 20, 40, 20, 40);
    let outer = live(&mut s, within);
    let inner_path = rect(&mut s, 40, 40, 20, 40);
    let inner = live(&mut s, inner_path);
    s.execute("layer.move", &json!({"ids": [inner.0], "target": within.0, "place": "above"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(inner), Some(source_group(&s, outer)));

    let layer = s.doc().unwrap().doc.layers[0].id;
    let clip = s
        .edit("Set Up Clip", |d, _| {
            let art = d.remove(art)?;
            let mut mask = d.remove(outer)?;
            Arc::make_mut(&mut mask).set_clipping_path(true);
            let mut group = Node::group(d.alloc_id(), vec![art, mask]);
            group.set_clips(true);
            Ok(d.insert(Some(layer), 0, group)?)
        })
        .unwrap();
    assert_eq!(clips_by(&s, clip), Some(outer));
    assert!(!opaque(&render(&s), 10, 10));

    let move_into_inner = |s: &mut Session, path: NodeId| {
        let target = source_group(s, inner);
        s.execute("node.move", &json!({"id": path.0, "parent": target.0})).unwrap();
        assert_eq!(s.doc().unwrap().doc.parent_of(path), Some(source_group(s, inner)));
    };
    move_into_inner(&mut s, within);
    assert_eq!(clips_by(&s, clip), Some(outer));
    assert!(!opaque(&render(&s), 10, 10));

    move_into_inner(&mut s, outside);
    assert_eq!(clips_by(&s, clip), None);
    let shown = render(&s);
    assert!(opaque(&shown, 10, 10), "the clip's art shows");
    assert!(opaque(&shown, 85, 15), "the added art shows");
}

/// Two Live Paint groups, the inner one in a clip group among the paths of the outer one, are both clipping paths. Art
/// that goes into the paths of the inner group releases both clips, and the outer group gets faces of the whole path
/// that the inner clip cut.
#[test]
fn moving_art_into_nested_live_paint_releases_both_clips_before_rebuilding() {
    use craft_geom::Point;
    use vectorcraft_tools::builder::{face_at, sources};

    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let rect = |s: &mut Session, x: i32, y: i32, width: i32, height: i32| {
        id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap())
    };
    let live = |s: &mut Session, root: NodeId| {
        select(s, &[root]);
        id_of(&s.execute("livePaint.make", &json!({})).unwrap())
    };
    let clip = |s: &mut Session, art: NodeId, mask: NodeId| {
        s.edit("Set Up Clip", |d, _| {
            let art = d.remove(art)?;
            let mut mask = d.remove(mask)?;
            Arc::make_mut(&mut mask).set_clipping_path(true);
            let mut group = Node::group(d.alloc_id(), vec![art, mask]);
            group.set_clips(true);
            Ok(d.insert(Some(layer), 0, group)?)
        })
        .unwrap()
    };
    let clipped = rect(&mut s, 0, 0, 55, 60);
    let inner_path = rect(&mut s, 20, 20, 20, 20);
    let inner = live(&mut s, inner_path);
    let inner_clip = clip(&mut s, clipped, inner);
    let outer = live(&mut s, inner_clip);
    let other = rect(&mut s, 70, 50, 20, 30);
    let outer_clip = clip(&mut s, other, outer);
    let incoming = rect(&mut s, 70, 5, 20, 20);

    assert_eq!((clips_by(&s, inner_clip), clips_by(&s, outer_clip)), (Some(inner), Some(outer)));
    let probes = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let outer = d.node(outer).unwrap();
        [Point::new(10.0, 10.0), Point::new(30.0, 30.0)].map(|p| face_at(outer, p).is_some())
    };
    assert_eq!(probes(&s), [false, true]);
    assert!(!opaque(&render(&s), 80, 65));
    let source = sources(s.doc().unwrap().doc.node(inner).unwrap()).unwrap().id;
    s.execute("node.move", &json!({"id": incoming.0, "parent": source.0})).unwrap();
    assert_eq!((clips_by(&s, inner_clip), clips_by(&s, outer_clip)), (None, None));
    assert_eq!(probes(&s), [true, true]);
    assert!(opaque(&render(&s), 80, 65), "the outer clip's other art shows");
}

/// Live Paint takes the outline of a clipping path that is a path. A group made of that path alone clips in its place. A
/// group made of it and other art, and one that it goes into, get its face, and the clip is released.
#[test]
fn live_paint_takes_the_outline_of_a_path_that_clips() {
    use vectorcraft_tools::builder::{faces, is_live_paint, sources};

    let mut s = session();
    let rect = |s: &mut Session, x: i32, y: i32, width: i32, height: i32| {
        id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap())
    };
    let (outside, art, mask) = (rect(&mut s, 80, 0, 10, 10), rect(&mut s, 0, 0, 40, 100), rect(&mut s, 20, 40, 40, 40));
    let inner = id_of(&s.execute("object.group", &json!({"ids": [outside.0]})).unwrap());
    let live = id_of(&s.execute("livePaint.make", &json!({"ids": [inner.0]})).unwrap());
    let src = sources(s.doc().unwrap().doc.node(live).unwrap()).unwrap().id;
    select(&mut s, &[art, mask]);
    let clip = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [mask.0], "color": "#000000"})).unwrap();
    for (command, params, made, clips) in [
        ("livePaint.make", json!({"ids": [mask.0]}), 1, true),
        ("livePaint.fill", json!({"ids": [mask.0], "point": [50, 60], "color": "#ff0000"}), 1, true),
        // The art beside the mask, the mask beside the art, and where they overlap.
        ("livePaint.make", json!({"ids": [art.0, mask.0]}), 3, false),
        ("livePaint.merge", json!({"ids": [live.0, mask.0]}), 2, false),
        ("layer.move", json!({"ids": [mask.0], "target": live.0}), 2, false),
        ("node.move", json!({"id": mask.0, "parent": live.0}), 2, false),
        ("node.move", json!({"id": mask.0, "parent": src.0}), 2, false),
        ("node.move", json!({"id": mask.0, "parent": inner.0}), 2, false),
    ] {
        let what = format!("{command} {params}");
        s.execute(command, &params).unwrap();
        let d = &s.doc().unwrap().doc;
        let around = d.ancestry(mask).unwrap();
        let group = around.iter().filter_map(|id| d.node(*id)).find(|n| is_live_paint(n)).expect("the mask is among a group's paths");
        assert_eq!(faces(group).len(), made, "{what}");
        assert_eq!(clips_by(&s, clip), clips.then_some(group.id), "{what}");
        let shown = render(&s);
        assert_eq!(opaque(&shown, 10, 10), !clips, "{what}: the art outside the mask");
        // Only the mask's own face is there, which a released clip shows.
        assert!(clips || opaque(&shown, 50, 60), "{what}: the mask's face");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, clip), Some(mask), "{what}: undo");
    }
}

#[test]
fn pathfinder_unite_preserves_the_replaced_mask() {
    check_mask_conversion("object.pathfinder.unite", json!({}));
}

#[test]
fn pathfinder_divide_preserves_the_replaced_mask() {
    check_mask_conversion("object.pathfinder.divide", json!({}));
}

#[test]
fn live_paint_conversion_preserves_the_replaced_mask() {
    check_mask_conversion("livePaint.make", json!({}));
}

#[test]
fn compound_conversion_preserves_the_replaced_mask() {
    check_mask_conversion("object.compoundPath.make", json!({}));
}

fn check_path_to_type_mask_conversion(mode: &str) {
    for convert_mask in [true, false] {
        let mut s = session();
        let art = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":100})).unwrap());
        let mask = id_of(&s.execute("shape.rectangle", &json!({"x":20,"y":30,"width":60,"height":60})).unwrap());
        select(&mut s, &[art, mask]);
        let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        let source = if convert_mask { mask } else { art };
        let text = id_of(&s.execute("text.createInPath", &json!({"path":source.0,"mode":mode,"text":"O","size":18})).unwrap());
        let expected = if convert_mask { text } else { mask };
        let d = &s.doc().unwrap().doc;
        assert!(d.node(source).is_none(), "the path must be replaced");
        assert!(matches!(d.node(text).unwrap().kind, NodeKind::Text(_)));
        assert_eq!(clips_by(&s, group), Some(expected), "{mode}, convert_mask={convert_mask}");
        assert_eq!(d.node(text).unwrap().is_clipping_path(), convert_mask);
        let rendered = render(&s);
        assert!(!opaque(&rendered, 2, 2), "{mode} must not expose artwork outside the mask");
        if convert_mask {
            assert!((5..95).any(|x| (5..95).any(|y| opaque(&rendered, x, y))), "{mode} must retain visible art");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, group), Some(mask));
        assert!(s.doc().unwrap().doc.node(source).is_some());
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, group), Some(expected));
    }
}

#[test]
fn area_type_conversion_preserves_the_replaced_mask() {
    check_path_to_type_mask_conversion("area");
}

#[test]
fn path_type_conversion_preserves_the_replaced_mask() {
    check_path_to_type_mask_conversion("onPath");
}

#[test]
fn symbol_conversion_preserves_the_replaced_mask() {
    let mut s = session();
    let (art, mask) = art_and_donut(&mut s);
    select(&mut s, &[art, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(&mut s, &[mask]);
    let before = s.execute("document.json", &json!({})).unwrap();
    let error = s.execute("symbol.new", &json!({"name": "Mask"})).unwrap_err();
    assert!(error.to_string().contains("clipping path"));
    assert_eq!(s.execute("document.json", &json!({})).unwrap(), before, "a refused conversion must keep the document and symbol library");
    assert_eq!(clips_by(&s, group), Some(mask));
    assert!(shows_the_ring(&s));
    select(&mut s, &[art]);
    s.execute("symbol.new", &json!({"name": "Art"})).unwrap();
    assert_eq!(clips_by(&s, group), Some(mask));
    assert!(shows_the_ring(&s));
}

#[test]
fn rasterize_preserves_the_replaced_mask() {
    check_mask_conversion("object.rasterize", json!({"ppi": 72, "background": "white", "padding": 0}));
}

#[test]
fn halftone_preserves_the_replaced_mask() {
    check_mask_conversion("object.vectorHalftone", json!({"frequency": 18}));
}

#[test]
fn grid_conversion_preserves_the_replaced_mask() {
    check_mask_conversion("object.path.splitIntoGrid", json!({"rows": 2, "columns": 2, "gutter": 4}));
}

#[test]
fn breaking_a_symbol_link_preserves_the_replaced_mask() {
    let mut s = session();
    let (art, mask) = art_and_donut(&mut s);
    select(&mut s, &[mask]);
    let instance = id_of(&s.execute("symbol.new", &json!({"name": "Mask"})).unwrap());
    select(&mut s, &[art, instance]);
    // A stored document can contain a symbol as its mask even though Make Clipping Mask
    // refuses it (symbols have no clipping outline until expanded).
    let group = s
        .edit("Stored symbol mask", |d, sel| {
            d.node_mut(instance).unwrap().set_clipping_path(true);
            let id = d.alloc_id();
            d.wrap(&[art, instance], |children| Node::new(id, NodeKind::Group { children, clip: true }))?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    select(&mut s, &[instance]);
    s.execute("symbol.breakLink", &json!({})).unwrap();
    let replacement = s.doc().unwrap().selection.objects[0];
    assert_ne!(replacement, instance);
    assert_eq!(clips_by(&s, group), Some(replacement));
    assert!(shows_the_ring(&s));
    // At another opacity the art comes in a group, which clips.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.setProps", &json!({"ids": [instance.0], "opacity": 50})).unwrap();
    s.execute("symbol.breakLink", &json!({"ids": [instance.0]})).unwrap();
    let wrapper = s.doc().unwrap().selection.objects[0];
    assert!(s.doc().unwrap().doc.node(wrapper).unwrap().opacity < 1.0);
    assert_eq!(clips_by(&s, group), Some(wrapper));
}

#[test]
fn stencil_conversion_preserves_the_replaced_mask() {
    for keep in [false, true] {
        let mut s = session();
        let (art, mask) = art_and_donut(&mut s);
        select(&mut s, &[art, mask]);
        let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        select(&mut s, &[mask]);
        let replacement = id_of(&s.execute("addon.cutting.bridges", &json!({"width": 2, "keepOriginal": keep})).unwrap());
        assert_ne!(replacement, mask);
        assert_eq!(clips_by(&s, group), Some(replacement), "keepOriginal={keep}");
        assert!(shows_the_ring(&s));
        if keep {
            assert!(!s.doc().unwrap().doc.node(mask).unwrap().is_clipping_path(), "the stored original is plain art");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, group), Some(mask));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, group), Some(replacement));
    }
}

fn check_release_path_type_mask(mode: &str, keep: bool, release_mask: bool) {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":100})).unwrap());
    let frame = id_of(&s.execute("shape.rectangle", &json!({"x":20,"y":30,"width":60,"height":60})).unwrap());
    let source = id_of(&s.execute("text.createInPath", &json!({"path":frame.0,"mode":"onPath","text":"O","size":18})).unwrap());
    let mask = if release_mask { source } else { art };
    if !release_mask {
        s.execute("layer.move", &json!({"ids":[art.0],"target":source.0,"place":"above"})).unwrap();
    }
    let members = if release_mask { [art, source] } else { [source, art] };
    select(&mut s, &members);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert_eq!(clips_by(&s, group), Some(mask), "the fixture must select the intended mask");
    select(&mut s, &[source]);
    let released = s.execute("addon.type.releasePath", &json!({"mode":mode,"keepOriginal":keep})).unwrap();
    let paths = released["paths"].as_array().unwrap();
    let texts = released["texts"].as_array().unwrap();
    assert_eq!(paths.len(), usize::from(mode != "text"));
    assert_eq!(texts.len(), usize::from(mode != "path"));
    let replaced = !keep && mode == "path";
    let expected = if release_mask && replaced { NodeId(paths.first().unwrap().as_u64().unwrap()) } else { mask };
    let d = &s.doc().unwrap().doc;
    assert_eq!(clips_by(&s, group), Some(expected), "{mode}, keep={keep}, release_mask={release_mask}");
    assert!(d.node(expected).unwrap().is_clipping_path());
    assert_eq!(d.node(source).is_none(), replaced);
    for path in paths {
        let path = NodeId(path.as_u64().unwrap());
        assert!(matches!(d.node(path).unwrap().kind, NodeKind::Path { .. }));
        assert_eq!(d.node(path).unwrap().is_clipping_path(), path == expected);
    }
    for text in texts {
        let text = NodeId(text.as_u64().unwrap());
        assert!(matches!(&d.node(text).unwrap().kind, NodeKind::Text(t) if matches!(t.kind, vectorcraft_doc::TextKind::Point)));
        assert_eq!(d.node(text).unwrap().is_clipping_path(), text == expected);
    }
    if release_mask {
        let rendered = render(&s);
        assert!(!opaque(&rendered, 2, 2), "release must not expose exterior art");
        assert!((20..80).any(|x| (20..90).any(|y| opaque(&rendered, x, y))), "release must keep visible clipped art");
        if replaced {
            assert!(opaque(&rendered, 50, 60), "the released closed path must clip its interior");
        }
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(clips_by(&s, group), Some(mask));
    assert!(matches!(s.doc().unwrap().doc.node(source).unwrap().kind, NodeKind::Text(_)));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(clips_by(&s, group), Some(expected));
}

#[test]
fn releasing_path_type_preserves_the_clipping_mask() {
    for mode in ["path", "text", "both"] {
        for keep in [false, true] {
            for release_mask in [true, false] {
                check_release_path_type_mask(mode, keep, release_mask);
            }
        }
    }
}

fn check_divide_below_mask(divide_mask: bool) {
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    let (mask, members) = if divide_mask {
        (donut, vec![art, donut])
    } else {
        let mask = id_of(&s.execute("shape.rectangle", &json!({"x":5,"y":5,"width":90,"height":90})).unwrap());
        (mask, vec![donut, mask])
    };
    select(&mut s, &members);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    if !divide_mask {
        select(&mut s, &[art]);
        s.execute("edit.clear", &json!({})).unwrap();
    }
    let cutter = id_of(&s.execute("shape.rectangle", &json!({"x":50,"y":0,"width":50,"height":100})).unwrap());
    select(&mut s, &[cutter]);
    let mut original_parts = vec![];
    s.doc().unwrap().doc.node(donut).unwrap().walk(&mut |n| original_parts.push(n.id));
    assert_eq!(original_parts.len(), 3, "the compound path and its two contours");
    let before = render(&s);
    let result = s.execute("object.path.divideObjectsBelow", &json!({})).unwrap();
    let made: Vec<_> = result["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(donut).is_none(), "the compound must actually be divided");
    assert!(original_parts.iter().all(|id| d.node(*id).is_none()), "no original compound part may preserve the mask by identity");
    assert!(d.node(cutter).is_none(), "the cutter must be consumed");
    let expected = if divide_mask { *made.last().unwrap() } else { mask };
    assert_eq!(clips_by(&s, group), Some(expected));
    assert!(d.node(expected).unwrap().is_clipping_path());
    if divide_mask {
        assert_eq!(made.len(), 3, "two art pieces and one complete replacement mask");
        let replacement = d.node(expected).unwrap();
        assert!(replacement.children().is_some_and(|c| c.len() == 2));
    } else {
        assert_eq!(made.len(), 2);
        assert!(made.iter().all(|id| !d.node(*id).unwrap().is_clipping_path()));
    }
    let after = render(&s);
    assert!(opaque(&after, 20, 50) && opaque(&after, 80, 50), "both halves must remain visible");
    assert!(!opaque(&after, 50, 50), "the compound hole must remain transparent");
    assert!(!opaque(&after, 2, 2), "outside art must stay clipped");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(clips_by(&s, group), Some(mask));
    assert_eq!(render(&s).pixel(80, 50), before.pixel(80, 50));
    assert!(s.doc().unwrap().doc.node(donut).is_some());
    assert!(s.doc().unwrap().doc.node(cutter).is_some());
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(clips_by(&s, group), Some(expected));
    assert_eq!(render(&s).pixel(20, 50), after.pixel(20, 50));
}

#[test]
fn divide_objects_below_preserves_the_complete_mask() {
    check_divide_below_mask(true);
}

#[test]
fn divide_objects_below_keeps_ordinary_art_unmarked() {
    check_divide_below_mask(false);
}

fn check_mask_piece_paint(command: &str) {
    let mut s = session();
    let (art, mask) = art_and_donut(&mut s);
    select(&mut s, &[art, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.edit("Paint the mask", |d, _| {
        d.node_mut(art).unwrap().visible = false;
        d.node_mut(mask).unwrap().appearance = Appearance::default_art().into();
        Ok(())
    })
    .unwrap();
    if command == "object.path.divideObjectsBelow" {
        let cutter = id_of(&s.execute("shape.rectangle", &json!({"x":50,"y":0,"width":50,"height":100})).unwrap());
        select(&mut s, &[cutter]);
    } else {
        select(&mut s, &[mask]);
    }
    let params = if command == "object.path.divideObjectsBelow" { json!({}) } else { json!({"rows":2,"columns":2}) };
    s.execute(command, &params).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(mask).is_none(), "{command} must replace the mask");
    let replacement = d.node(group).unwrap().clipping_path().unwrap();
    assert!(replacement.clip_paint().fill.is_some(), "{command} must retain painted mask pieces");
    let rendered = render(&s);
    assert!(opaque(&rendered, 20, 30) && opaque(&rendered, 80, 30), "{command}: both halves of the mask paint without visible clipped art");
    if command == "object.path.splitIntoGrid" {
        assert!(!opaque(&rendered, 20, 50), "the default row gutter must remain transparent");
    }
    assert!(!opaque(&rendered, 2, 2), "{command}: paint remains within the replacement mask");
}

#[test]
fn divided_masks_keep_their_paint() {
    check_mask_piece_paint("object.path.divideObjectsBelow");
}

#[test]
fn gridded_masks_keep_their_paint() {
    check_mask_piece_paint("object.path.splitIntoGrid");
}

#[test]
fn inherited_marks_do_not_replace_a_deleted_mask() {
    for moved in [false, true] {
        let mut s = session();
        let mut clips = vec![];
        for _ in 0..2 {
            let art = ellipse(&mut s, 0.0, 100.0);
            let mask = ellipse(&mut s, 10.0, 80.0);
            select(&mut s, &[art, mask]);
            let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
            clips.push((group, mask));
        }
        let (source, source_mask) = clips[0];
        let (target, target_mask) = clips[1];
        s.edit("Unrelated mask", |d, _| {
            let copy = if moved { Arc::unwrap_or_clone(d.remove(source_mask)?) } else { d.reid(&d.node(source_mask).unwrap().clone()) };
            d.insert(Some(target), usize::MAX, copy)?;
            d.remove(target_mask)?;
            Ok(())
        })
        .unwrap();
        assert!(!s.doc().unwrap().doc.node(target).unwrap().clips());
        assert_eq!(s.doc().unwrap().doc.node(source).unwrap().clips(), !moved);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, target), Some(target_mask));
        s.execute("edit.redo", &json!({})).unwrap();
        assert!(!s.doc().unwrap().doc.node(target).unwrap().clips());
    }
}

#[test]
fn arranging_a_blend_mask_preserves_the_clicked_art_anchor() {
    for start in [None, Some(0), Some(5), Some(99)] {
        let mut s = session();
        let art = ellipse(&mut s, 0.0, 100.0);
        let mask = ellipse(&mut s, 10.0, 80.0);
        select(&mut s, &[art, mask]);
        let key = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        let other = ellipse(&mut s, 30.0, 20.0);
        select(&mut s, &[key, other]);
        let blend = id_of(&s.execute("object.blend.make", &json!({"steps":1})).unwrap());
        s.edit("Set clicked anchor", |d, _| {
            if let NodeKind::Blend { spec, .. } = &mut d.node_mut(blend).unwrap().kind {
                spec.starts = vec![start, None];
            }
            Ok(())
        })
        .unwrap();
        select(&mut s, &[mask]);
        s.execute("object.arrange.sendToBack", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.node(key).unwrap().children().unwrap()[0].id, mask);
        assert_eq!(clips_by(&s, key), Some(mask));
        let NodeKind::Blend { spec, .. } = &d.node(blend).unwrap().kind else { panic!("blend") };
        let expected = match start {
            Some(0) => Some(4),
            Some(5) => Some(1),
            v => v,
        };
        assert_eq!(spec.starts, vec![expected, None]);
        s.execute("edit.undo", &json!({})).unwrap();
        let NodeKind::Blend { spec, .. } = &s.doc().unwrap().doc.node(blend).unwrap().kind else { panic!("blend") };
        assert_eq!(spec.starts, vec![start, None]);
    }
}

#[test]
fn failed_conversion_does_not_leave_a_mask_replacement() {
    let mut s = session();
    let art = ellipse(&mut s, 0.0, 100.0);
    let mask = ellipse(&mut s, 10.0, 80.0);
    select(&mut s, &[art, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let before = s.doc().unwrap().doc.clone();
    let failed: Result<()> = s.edit("Failed conversion", |d, _| {
        let copy = d.reid(&d.node(mask).unwrap().clone());
        d.clipping_replacements.push((mask, copy.id));
        d.remove(mask)?;
        d.insert(Some(group), 1, copy)?;
        Err(EngineError::NoNode(mask))
    });
    assert!(failed.is_err());
    assert_eq!(*s.doc().unwrap().doc, *before);
    s.edit("Unrelated copy", |d, _| {
        let copy = d.reid(&d.node(mask).unwrap().clone());
        d.remove(mask)?;
        d.insert(Some(group), 1, copy)?;
        Ok(())
    })
    .unwrap();
    assert!(!s.doc().unwrap().doc.node(group).unwrap().clips());
}

#[test]
fn outlining_an_unmarked_mask_keeps_its_conversion_identity() {
    let mut s = session();
    let (art, mask) = art_and_donut(&mut s);
    select(&mut s, &[art, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.edit("Unmarked mask", |d, _| {
        d.move_node(mask, Some(group), 0)?;
        d.node_mut(mask).unwrap().set_clipping_path(false);
        Ok(())
    })
    .unwrap();
    assert!(!s.doc().unwrap().doc.node(mask).unwrap().is_clipping_path());
    assert_eq!(clips_by(&s, group), Some(mask));
    s.execute("paint.setFill", &json!({"ids":[mask.0],"color":"#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[mask.0],"color":"#000000"})).unwrap();
    select(&mut s, &[mask]);
    s.execute("stroke.set", &json!({"weight":2})).unwrap();
    s.execute("object.path.outlineStroke", &json!({})).unwrap();
    let replacement = s.doc().unwrap().selection.objects[0];
    assert_ne!(replacement, mask);
    assert_eq!(clips_by(&s, group), Some(replacement));
    assert!(!opaque(&render(&s), 2, 2));
}

#[test]
fn moving_an_existing_wrapper_does_not_transfer_the_mask() {
    for existing in [false, true] {
        let mut s = session();
        let art = ellipse(&mut s, 0.0, 100.0);
        let mask = ellipse(&mut s, 10.0, 80.0);
        select(&mut s, &[art, mask]);
        let clip = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        let wrapper = id_of(&s.execute("object.newGroup", &json!({})).unwrap());
        if existing {
            s.edit("Move existing wrapper", |d, _| {
                d.move_node(mask, Some(wrapper), 0)?;
                d.move_node(wrapper, Some(clip), usize::MAX)?;
                Ok(())
            })
            .unwrap();
            assert!(!s.doc().unwrap().doc.node(clip).unwrap().clips());
            assert!(!s.doc().unwrap().doc.node(wrapper).unwrap().is_clipping_path());
        } else {
            select(&mut s, &[mask]);
            let wrapped = id_of(&s.execute("object.group", &json!({})).unwrap());
            assert_eq!(clips_by(&s, clip), Some(wrapped));
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(clips_by(&s, clip), Some(mask));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(clip).unwrap().clips(), !existing);
    }
}

#[test]
fn ungrouping_a_group_mask_releases_the_outer_clip() {
    let mut s = session();
    let art = ellipse(&mut s, 0.0, 100.0);
    let a = ellipse(&mut s, 10.0, 20.0);
    let b = ellipse(&mut s, 60.0, 20.0);
    select(&mut s, &[a, b]);
    let mask = id_of(&s.execute("object.group", &json!({})).unwrap());
    // Group masks arise through conversion and native loading.
    let clip = s
        .edit("Group mask fixture", |d, _| {
            let clip = d.alloc_id();
            d.node_mut(mask).unwrap().set_clipping_path(true);
            d.wrap(&[art, mask], |children| Node::new(clip, NodeKind::Group { children, clip: true }))?;
            Ok(clip)
        })
        .unwrap();
    select(&mut s, &[mask]);
    s.execute("object.ungroup", &json!({})).unwrap();
    assert!(!s.doc().unwrap().doc.node(clip).unwrap().clips());
    assert_eq!(child_ids(&s, clip), [art, a, b]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(clips_by(&s, clip), Some(mask));
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(!s.doc().unwrap().doc.node(clip).unwrap().clips());
}

#[test]
fn command_mask_release_cannot_change_a_groups_type() {
    for action in ["move", "delete", "release"] {
        for named in [false, true] {
            let mut s = session();
            let art = ellipse(&mut s, 0.0, 100.0);
            let mask = ellipse(&mut s, 10.0, 80.0);
            select(&mut s, &[art, mask]);
            let clip = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
            s.edit("Image group fixture", |d, _| {
                d.node_mut(art).unwrap().kind = NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
                    key: "missing".into(),
                    width: 10,
                    height: 10,
                    xf: Affine::IDENTITY,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                }));
                let group = d.node_mut(clip).unwrap();
                group.name = Some(if named { vectorcraft_doc::TRACE_NAME } else { "Picture" }.into());
                group.opacity = 0.5;
                Ok(())
            })
            .unwrap();
            select(&mut s, &[if action == "release" { clip } else { mask }]);
            let before = s.doc().unwrap().doc.clone();
            let result = match action {
                "move" => {
                    let layer = s.doc().unwrap().doc.default_layer().unwrap();
                    s.execute("node.move", &json!({"id":mask.0,"parent":layer.0}))
                }
                "delete" => s.execute("edit.clear", &json!({})),
                _ => s.execute("object.clippingMask.release", &json!({})),
            };
            if named {
                assert!(result.unwrap_err().to_string().contains("can make a tracing"));
                assert_eq!(*s.doc().unwrap().doc, *before, "the rejected edit must be atomic");
            } else {
                result.unwrap();
                assert!(!s.doc().unwrap().doc.node(clip).unwrap().clips());
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(clips_by(&s, clip), Some(mask));
            }
            assert!(!vectorcraft_doc::is_trace_group(s.doc().unwrap().doc.node(clip).unwrap()));
        }
    }
}

#[test]
fn compound_member_moves_preserve_a_blends_clicked_anchor() {
    for start in [None, Some(0), Some(6), Some(99)] {
        let mut s = session();
        let a = ellipse(&mut s, 0.0, 20.0);
        let b = ellipse(&mut s, 30.0, 20.0);
        select(&mut s, &[a, b]);
        let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
        let other = ellipse(&mut s, 60.0, 20.0);
        select(&mut s, &[compound, other]);
        let blend = id_of(&s.execute("object.blend.make", &json!({"steps":1})).unwrap());
        s.edit("Set clicked anchor", |d, _| {
            if let NodeKind::Blend { spec, .. } = &mut d.node_mut(blend).unwrap().kind {
                spec.starts = vec![start, None];
            }
            Ok(())
        })
        .unwrap();
        let point = start.and_then(|start| vectorcraft_doc::blend::start_point(s.doc().unwrap().doc.node(compound).unwrap(), start as usize));
        s.execute("node.move", &json!({"id": b.0,"parent":compound.0,"index":0})).unwrap();
        let d = &s.doc().unwrap().doc;
        let NodeKind::Blend { spec, .. } = &d.node(blend).unwrap().kind else { panic!("blend") };
        let expected = match start {
            Some(0) => Some(4),
            Some(6) => Some(2),
            v => v,
        };
        assert_eq!(spec.starts, vec![expected, None]);
        assert_eq!(spec.starts[0].and_then(|start| vectorcraft_doc::blend::start_point(d.node(compound).unwrap(), start as usize)), point);
        s.execute("edit.undo", &json!({})).unwrap();
        let NodeKind::Blend { spec, .. } = &s.doc().unwrap().doc.node(blend).unwrap().kind else { panic!("blend") };
        assert_eq!(spec.starts, vec![start, None]);
    }
}

/// Hidden geometry cannot change the measurement of the visible overlap.
#[test]
fn review_hidden_effects_leave_empty_overlap_bounds_empty() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let a = ellipse(&mut s, 20.0, 20.0);
    let b = ellipse(&mut s, 35.0, 20.0);
    let hidden = ellipse(&mut s, 0.0, 90.0);
    let mask = group_of(&mut s, &[a, b, hidden]);
    select(&mut s, &[art, mask]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 100}, "ids": [hidden.0], "item": null})).unwrap();
    s.edit("hide member", |d, _| {
        d.node_mut(hidden).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    let n = s.doc().unwrap().doc.node(g).unwrap();
    assert!(n.geometric_bounds().is_none() && n.visual_bounds().is_none(), "a hidden effect cannot give empty geometry a box");
    assert!(s.transform_box(&[g]).is_none(), "Transform also has no box when the mask has no overlap");
    s.edit("make members overlap", |d, _| {
        d.node_mut(b).unwrap().transform(Affine::translate((-15.0, -15.0)), false);
        Ok(())
    })
    .unwrap();
    let bounds = s.doc().unwrap().doc.node(g).unwrap().geometric_bounds().expect("visible overlap");
    assert_eq!(s.transform_box(&[g]).unwrap().rect, bounds, "Transform measures the mask's overlap");
}

/// Rectangular probes retain the common filled region in Preview, including across nested masks.
/// Outline view draws the art past the mask, so a marquee there touches it whatever the region.
#[test]
fn review_marquee_requires_a_common_region_in_preview() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 4.1, "y": 4.1, "width": 0.4, "height": 0.4})).unwrap());
    let triangle = |s: &mut Session, pts: &[(f64, f64)]| {
        id_of(
            &s.execute("path.create", &json!({"closed": true, "anchors": pts.iter().map(|(x,y)| json!({"x": x, "y": y})).collect::<Vec<_>>()}))
                .unwrap(),
        )
    };
    let a = triangle(&mut s, &[(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)]);
    let b = triangle(&mut s, &[(10.0, 10.0), (4.0, 10.0), (10.0, 4.0)]);
    let mask = group_of(&mut s, &[a, b]);
    select(&mut s, &[art, mask]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let in_view = |s: &Session, outline: bool| {
        vectorcraft_doc::hit::marquee_in_view(&s.doc().unwrap().doc, craft_geom::Rect::new(3.0, 3.0, 8.0, 8.0), None, true, outline, false)
    };
    let picked = |s: &Session| {
        assert!(in_view(s, true).contains(&art), "Outline view draws the art past the mask");
        in_view(s, false)
    };
    assert!(!picked(&s).contains(&art), "disjoint triangles cannot expose the art");
    assert!(in_view(&s, true).contains(&a), "the clipping contours remain editable even without an overlap");
    s.edit("hide second member", |d, _| {
        d.node_mut(b).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    assert!(picked(&s).contains(&art), "the first triangle exposes the art alone");
    s.edit("hide both members", |d, _| {
        d.node_mut(a).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    assert!(!picked(&s).contains(&art), "an empty mask exposes nothing");
}

/// Cleanup keeps mask geometry in both scopes but removes ordinary unpainted art.
#[test]
fn review_cleanup_preserves_unpainted_mask_descendants() {
    for scope in ["document", "selection"] {
        let mut s = session();
        let (_, _, members, _) = group_mask(&mut s, 40.0);
        let loose = id_of(&s.execute("shape.rectangle", &json!({"x": 0,"y": 0,"width": 2,"height": 2})).unwrap());
        s.execute("paint.setFill", &json!({"ids": [loose.0],"none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [loose.0],"none": true})).unwrap();
        select(&mut s, &[members[0], members[1], loose]);
        s.execute("addon.cleanup.fix", &json!({"scope": scope, "kinds": ["unpainted"]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert!(members.iter().all(|m| d.node(*m).is_some()), "mask descendants survive in {scope}");
        assert!(d.node(loose).is_none(), "ordinary unpainted artwork is removed");
    }
}

/// Raw mask bounds must not delete artwork exposed by a mask effect.
#[test]
fn review_cleanup_keeps_reshaped_masks() {
    let mut s = session();
    let (art, mask, _, g) = group_mask(&mut s, 40.0);
    s.edit("move artwork", |d, _| {
        d.node_mut(art).unwrap().transform(Affine::translate((100.0, 0.0)), false);
        Ok(())
    })
    .unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 100}, "ids": [mask.0], "item": null})).unwrap();
    s.execute("addon.cleanup.fix", &json!({"scope": "document", "kinds": ["needlessClipGroups"]})).unwrap();
    assert!(s.doc().unwrap().doc.node(g).is_some(), "visible shifted art keeps its wrapper");
    s.edit("remove effect", |d, _| {
        d.node_mut(mask).unwrap().appearance.effects.clear();
        Ok(())
    })
    .unwrap();
    s.execute("addon.cleanup.fix", &json!({"scope": "document", "kinds": ["needlessClipGroups"]})).unwrap();
    assert!(s.doc().unwrap().doc.node(g).is_none(), "once the effect is removed the artwork is truly hidden");
    let mut empty = session();
    let (_, _, _, empty_group) = group_mask(&mut empty, 70.0);
    empty.execute("addon.cleanup.fix", &json!({"scope": "document", "kinds": ["needlessClipGroups"]})).unwrap();
    assert!(empty.doc().unwrap().doc.node(empty_group).is_none(), "an empty evaluated overlap can be removed");
    let mut plain = session();
    let art = id_of(&plain.execute("shape.rectangle", &json!({"x": 80,"y": 0,"width": 10,"height": 10})).unwrap());
    let mask = id_of(&plain.execute("shape.rectangle", &json!({"x": 0,"y": 0,"width": 10,"height": 10})).unwrap());
    select(&mut plain, &[art, mask]);
    let g = id_of(&plain.execute("object.clippingMask.make", &json!({})).unwrap());
    plain.execute("addon.cleanup.fix", &json!({"scope": "document", "kinds": ["needlessClipGroups"]})).unwrap();
    assert!(plain.doc().unwrap().doc.node(g).is_none(), "disjoint plain masks still clean up");
}

/// Cleanup removes a clip group whose clipping path Offset Path shrinks to nothing, also where the
/// hidden art covers the origin of the page, and keeps one of which part is left.
#[test]
fn cleanup_removes_a_clip_group_whose_path_is_shrunk_to_nothing() {
    for (offset, kept) in [(-2, true), (-20, false)] {
        let mut s = session();
        let art = id_of(&s.execute("shape.rectangle", &json!({"x": -30, "y": -30, "width": 60, "height": 60})).unwrap());
        let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap());
        select(&mut s, &[art, mask]);
        let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        s.execute("effect.apply", &json!({"effect": "path.offsetPath", "params": {"offset": offset}, "ids": [mask.0], "item": null})).unwrap();
        s.execute("addon.cleanup.fix", &json!({"scope": "document", "kinds": ["needlessClipGroups"]})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(g).is_some(), kept, "offset by {offset}");
    }
}

/// Cleanup removes a clip group whose clipping path is a lone anchor over its art, or a compound path
/// of one, and keeps one whose clipping path is a triangle there.
#[test]
fn cleanup_removes_a_clip_group_whose_path_has_no_segments() {
    let anchor = craft_geom::Point::new(20.0, 20.0);
    let triangle = [anchor, craft_geom::Point::new(40.0, 20.0), craft_geom::Point::new(20.0, 40.0)];
    for compound in [false, true] {
        for (points, kept) in [(vec![anchor], false), (triangle.to_vec(), true)] {
            let mut s = session();
            let art = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 60, "height": 60})).unwrap());
            let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap());
            select(&mut s, &[art, mask]);
            let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
            s.edit("replace the clipping path", |d, _| {
                let path = craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&points, true)]);
                if compound {
                    let member = Node::path(d.alloc_id(), path, Appearance::default());
                    let clip = d.node_mut(mask).unwrap();
                    clip.kind = NodeKind::Compound { children: vec![Arc::new(member)], rule: Default::default() };
                    clip.set_clipping_path(true);
                } else {
                    *d.node_mut(mask).unwrap().path_data_mut().unwrap() = path;
                }
                Ok(())
            })
            .unwrap();
            s.execute("addon.cleanup.fix", &json!({"scope": "document", "kinds": ["needlessClipGroups"]})).unwrap();
            assert_eq!(s.doc().unwrap().doc.node(g).is_some(), kept, "compound {compound}, {} anchors", points.len());
        }
    }
}

/// Make Clipping Mask marks the clipping path whatever its kind (a compound path and type too, which
/// had no mark), so that the clip group knows it wherever it is; Release, Ungroup, Deep Ungroup and
/// the Layers panel's button take the mark off.
#[test]
fn the_clipping_path_is_marked_whatever_its_kind_until_the_clip_goes() {
    let marked = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().is_clipping_path();
    // A compound path, then Release.
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert!(marked(&s, donut) && !marked(&s, art));
    assert_eq!(clips_by(&s, g), Some(donut));
    select(&mut s, &[g]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    assert!(!marked(&s, donut), "Release takes it off");
    // Copies of a standalone mask are ordinary artwork.
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    select(&mut s, &[donut]);
    let result = s.execute("edit.duplicate", &json!({})).unwrap();
    let copy = NodeId(result["ids"][0].as_u64().unwrap());
    assert!(marked(&s, donut));
    assert!(!marked(&s, copy));
    select(&mut s, &[donut]);
    s.execute("object.arrange.sendToCurrentLayer", &json!({})).unwrap();
    assert!(!marked(&s, donut));
    // Type, then Ungroup.
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    select(&mut s, &[art, t]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert!(marked(&s, t) && !marked(&s, art));
    assert_eq!(clips_by(&s, g), Some(t));
    select(&mut s, &[g]);
    s.execute("object.ungroup", &json!({})).unwrap();
    assert!(!marked(&s, t), "Ungroup takes it off");
    // A compound path, then Deep Ungroup with its clip groups.
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("addon.cleanup.deepUngroup", &json!({"includeClipGroups": true, "ids": [g.0]})).unwrap();
    assert!(!marked(&s, donut), "Deep Ungroup takes it off");
    // The Layers panel's button: the layer's top object, a compound path, clips the layer.
    let mut s = session();
    let (_, donut) = art_and_donut(&mut s);
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
    assert!(marked(&s, donut));
    assert_eq!(clips_by(&s, layer), Some(donut));
    s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
    assert!(!marked(&s, donut), "releasing the layer's clip takes it off");
}
