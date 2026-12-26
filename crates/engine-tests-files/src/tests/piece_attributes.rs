//! An object that its effects make into several pieces. The group of the pieces alone has the object's
//! SVG id, data, events, link and slice options, in SVG and PDF export and after Expand Appearance.

use std::sync::Arc;

use craft_geom::{FillRule, Rect, shapes};
use serde_json::json;
use vectorcraft_doc::{Document, Effect, Node, NodeKind};

use super::shadow_attributes::{Make, document, filled, filled_and_stroked, holders, marked, session, svg, text, written};

fn fx(id: &str, params: serde_json::Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// `n` with a Transform effect that makes a copy below it, clear of it.
fn copied(mut n: Node) -> Node {
    n.appearance.effects.push(fx("distort.transform", json!({"moveV": 80, "copies": 1})));
    n
}

fn copied_path(d: &mut Document) -> Node {
    copied(filled_and_stroked(d))
}

/// A compound path of two rectangles, filled and stroked.
fn copied_compound(d: &mut Document) -> Node {
    let outer = filled_and_stroked(d);
    let hole = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 50.0, 90.0, 80.0)), Default::default());
    let appearance = outer.appearance.clone();
    let mut n = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(hole)], rule: FillRule::EvenOdd });
    n.appearance = appearance;
    copied(n)
}

fn copied_type(d: &mut Document) -> Node {
    copied(text(d))
}

/// A path whose fill is written as an image that the fill's own Transform effect moves.
fn moved_fill_image(d: &mut Document) -> Node {
    let mut n = filled_and_stroked(d);
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
    let fill = n.appearance.items.iter_mut().find(|i| i.is_fill()).unwrap();
    fill.effects_mut().extend([fx("rasterize", raster), fx("distort.transform", json!({"moveH": 30}))]);
    n
}

const PIECES: [(&str, Make); 4] =
    [("path", copied_path), ("compound path", copied_compound), ("type", copied_type), ("fill image", moved_fill_image)];

#[test]
fn an_object_written_as_pieces_has_its_attributes_once() {
    for (what, make) in PIECES {
        let (mut s, id) = session(|d| marked(make(d), "sun"));
        let doc = document(&s);
        // The art PDF export writes: raster effects as images, then geometry effects as paths.
        let flat = crate::flatten_raster_effects(&doc).unwrap_or_else(|| doc.clone());
        let baked = vectorcraft_render::effects::bake_document(&flat).unwrap_or(flat);
        assert_eq!(holders(&baked), (vec![id], vec![id]), "{what}");
        let group = baked.node(id).unwrap();
        assert_eq!(group.children().map(|pieces| pieces.len()), Some(2), "{what}");
        assert_eq!(group.extras().attrs, doc.node(id).unwrap().extras().attrs, "{what}");
        let text = svg(&mut s);
        assert_eq!(written(&text), [1; 4], "{what}: {text}");
        assert!(text.contains("<g id=\"sun\""), "{what}: on the group: {text}");
    }
}

#[test]
fn expand_appearance_leaves_the_attributes_on_the_group_of_pieces() {
    for (what, make) in PIECES {
        let (mut s, id) = session(|d| marked(make(d), "sun"));
        let before = document(&s);
        s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
        let doc = document(&s);
        assert_eq!(holders(&doc), (vec![id], vec![id]), "{what}");
        let group = doc.node(id).unwrap();
        assert!(matches!(group.kind, NodeKind::Group { .. }), "{what}: {:?}", group.kind);
        assert_eq!(group.extras().attrs, before.node(id).unwrap().extras().attrs, "{what}");
        assert_eq!(doc.object_slices().len(), 1, "{what}: one slice");
    }
}

/// Data that a tool reads from a path itself, such as its fold angle, stays on the paths the object
/// becomes, and the rest of the attributes goes to their group alone.
#[test]
fn data_that_tools_keep_on_a_path_stays_on_the_pieces() {
    let angle = ("vc-fold-angle".to_string(), "45".to_string());
    for (what, command) in [("Expand Appearance", "effect.expandAppearance"), ("Outline Stroke", "object.path.outlineStroke")] {
        let (mut s, id) = session(|d| {
            let mut n = marked(copied_path(d), "sun");
            n.edit_attrs(|a| a.data.push(angle.clone()));
            n
        });
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute(command, &json!({})).unwrap();
        let doc = document(&s);
        let (mut folded, mut linked) = (0, 0);
        doc.walk(|n| {
            let Some(a) = n.extras().attrs.as_deref() else { return };
            linked += usize::from(!a.url.is_empty());
            if matches!(n.kind, NodeKind::Path { .. }) {
                folded += 1;
                assert_eq!(a.data, [angle.clone()], "{what}");
                assert!(a.svg_id.is_none() && a.events.is_empty(), "{what}");
            }
        });
        assert!(folded > 0, "{what}: the paths keep the angle");
        assert_eq!(linked, 1, "{what}");
        assert_eq!(written(&svg(&mut s)), [1; 4], "{what}");
    }
}

/// One fill that a Transform effect moves is one path in the file, with the object's attributes.
#[test]
fn an_object_that_stays_one_piece_keeps_its_attributes() {
    let (mut s, id) = session(|d| {
        let mut n = marked(filled(d), "sun");
        n.appearance.effects.push(fx("distort.transform", json!({"moveH": 30})));
        n
    });
    let baked = vectorcraft_render::effects::bake_document(&document(&s)).unwrap();
    assert_eq!(holders(&baked), (vec![id], vec![id]));
    assert!(matches!(baked.node(id).unwrap().kind, NodeKind::Path { .. }));
    let text = svg(&mut s);
    assert_eq!(written(&text), [1; 4], "{text}");
}
