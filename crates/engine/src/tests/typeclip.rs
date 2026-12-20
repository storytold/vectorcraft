//! Type that clips a group, outlined where it stands: it clips by its letters and paints as it did.

use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, Node, NodeKind, TextObject};
use vectorcraft_render::{Rendered, Renderer};

use crate::*;

/// A clip group in a document, by what its clipping type has.
pub(crate) struct TypeClip {
    pub name: String,
    pub session: Session,
    /// The clip group.
    pub mask: NodeId,
}

/// A change to the type that clips.
type Change = fn(&mut TextObject);

fn bars(t: &mut TextObject) {
    for r in &mut t.runs {
        (r.style.underline, r.style.strikethrough) = (true, true);
    }
}

fn painted(t: &mut TextObject) {
    bars(t);
    for r in &mut t.runs {
        r.style.fill = Paint::solid(Color::from_hex("#ff0000").unwrap());
        (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::from_hex("#00a000").unwrap()), 3.0);
    }
}

/// Scaled unevenly: the outlines of its characters' strokes are shapes of their own.
fn uneven(t: &mut TextObject) {
    painted(t);
    t.xf *= Affine::scale_non_uniform(1.0, 1.5);
}

fn color_glyphs(t: &mut TextObject) {
    for r in &mut t.runs {
        (r.style.font_family, r.style.font_style) = (vectorcraft_text::test_fonts::colr_family(false).into(), "Regular".into());
    }
}

fn framed(t: &mut TextObject) {
    painted(t);
    let paint = |hex| Paint::solid(Color::from_hex(hex).unwrap());
    t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(paint("#ffff00"), paint("#ff00ff"), 4.0)));
}

/// Clip groups of a blue rectangle, with type of each kind as the clipping path and in a group or
/// repeat that is the clipping path, flat and on a perspective plane. The caller holds
/// [`crate::adding_fonts`].
pub(crate) fn type_clips() -> Vec<TypeClip> {
    vectorcraft_text::FontDb::global().add_font(vectorcraft_text::test_fonts::colr_font(false).unwrap());
    let kinds: [(&str, Change); 5] = [("bars", bars), ("painted", painted), ("uneven", uneven), ("color glyphs", color_glyphs), ("framed", framed)];
    let mut out = vec![];
    for (kind, change) in kinds {
        for (holder, perspective) in [(None, false), (None, true), (Some("group"), false), (Some("group"), true), (Some("repeat.grid"), false)] {
            // Type with a painted frame does not go on a plane.
            if perspective && kind == "framed" {
                continue;
            }
            let (session, mask) = type_clip(change, kind == "framed", holder, perspective);
            out.push(TypeClip { name: format!("{kind}, in {holder:?}, perspective {perspective}"), session, mask });
        }
    }
    out
}

/// A clip group of type with `change`, the type `area` type, in what `object.{holder}` makes of it
/// and on a `perspective` plane.
fn type_clip(change: Change, area: bool, holder: Option<&str>, perspective: bool) -> (Session, NodeId) {
    let id = |v: serde_json::Value| NodeId(v["id"].as_u64().unwrap());
    let (mut s, rect) = crate::tests_persp_select::persp_session();
    s.execute("edit.clear", &json!({"ids": [rect.0]})).unwrap();
    let art = id(s.execute("shape.rectangle", &json!({"x": 400, "y": 250, "width": 300, "height": 250})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [art.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [art.0]})).unwrap();
    let mut params = json!({"x": 430, "y": 400, "text": "HE O", "size": 64});
    if area {
        params["area"] = json!({"width": 200, "height": 80});
    }
    let text = id(s.execute("text.create", &params).unwrap());
    if perspective {
        s.execute("perspective.attach", &json!({"ids": [text.0], "plane": "right"})).unwrap();
    }
    let mut clip = text;
    if let Some(holder) = holder {
        s.execute("select.set", &json!({"ids": [text.0]})).unwrap();
        clip = id(s.execute(&format!("object.{holder}"), &json!({})).unwrap());
    }
    // Make Clipping Mask takes no live object: a path stands in for it.
    let live = holder.is_some_and(|h| h.starts_with("repeat")).then_some(clip);
    if live.is_some() {
        clip = id(s.execute("shape.rectangle", &json!({"x": 400, "y": 250, "width": 20, "height": 20})).unwrap());
    }
    let mask = id(s.execute("object.clippingMask.make", &json!({"ids": [art.0, clip.0]})).unwrap());
    s.edit("Clipping type", |d, _| {
        if let Some(live) = live {
            let mut n = d.remove(live)?;
            Arc::make_mut(&mut n).set_clipping_path(true);
            d.node_mut(mask).unwrap().children_mut().unwrap()[0] = n;
        }
        let Some(NodeKind::Text(t)) = d.node_mut(text).map(|n| &mut n.kind) else { panic!("type") };
        change(t);
        t.cached_bounds = None;
        Ok(())
    })
    .unwrap();
    (s, mask)
}

/// The clip group `mask` of `d` as a clipping layer, its art in a sublayer and a ruler guide above
/// it: the guide's id.
pub(crate) fn as_clipping_layer(d: &mut Document, mask: NodeId) -> NodeId {
    let guide = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 10.0, angle: 0.0, artboard: None });
    let id = guide.id;
    let members = d.node(mask).unwrap().children().unwrap().to_vec();
    let mut sublayer = Node::layer(d.alloc_id(), "Art", vectorcraft_doc::LayerColor::Preset(1));
    *sublayer.children_mut().unwrap() = members[1..].to_vec();
    let layer = Arc::make_mut(&mut d.layers[0]);
    *layer.children_mut().unwrap() = vec![members[0].clone(), Arc::new(sublayer), Arc::new(guide)];
    layer.set_clips(true);
    id
}

/// The part of `d` the fixtures draw in, over white at 1 px per point.
pub(crate) fn picture(d: &Document) -> Rendered {
    Renderer::new().render_region(d, Rect::new(380.0, 230.0, 720.0, 520.0), 1.0, true)
}

/// `Err` names `what` when `a` and `b` show different art: more than a few pixels differ by more
/// than a fourth of the range, as the antialiased edges of an outlined stroke do from the stroke's.
pub(crate) fn same_look(what: &str, a: &Rendered, b: &Rendered) -> std::result::Result<(), String> {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let pixels = a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0);
    let off = pixels.filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 64)).count();
    if off <= 16 { Ok(()) } else { Err(format!("{what}: {off} pixels")) }
}

/// `n` holds no type.
pub(crate) fn outlined(n: &Node) -> bool {
    let mut text = false;
    n.walk(&mut |c| text |= matches!(c.kind, NodeKind::Text(_)));
    !text
}

/// Convert All Text to Outlines, with and without the strokes, leaves a clip group of opaque art
/// looking as it did: the bars, color glyph art, strokes and frame of the type do not clip, and
/// what the type paints stays.
#[test]
fn flattening_type_that_clips_keeps_its_region_and_paint() {
    let _fonts = adding_fonts();
    let mut wrong = vec![];
    for strokes in [false, true] {
        for TypeClip { name, session: mut s, mask, .. } in type_clips() {
            let before = picture(&s.doc().unwrap().doc);
            let r = s.execute("object.flattenTransparency", &json!({"ids": [mask.0], "textToOutlines": true, "strokesToOutlines": strokes})).unwrap();
            assert_eq!(r["ids"], json!([mask.0]), "{name}: the clip group keeps its id");
            let doc = &s.doc().unwrap().doc;
            vectorcraft_testkit::invariants::check_document(doc).unwrap();
            assert!(outlined(doc.node(mask).unwrap()), "{name}");
            let mut marks = vec![];
            doc.node(mask).unwrap().walk(&mut |n| marks.extend(n.extras().clip_wrapper.then_some(n.id)));
            wrong.extend(same_look(&format!("{name}, strokes {strokes}"), &before, &picture(doc)).err());
            // Release Clipping Mask takes the clip group apart, as it did before.
            assert_eq!(marks.len(), 1, "{name}: one clip group has the mark of Make Clipping Mask");
            assert!(doc.node(marks[0]).unwrap().clips(), "{name}");
            s.execute("select.set", &json!({"ids": [marks[0].0]})).unwrap();
            s.execute("object.clippingMask.release", &json!({})).unwrap();
            assert!(s.doc().unwrap().doc.node(marks[0]).is_none(), "{name}");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Give the clip group `mask` of `d` an overprinting fill and stroke of its own.
pub(crate) fn paint_group(d: &mut Document, mask: NodeId) {
    let paint = |hex| Paint::solid(Color::from_hex(hex).unwrap());
    let mut own = vectorcraft_doc::Appearance::basic(paint("#00ffff"), paint("#804000"), 20.0);
    own.items.iter_mut().for_each(|i| *i.overprint_mut() = true);
    d.node_mut(mask).unwrap().appearance = own.into();
}

/// The fill and stroke of a clip group itself stay inside the letters of the type that clips it,
/// and lose their overprints with Preserve Overprints off.
#[test]
fn flattening_type_that_clips_a_painted_group_keeps_the_groups_paint_inside_the_letters() {
    let _fonts = adding_fonts();
    let mut wrong = vec![];
    for TypeClip { name, session: mut s, mask } in type_clips() {
        s.edit("Paint the group", |d, _| {
            paint_group(d, mask);
            Ok(())
        })
        .unwrap();
        let before = picture(&s.doc().unwrap().doc);
        s.execute("object.flattenTransparency", &json!({"ids": [mask.0], "textToOutlines": true, "preserveOverprints": false})).unwrap();
        let doc = &s.doc().unwrap().doc;
        wrong.extend(same_look(&name, &before, &picture(doc)).err());
        let (mut own, mut overprints) = (false, false);
        doc.node(mask).unwrap().walk(&mut |n| {
            own |= n.children().is_some() && !n.appearance.items.is_empty();
            overprints |= n.appearance.items.iter().any(|i| i.overprint());
        });
        if !own || overprints {
            wrong.push(format!("{name}: own paint {own}, overprints {overprints}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Flattening the type in a repeat that clips gives the path that takes the repeat's place, and
/// the art flattened with it.
#[test]
fn flattening_type_in_a_live_object_that_clips_gives_the_region() {
    let _fonts = adding_fonts();
    for TypeClip { name, session: mut s, mask } in type_clips().into_iter().filter(|c| c.name.contains("repeat")) {
        let children = s.doc().unwrap().doc.node(mask).unwrap().children().unwrap().clone();
        let mut text = None;
        children[0].walk(&mut |n| text = text.or(matches!(n.kind, NodeKind::Text(_)).then_some(n.id.0)));
        let r = s.execute("object.flattenTransparency", &json!({"ids": [text, children[1].id.0], "textToOutlines": true})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let region = doc.node(mask).unwrap().children().unwrap()[0].id.0;
        assert_eq!(r["ids"], json!([region, children[1].id.0]), "{name}");
    }
}

/// Type that a clip group clips keeps its paint when that group is itself a clipping path, which it
/// is no part of.
#[test]
fn flattening_type_inside_a_clip_group_that_clips_keeps_its_paint() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let text = id(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap());
    let rect = json!({"x": 0, "y": 0, "width": 100, "height": 80});
    let inner = id(s.execute("shape.rectangle", &rect).unwrap());
    let inner = id(s.execute("object.clippingMask.make", &json!({"ids": [text, inner]})).unwrap());
    let art = id(s.execute("shape.rectangle", &rect).unwrap());
    let outer = s
        .edit("Clip by the clip group", |d, _| {
            let nodes = [d.remove(NodeId(inner))?, d.remove(NodeId(art))?];
            let outer = d.alloc_id();
            let mut group = Node::group(outer, nodes.to_vec());
            group.set_clips(true);
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(group));
            Ok(outer)
        })
        .unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [outer.0], "textToOutlines": true})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(inner)).unwrap().clone();
    let letters = &n.children().unwrap()[1];
    let mut painted = false;
    letters.walk(&mut |c| painted |= c.path_data().is_some() && c.appearance.items.iter().any(|i| i.is_fill()));
    assert!(outlined(letters) && painted, "{letters:#?}");
}

/// Type that is hidden or locked stays so as outlines.
#[test]
fn flattening_hidden_type_to_outlines_keeps_it_hidden_and_locked() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let text = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap());
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [text.0, rect]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.edit("Hide", |d, _| {
        let n = d.node_mut(text).unwrap();
        (n.visible, n.locked) = (false, true);
        Ok(())
    })
    .unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [group.0], "textToOutlines": true})).unwrap();
    let outlines = s.doc().unwrap().doc.node(group).unwrap().children().unwrap()[0].clone();
    assert!(outlined(&outlines));
    assert_eq!((outlines.visible, outlines.locked), (false, true));
}

/// The members of the clip group keep their ids, and one undo brings the type back.
#[test]
fn flattening_type_that_clips_keeps_the_clipped_art_and_undoes_in_one_step() {
    let _fonts = adding_fonts();
    for TypeClip { name, session: mut s, mask, .. } in type_clips() {
        let before = Document::clone(&s.doc().unwrap().doc);
        let art = before.node(mask).unwrap().children().unwrap()[1].id;
        s.execute("object.flattenTransparency", &json!({"ids": [mask.0], "textToOutlines": true})).unwrap();
        assert!(s.doc().unwrap().doc.node(art).is_some(), "{name}: the rectangle stays");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(mask), before.node(mask), "{name}");
    }
}
