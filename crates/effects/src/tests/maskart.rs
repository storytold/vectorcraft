//! The object budget of the art that opacity masks show ([`draw_mask_art`]).

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, OpacityMask, Symbol};

use super::fx;
use crate::draw_mask_art;

/// A filled and stroked rectangle with a Transform effect that makes three copies.
fn copied(id: u64) -> Node {
    let black = Paint::solid(Color::BLACK);
    let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(black.clone(), black, 1.0));
    for item in &mut n.appearance.items {
        item.effects_mut().push(fx("distort.transform", json!({"moveH": 20, "copies": 3})));
    }
    n
}

/// A rectangle whose opacity mask shows `art`.
fn masked(id: u64, art: Node) -> Node {
    let shape = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 10.0));
    let mut n = Node::path(NodeId(id), shape, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    n
}

fn mask_count(n: &Node) -> u64 {
    n.extras().mask.as_ref().unwrap().art.count_with_masks() as u64
}

/// The objects that geometry effects add to mask art come out of the budget, in the mask itself and
/// in the art of a symbol it shows. A mask that needs more than is left stays as it is, and so do
/// the masks after it.
#[test]
fn objects_that_geometry_effects_add_to_masks_come_from_the_budget() {
    let mut d = Document::new(100.0, 100.0);
    d.symbols.push(Symbol { name: "Copied".into(), art: Arc::new(copied(3)), dynamic: false });

    let source = masked(1, copied(2));
    let mut n = source.clone();
    let mut left = 1000;
    draw_mask_art(&d, &mut n, &mut left);
    let added = mask_count(&n) - mask_count(&source);
    assert!(added > 1, "the fill and the stroke become objects of their own");
    assert_eq!(left, 1000 - added, "the objects the effects add to the mask");

    let mut shown = masked(1, Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Copied".into(), xf: Affine::IDENTITY }));
    let mut left = 1000;
    draw_mask_art(&d, &mut shown, &mut left);
    // The art of the symbol is charged whole, before its effects add to it.
    assert_eq!(left, 1000 - mask_count(&shown), "the objects of the symbol's art and those its effects add");

    let mut pair = Node::group(NodeId(9), vec![Arc::new(source.clone()), Arc::new(masked(5, copied(6)))]);
    let mut left = 2 * added - 1;
    draw_mask_art(&d, &mut pair, &mut left);
    let counts: Vec<_> = pair.children().unwrap().iter().map(|c| mask_count(c)).collect();
    assert_eq!(counts, [mask_count(&n), mask_count(&source)], "only the first mask fits");
    assert_eq!(left, 0, "a refused mask ends the budget");
}
