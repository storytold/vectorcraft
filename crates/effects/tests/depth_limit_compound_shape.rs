//! A compound shape too deep in a file becomes one path of the area it draws.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use craft_geom::{FillRule, Rect, shapes};
use vectorcraft_doc::depth::MAX_DEPTH;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, ShapeMode};

/// The path `Document::limit_depth` makes of a compound shape is the area the canvas draws for it,
/// with curves, four members of different modes and a hidden one.
#[test]
fn the_path_of_a_limited_compound_shape_is_the_area_the_canvas_draws() {
    let member = |id, x, y, mode| {
        let mut n = Node::path(NodeId(id), shapes::ellipse(Rect::new(x, y, x + 40.0, y + 30.0)), Appearance::default());
        n.extras_mut().shape_mode = mode;
        n
    };
    let mut hidden = member(5, 10.0, 0.0, ShapeMode::Subtract);
    hidden.visible = false;
    let members = [
        hidden,
        member(1, 0.0, 0.0, ShapeMode::Intersect),
        member(2, 25.0, 5.0, ShapeMode::Add),
        member(3, 10.0, 15.0, ShapeMode::Subtract),
        member(4, 30.0, 10.0, ShapeMode::Exclude),
    ];
    let mut shape = Node::group(NodeId(10), members.into_iter().map(Arc::new).collect());
    shape.extras_mut().compound_shape = true;
    let drawn = vectorcraft_effects::compound_shape_area(None, &shape, None).expect("an area");
    assert!(craft_pathops::area(&drawn, FillRule::NonZero) > 100.0, "the modes leave art");

    // The shape is MAX_DEPTH deep: in the layer and the groups around it.
    let art = (0..MAX_DEPTH as u64 - 2).fold(Arc::new(shape), |art, i| Arc::new(Node::group(NodeId(100 + i), vec![art])));
    let mut doc = Document::new(100.0, 100.0);
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(art);
    assert!(doc.limit_depth());
    assert_eq!(doc.node(NodeId(10)).and_then(Node::path_data), Some(&drawn));
}
