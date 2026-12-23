//! Clipping sets with any clip shape (M3.26): Make Clipping Mask takes a compound path or text on
//! top and Release gives it back; compound holes, even-odd fills, text outlines and imported
//! multi-shape clip paths clip on screen, and the SVG and PDF output clip the same way.

use serde_json::{Value, json};
use vectorcraft_render::Rendered;

use crate::*;

pub(crate) fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

pub(crate) fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn ellipse(s: &mut Session, x: f64, w: f64) -> NodeId {
    id_of(&s.execute("shape.ellipse", &json!({"x": x, "y": x, "width": w, "height": w})).unwrap())
}

pub(crate) fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

/// The active document's 100×100 artboard, rendered transparent.
pub(crate) fn render(s: &Session) -> Rendered {
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 100, 100, Affine::IDENTITY, &Default::default())
}

pub(crate) fn opaque(r: &Rendered, x: u32, y: u32) -> bool {
    r.pixel(x, y)[3] > 128
}

/// The document exported as `format` and opened again, rendered.
fn reopened(s: &mut Session, format: &str) -> Rendered {
    let data = s.execute("document.export", &json!({"format": format})).unwrap()["dataBase64"].clone();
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
    let d = &s.doc().unwrap().doc;
    let NodeKind::Group { children, clip: true } = &d.node(g).unwrap().kind else { panic!("a clip group") };
    assert_eq!(children[0].id, donut);
    assert!(matches!(children[0].kind, NodeKind::Compound { .. }) && children[0].appearance.fill_paint().is_none());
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
    let d = &s.doc().unwrap().doc;
    let NodeKind::Text(text) = &d.node(t).unwrap().kind else { panic!("still text") };
    assert!(text.runs.iter().all(|r| r.style.fill.is_none() && r.style.stroke.is_none()), "the clipping path loses its paint");
    // Across the middle of the "O": clear, ring, the counter (clear), ring, clear.
    let cy = ((b.y0 + b.y1) / 2.0) as u32;
    let r = render(&s);
    let row: Vec<bool> = (0..100).map(|x| opaque(&r, x, cy)).collect();
    assert_eq!(row.windows(2).filter(|w| w[0] != w[1]).count(), 4, "{row:?}");
    let probes: Vec<(u32, u32)> = (0..100).step_by(3).map(|x| (x, cy)).collect();
    assert_outputs_agree(&mut s, &probes);
    // Text clips clicks by its frame.
    assert_eq!(hit(&s, (b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0), Some(art));
    assert!(b.x1 < 95.0, "{b:?}");
    assert_eq!(hit(&s, b.x1 + 3.0, (b.y0 + b.y1) / 2.0), None, "beside the text");
    // An effect that does not reshape it, such as a drop shadow, leaves clicks on its frame.
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": {}, "ids": [t.0], "item": null})).unwrap();
    assert_eq!(hit(&s, (b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0), Some(art), "in the counter, with a drop shadow");
    // Release gives the text back.
    select(&mut s, &[g]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.node(t).unwrap().kind, NodeKind::Text(_)));
}

#[test]
fn a_hidden_member_of_a_clipping_group_leaves_clicks_on_the_type_frame() {
    // The clipping path is a group of an "O" and a hidden rectangle with a Transform effect. The
    // hidden rectangle does not clip, so clicks inside the clip group still count the type by its
    // frame, the counter of the "O" included.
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
    let middle = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    assert_eq!(leaf(middle.0, middle.1), Some(art), "in the counter, inside the frame");
    assert_eq!(leaf(b.x1 + 3.0, middle.1), None, "beside the text");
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
    select(&mut s, &[g]);
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    select(&mut s, &[g]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let n = d.node(g).expect("the clip group stays");
    assert!(matches!(n.kind, NodeKind::Group { clip: false, .. }) && (n.opacity - 0.5).abs() < 1e-6);
    assert_eq!(child_ids(&s, g)[0], mask, "the clipping group stays its bottom member");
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

#[test]
fn arranging_inside_a_clip_group_keeps_the_clipping_path_at_the_bottom() {
    // #3188: Send to Back on clipped art made it the clipping path, and the group showed nothing.
    let mut s = session();
    let rect =
        |s: &mut Session, x: f64, y: f64, w: f64| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": w})).unwrap());
    let a = rect(&mut s, 0.0, 0.0, 50.0);
    let b = rect(&mut s, 50.0, 50.0, 50.0);
    let clip = ellipse(&mut s, 20.0, 60.0);
    select(&mut s, &[a, b, clip]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert_eq!(child_ids(&s, g), [clip, a, b]);
    let send = |s: &mut Session, ids: &[NodeId], cmd: &str| {
        select(s, ids);
        s.execute(cmd, &json!({})).unwrap();
    };

    send(&mut s, &[b], "object.arrange.sendToBack");
    assert_eq!(child_ids(&s, g), [clip, b, a], "the art goes just above the clipping path");
    let r = render(&s);
    assert!(opaque(&r, 40, 40) && opaque(&r, 60, 60), "both pieces of art still show inside the clip");
    assert!(!opaque(&r, 5, 5), "and are still clipped");

    send(&mut s, &[a], "object.arrange.sendBackward");
    assert_eq!(child_ids(&s, g), [clip, a, b]);
    send(&mut s, &[a], "object.arrange.sendBackward");
    assert_eq!(child_ids(&s, g), [clip, a, b], "the lowest art stays above the clipping path");
    send(&mut s, &[a, b], "object.arrange.sendToBack");
    assert_eq!(child_ids(&s, g), [clip, a, b], "several pieces of art keep their order");

    // The clipping path itself stays where it is: moving it up would make art the clip.
    for cmd in ["object.arrange.bringForward", "object.arrange.bringToFront"] {
        send(&mut s, &[clip], cmd);
        assert_eq!(child_ids(&s, g), [clip, a, b], "{cmd}");
    }
    send(&mut s, &[clip, a], "object.arrange.bringToFront");
    assert_eq!(child_ids(&s, g), [clip, b, a], "the art selected with it still moves");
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

/// Make Clipping Mask marks compound paths and type. Releasing or ungrouping the clip clears the mark.
#[test]
fn the_clipping_path_is_marked_whatever_its_kind_until_the_clip_goes() {
    let marked = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().is_clipping_path();
    // A compound path, then Release.
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert!(marked(&s, donut) && !marked(&s, art));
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
    // Clear keeps the existing first-member fallback and marks the fallback object.
    let mut s = session();
    let (_, donut) = art_and_donut(&mut s);
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    select(&mut s, &[donut, t]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("edit.clear", &json!({"ids": [t.0]})).unwrap();
    assert!(marked(&s, donut));
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("edit.clear", &json!({"ids": [donut.0]})).unwrap();
    assert!(marked(&s, art));
    // Grouping the mask transfers its mark to the parent that now clips.
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    select(&mut s, &[art, donut]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    select(&mut s, &[donut]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert!(marked(&s, g) && !marked(&s, donut));
    s.execute("object.ungroup", &json!({})).unwrap();
    assert!(marked(&s, donut));
    // The middle object becomes the first member when the two ends are wrapped together.
    let mut s = session();
    let (art, donut) = art_and_donut(&mut s);
    let front = ellipse(&mut s, 5.0, 25.0);
    select(&mut s, &[art, front, donut]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    assert!(marked(&s, front));
    select(&mut s, &[donut, front]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert!(marked(&s, art) && !marked(&s, g) && !marked(&s, front));
    // Type, then Ungroup.
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let t = id_of(&s.execute("text.create", &json!({"x": 5, "y": 80, "text": "O", "size": 90})).unwrap());
    select(&mut s, &[art, t]);
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert!(marked(&s, t) && !marked(&s, art));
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
    s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
    assert!(!marked(&s, donut), "releasing the layer's clip takes it off");
}
