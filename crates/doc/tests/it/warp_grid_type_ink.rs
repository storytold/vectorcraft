//! A warp grid kept before type's measure is registered is built again once it is, even when the
//! registered inputs number is 0. The original node also serves as the cache key when a Repeat
//! measures warped type. The test runs in a process of its own: it registers the measure for the whole
//! process.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect};
use vectorcraft_doc::live::{EnvelopeOptions, set_type_ink, warp_grid};
use vectorcraft_doc::{CharStyle, EnvelopeKind, Node, NodeId, NodeKind, TextObject};

use crate::own_process::in_own_process;

/// A measure that gives every type the same box, well away from its laid-out box.
fn fixed_ink(_: &TextObject, _: Affine, _: Option<(craft_geom::Homography, Affine)>) -> Option<Rect> {
    Some(Rect::new(0.0, 0.0, 400.0, 300.0))
}

fn no_inputs() -> u64 {
    0
}

/// An arc warp around `t`, its content in a new `Arc`.
fn warp_of(t: &TextObject) -> Node {
    let content = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(t.clone()))));
    let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    Node::new(
        NodeId(2),
        NodeKind::Envelope {
            content: vec![content],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions::NEW,
            frame: Box::new(Affine::IDENTITY),
        },
    )
}

#[test]
fn a_warp_grid_kept_before_the_type_measure_is_built_again() {
    if !in_own_process("warp_grid_type_ink::a_warp_grid_kept_before_the_type_measure_is_built_again") {
        return;
    }
    let t = TextObject::point(Point::new(100.0, 100.0), "Type", CharStyle::default());
    let n = warp_of(&t);
    let before = warp_grid(&n);
    set_type_ink(fixed_ink, no_inputs);
    let fresh = warp_grid(&warp_of(&t));
    assert!(fresh.is_some());
    assert_ne!(fresh, before, "the registered measure moves the grid");
    assert_eq!(warp_grid(&n), fresh, "the grid kept from before the registration is built again");
    // A group uses glyph bounds, while an interlaced container keeps its geometric text bounds.
    let mut boxes = Vec::new();
    for interlaced in [false, true] {
        let text = Arc::new(Node::new(NodeId(3), NodeKind::Text(Box::new(t.clone()))));
        let kind = if interlaced { NodeKind::Intertwine { children: vec![text] } } else { NodeKind::Group { children: vec![text], clip: false } };
        let mut envelope = warp_of(&t);
        let NodeKind::Envelope { content, .. } = &mut envelope.kind else { panic!("envelope") };
        *content = vec![Arc::new(Node::new(NodeId(4), kind))];
        let expected = envelope.geometric_bounds();
        assert!(expected.is_some());
        let boundary = Arc::new(Node::path(
            NodeId(5),
            craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)),
            vectorcraft_doc::Appearance::default_art(),
        ));
        let repeat = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(envelope)], boundary);
        assert_eq!(repeat.source_bounds(), expected, "interlaced={interlaced}");
        boxes.push(expected);
    }
    assert_ne!(boxes[0], boxes[1], "the container text rules must stay distinct");
    warped_repeat_source_caches_original_text_node();
}

fn warped_repeat_source_caches_original_text_node() {
    let t = TextObject::point(Point::new(100.0, 100.0), "Repeated type", CharStyle::default());
    let mut envelope = warp_of(&t);
    let NodeKind::Envelope { content, frame, .. } = &mut envelope.kind else { panic!("envelope") };
    **frame = Affine::rotate(0.3);
    let text = Arc::clone(&content[0]);
    let boundary =
        Arc::new(Node::path(NodeId(5), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)), vectorcraft_doc::Appearance::default_art()));
    let mut repeat = vectorcraft_doc::RepeatSpec::repeater(vec![], boundary);
    repeat.source.insert(0, Arc::new(envelope));
    assert_eq!(Arc::weak_count(&text), 0, "the fixture must start without a glyph-bounds entry");
    let first = repeat.source_bounds();
    assert!(first.is_some());
    assert_eq!(repeat.source_bounds(), first);
    assert!(Arc::weak_count(&text) > 0, "the glyph-bounds cache must hold the original text's identity");
}
