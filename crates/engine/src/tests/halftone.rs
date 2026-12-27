//! Object → Vector Halftone.

use serde_json::json;
use vectorcraft_doc::{AppearanceItem, Node};

use crate::tests_adjust::session;
use crate::*;

#[test]
fn a_kept_clip_outline_is_a_plain_path_of_the_region() {
    use craft_geom::{Affine, Rect, Shape, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, ImageObject, NodeKind, StrokeLayer};
    use vectorcraft_render::effects::clip_outline;

    // The stroke's own effect makes the region wider than the square.
    let mut stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::WHITE), 1.0));
    stroke.effects_mut().push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
    let mut square = Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), Appearance::default());
    square.appearance.items.push(stroke);
    let xf = Affine::translate((25.0, 25.0));
    let image = ImageObject { key: "photo".into(), width: 10, height: 5, xf, link: None, placement: Default::default(), pixels: None };
    let image = Node::new(NodeId(2), NodeKind::Image(Box::new(image)));
    let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Dots".into(), xf });
    let mut clip = Node::group(NodeId(4), [square, image, instance.clone()].map(std::sync::Arc::new).to_vec());
    // The 3D effect draws a symbol on its front and leaves the region as it is.
    let graphics = json!({"graphics": [{"symbol": "Dots", "face": "front"}]});
    clip.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: graphics, visible: true });
    clip.visible = false;

    let bounds = |n: &Node| clip_outline(n).unwrap().0.bounding_box();
    let before = bounds(&clip);
    assert!(before.width() > 21.0, "{before:?}");
    crate::cmd::fileio::keep_clip_outline(&mut clip);
    let after = bounds(&clip);
    assert!((after.x0 - before.x0).abs() + (after.y0 - before.y0).abs() + (after.x1 - before.x1).abs() + (after.y1 - before.y1).abs() < 1e-6);
    assert!(matches!(clip.kind, NodeKind::Path { .. }) && !clip.visible, "{:?}", clip.kind);
    assert!(clip.appearance.items.is_empty() && clip.appearance.effects.is_empty());

    // A symbol instance clips to nothing.
    let mut nothing = instance;
    nothing.set_clipping_path(true);
    crate::cmd::fileio::keep_clip_outline(&mut nothing);
    assert!(nothing.is_clipping_path(), "it still clips, wherever it lies among the members");
    assert!(nothing.children().is_some_and(|c| c.is_empty()), "{:?}", nothing.kind);
}

#[test]
fn the_art_an_svg_writes_keeps_a_hidden_clipping_path_without_its_paint() {
    use vectorcraft_doc::NodeKind;

    // The clipping path below the art it clips, then on top of it.
    for (clip, expected) in [(0, [(false, true), (true, false)]), (2, [(true, false), (false, true)])] {
        let mut s = session();
        let ids: Vec<NodeId> = (0..3)
            .map(|i| {
                let square = s.execute("shape.rectangle", &json!({"x": 20 + 10 * i, "y": 20, "width": 20, "height": 20})).unwrap();
                NodeId(square["id"].as_u64().unwrap())
            })
            .collect();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut members: Vec<_> = ids.iter().map(|id| doc.remove(*id).unwrap()).collect();
        // The clipping path and the member at the other end are hidden.
        for i in [0, 2] {
            std::sync::Arc::make_mut(&mut members[i]).visible = false;
        }
        std::sync::Arc::make_mut(&mut members[clip]).set_clipping_path(true);
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: members, clip: true });
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let written = crate::cmd::links::svg_written_art(doc, false, false).to_document();
        let mut kept = vec![];
        written.walk(|n| {
            if n.clips() {
                kept.extend(n.children().unwrap().iter().map(|c| (c.visible, c.appearance.items.is_empty())));
            }
        });
        assert_eq!(kept, expected, "clipping path at {clip}");
    }
}
