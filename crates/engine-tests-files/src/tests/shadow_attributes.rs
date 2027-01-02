//! An object whose shadow is written as an image goes in a group with that image. The group alone has
//! the object's SVG id, data, events, link and slice options, in SVG and PDF export and after Expand
//! Appearance.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, ColorMode, Document, Effect, ImageBlob, ImageObject, Node, NodeKind, TextObject};

use crate::*;

/// Makes an object without effects or attributes.
pub(super) type Make = fn(&mut Document) -> Node;

pub(super) fn filled(d: &mut Document) -> Node {
    let red = Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(40.0, 40.0, 100.0, 90.0)), Appearance::basic(red, Paint::None, 0.0))
}

fn see_through(d: &mut Document) -> Node {
    let mut n = filled(d);
    n.opacity = 0.5;
    n
}

pub(super) fn filled_and_stroked(d: &mut Document) -> Node {
    let mut n = filled(d);
    n.appearance = Appearance::default_art_for_mode(ColorMode::Cmyk).into();
    n
}

fn image(d: &mut Document) -> Node {
    d.images.insert("pic".into(), ImageBlob::new("image/png", crate::tests_links::png(40, 30, [60, 160, 255])));
    let image = ImageObject {
        key: "pic".into(),
        width: 40,
        height: 30,
        xf: Affine::translate((40.0, 50.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))
}

pub(super) fn text(d: &mut Document) -> Node {
    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 60.0, ..Default::default() };
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(40.0, 90.0), "HH", style))))
}

fn clip_group(d: &mut Document) -> Node {
    let art = filled(d);
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 50.0, 90.0, 80.0)), Appearance::default());
    clip.set_clipping_path(true);
    Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true })
}

/// `n` with an SVG id, a data attribute, an event, a link and slice options.
pub(super) fn marked(mut n: Node, id: &str) -> Node {
    n.edit_attrs(|a| {
        a.svg_id = Some(id.into());
        a.data = vec![("role".into(), "star".into())];
        a.events = vec![("onclick".into(), "hit()".into())];
        a.url = "https://example.com/".into();
    });
    n.extras_mut().slice = Some(Box::default());
    n
}

/// `n` with a shadow that no SVG filter draws in a CMYK document, so that it is written as an image.
fn shadowed(mut n: Node) -> Node {
    let params = json!({"shade": "darkness", "darkness": 25, "x": 6, "y": 6, "blur": 0, "opacity": 100, "mode": "normal"});
    n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
    n
}

/// A session on a CMYK document that holds what `make` makes, and the id of that object.
pub(super) fn session(make: impl FnOnce(&mut Document) -> Node) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let mut id = NodeId(0);
    s.edit("Object", |d, _| {
        d.color_mode = ColorMode::Cmyk;
        let n = make(d);
        id = n.id;
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, n).unwrap();
        Ok(())
    })
    .unwrap();
    (s, id)
}

pub(super) fn document(s: &Session) -> Document {
    (*s.doc().unwrap().doc).clone()
}

/// The ids of the objects in `d` with attributes, and of those with slice options.
pub(super) fn holders(d: &Document) -> (Vec<NodeId>, Vec<NodeId>) {
    let (mut attrs, mut slices) = (vec![], vec![]);
    d.walk(|n| {
        attrs.extend(n.extras().attrs.is_some().then_some(n.id));
        slices.extend(n.extras().slice.is_some().then_some(n.id));
    });
    (attrs, slices)
}

/// How often `svg` has the id `sun` (or a numbered one of it), the data attribute, the event and a link.
pub(super) fn written(svg: &str) -> [usize; 4] {
    [" id=\"sun", " data-role=\"", " onclick=\"", "<a "].map(|what| svg.matches(what).count())
}

pub(super) fn svg(s: &mut Session) -> String {
    let r: Value = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    r["text"].as_str().unwrap().to_string()
}

#[test]
fn an_object_over_the_image_of_its_shadow_leaves_its_attributes_on_the_group() {
    let kinds: [(&str, Make); 5] = [("path", filled), ("opacity", see_through), ("image", image), ("type", text), ("clip group", clip_group)];
    for (what, make) in kinds {
        let (mut s, id) = session(|d| shadowed(marked(make(d), "sun")));
        let doc = document(&s);
        let flats = [("SVG", crate::cmd::rasterfx::flatten_pixel_effects(&doc)), ("PDF", crate::flatten_raster_effects(&doc))];
        for (format, flat) in flats {
            let flat = flat.unwrap();
            assert_eq!(holders(&flat), (vec![id], vec![id]), "{what}, {format}");
            let group = flat.node(id).unwrap();
            assert!(matches!(group.kind, NodeKind::Group { clip: false, .. }), "{what}, {format}: a group with the image");
            assert_eq!(group.extras().attrs, doc.node(id).unwrap().extras().attrs, "{what}, {format}");
        }
        let text = svg(&mut s);
        assert_eq!(written(&text), [1; 4], "{what}: {text}");
        assert!(text.contains("<g id=\"sun\""), "{what}: on the group: {text}");
    }
}

/// Without a shadow the object has its attributes itself. A plain group takes the image of its shadow
/// among its members, which keep their own attributes.
#[test]
fn attributes_stay_where_no_group_is_added() {
    let (mut s, _) = session(|d| marked(filled(d), "sun"));
    let text = svg(&mut s);
    assert_eq!(written(&text), [1; 4], "{text}");

    let (mut s, id) = session(|d| {
        let mut member = marked(filled(d), "moon");
        // SVG has no link inside a link.
        member.edit_attrs(|a| a.url.clear());
        shadowed(marked(Node::group(d.alloc_id(), vec![Arc::new(member)]), "sun"))
    });
    let doc = document(&s);
    let member = doc.node(id).unwrap().children().unwrap()[0].id;
    let flat = crate::cmd::rasterfx::flatten_pixel_effects(&doc).unwrap();
    assert_eq!(holders(&flat), (vec![id, member], vec![id, member]));
    let text = svg(&mut s);
    assert_eq!(written(&text), [1, 2, 2, 1], "{text}");
    assert_eq!(text.matches(" id=\"moon\"").count(), 1, "{text}");
}

#[test]
fn expand_appearance_leaves_the_attributes_and_the_slice_on_one_object() {
    let kinds: [(&str, Make); 3] = [("path", filled), ("fill and stroke", filled_and_stroked), ("clip group", clip_group)];
    for (what, make) in kinds {
        let (mut s, id) = session(|d| shadowed(marked(make(d), "sun")));
        s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
        let doc = document(&s);
        assert!(doc.node(id).unwrap().appearance.effects.is_empty(), "{what}: expanded");
        assert_eq!(holders(&doc), (vec![id], vec![id]), "{what}");
        assert_eq!(doc.object_slices().len(), 1, "{what}: one slice");
    }
}

/// A path over the image of its shadow keeps the data that tools read from the path itself, such as its
/// fold angle, and the rest of the attributes goes to the group alone.
#[test]
fn a_path_over_the_image_of_its_shadow_keeps_its_fold_angle() {
    let angle = ("vc-fold-angle".to_string(), "45".to_string());
    let (mut s, id) = session(|d| {
        let mut n = marked(filled(d), "sun");
        n.edit_attrs(|a| a.data.push(angle.clone()));
        shadowed(n)
    });
    s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    let doc = document(&s);
    let mut paths = 0;
    doc.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            paths += 1;
            let a = n.extras().attrs.as_deref().expect("the path has its angle");
            assert_eq!(a.data, std::slice::from_ref(&angle));
            assert!(a.svg_id.is_none() && a.events.is_empty() && a.url.is_empty());
        }
    });
    assert_eq!(paths, 1);
    assert_eq!(written(&svg(&mut s)), [1; 4]);
}
