//! Commands that transform several objects leave them the opacity mask they share.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{Appearance, CharStyle, Node, NodeId, NodeKind, OpacityMask, PatternDef, TextObject};

use crate::Session;

/// A session with two selected rectangles that share an opacity mask, whose art is a square and type
/// that a pattern paints.
fn session_with_shared_mask() -> (Session, [NodeId; 2]) {
    session_with_shared_mask_at([20, 200])
}

/// [`session_with_shared_mask`] with the left edges of the rectangles at `xs`.
fn session_with_shared_mask_at(xs: [i32; 2]) -> (Session, [NodeId; 2]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let ids = xs.map(|x| {
        let made = s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 30, "height": 20})).unwrap();
        NodeId(made["id"].as_u64().unwrap())
    });
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let square = |id| {
        let art = Appearance::basic(pattern_paint("Dots"), Paint::None, 0.0);
        Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), art)
    };
    let dot = square(d.alloc_id());
    d.patterns.push(PatternDef::new("Dots", vec![Arc::new(Node { appearance: Appearance::default_art().into(), ..dot })]));
    let text = TextObject::point(Point::ZERO, "H", CharStyle { fill: pattern_paint("Dots"), ..CharStyle::default() });
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    let members = vec![Arc::new(square(d.alloc_id())), Arc::new(text)];
    let mask = OpacityMask::new(Node::group(d.alloc_id(), members), true);
    for id in ids {
        d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask.clone()));
    }
    s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
    (s, ids)
}

/// The art of the opacity masks of `ids`.
fn mask_arts(s: &Session, ids: [NodeId; 2]) -> [Arc<Node>; 2] {
    let d = &s.doc().unwrap().doc;
    ids.map(|id| d.node(id).unwrap().extras().mask.as_deref().unwrap().art.clone())
}

fn pattern_xf(paint: &Paint) -> Affine {
    match paint {
        Paint::Pattern { xf, .. } => *xf,
        paint => panic!("not a pattern: {paint:?}"),
    }
}

/// Move and Scale transform the art of a shared opacity mask once.
#[test]
fn transformed_objects_go_on_sharing_an_opacity_mask() {
    for (command, params, square) in [
        ("object.move", json!({"dx": 12, "dy": 0}), Rect::new(12.0, 0.0, 22.0, 10.0)),
        ("object.scale", json!({"sx": 200, "origin": [0, 0]}), Rect::new(0.0, 0.0, 20.0, 20.0)),
    ] {
        let (mut s, ids) = session_with_shared_mask();
        s.execute(command, &params).unwrap();
        let [a, b] = mask_arts(&s, ids);
        assert!(Arc::ptr_eq(&a, &b), "{command}");
        assert_eq!(a.children().unwrap()[0].geometric_bounds(), Some(square), "{command}");
    }
}

/// The other commands that transform each object by itself leave two objects in one place, which take
/// the same transform, the opacity mask they share.
#[test]
fn objects_in_one_place_go_on_sharing_an_opacity_mask() {
    for (command, params) in [
        ("object.transformEach", json!({"moveH": 12})),
        ("object.align", json!({"horizontal": "right", "to": "artboard"})),
        ("object.setBounds", json!({"basis": "page", "x": 80, "reference": 0})),
        ("object.makePixelPerfect", json!({})),
        ("object.slice.move", json!({"dx": 12, "dy": 0})),
        ("artboard.move", json!({"index": 0, "dx": 12, "dy": 0, "moveArt": true})),
        ("artboard.rearrange", json!({"indices": [0], "at": [60, 40]})),
        ("addon.arrange.match", json!({"size": "both", "source": "top"})),
    ] {
        let (mut s, ids) = session_with_shared_mask_at([20, 20]);
        // The edges of a 1 point stroke are off the pixel grid here.
        s.execute("stroke.set", &json!({"weight": 1})).unwrap();
        if command == "object.slice.move" {
            s.execute("object.slice.make", &json!({})).unwrap();
        }
        if command == "addon.arrange.match" {
            let source = s.execute("shape.rectangle", &json!({"x": 300, "y": 100, "width": 60, "height": 50})).unwrap();
            s.execute("select.set", &json!({"ids": [ids[0].0, ids[1].0, source["id"]]})).unwrap();
        }
        let square = |s: &Session| mask_arts(s, ids).map(|art| art.children().unwrap()[0].geometric_bounds());
        let before = square(&s);
        s.execute(command, &params).unwrap();
        let [a, b] = mask_arts(&s, ids);
        assert!(Arc::ptr_eq(&a, &b), "{command}");
        assert_ne!(square(&s), before, "{command}");
    }
}

/// A pixel-aligned path in a shared opacity mask snaps once, and the mask stays shared when the
/// move leaves nothing to snap.
#[test]
fn objects_go_on_sharing_an_opacity_mask_that_snaps_to_the_pixel_grid() {
    let (mut s, ids) = session_with_shared_mask();
    let mut square = (*mask_arts(&s, ids)[0].children().unwrap()[0]).clone();
    square.extras_mut().pixel_aligned = true;
    let mask = OpacityMask::new(square, true);
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for id in ids {
        d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask.clone()));
    }
    for (dx, left) in [(12.0, 12.0), (0.3, 12.0), (2.6, 15.0)] {
        s.execute("object.move", &json!({"dx": dx, "dy": 0})).unwrap();
        let [a, b] = mask_arts(&s, ids);
        assert!(Arc::ptr_eq(&a, &b), "moved by {dx}");
        assert_eq!(a.geometric_bounds(), Some(Rect::new(left, 0.0, left + 10.0, 10.0)), "moved by {dx}");
    }
}

/// With Transform Objects off, the pattern tiles in a shared opacity mask move once, those on the
/// characters of type included.
#[test]
fn objects_go_on_sharing_an_opacity_mask_whose_pattern_tiles_move() {
    let (mut s, ids) = session_with_shared_mask();
    s.execute("object.move", &json!({"dx": 12, "dy": 0, "objects": false, "patterns": true})).unwrap();
    let [a, b] = mask_arts(&s, ids);
    assert!(Arc::ptr_eq(&a, &b));
    let [square, text] = [0, 1].map(|i| &a.children().unwrap()[i]);
    let NodeKind::Text(t) = &text.kind else { panic!("expected type") };
    let moved = Affine::translate((12.0, 0.0));
    assert_eq!([&square.appearance.fill().unwrap().paint, &t.runs[0].style.fill].map(pattern_xf), [moved, moved]);
}
