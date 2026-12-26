//! A symbol instance that scales the strokes in its art ([`Node::art_stroke_scale`]) draws them at
//! that weight, and the renderer does not reuse the art it placed for another instance of the same
//! symbol at the same transform.

use crate::*;
use craft_geom::shapes;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Node, NodeId, Symbol};

/// A 100 × 100 document whose symbol "Frame" is a group holding an unfilled square from 10 to 30
/// with a 2 pt black stroke, and one instance of it scaled by 2 (the square's left side at x = 20),
/// with the instance's id.
fn doc() -> (Document, NodeId) {
    let mut d = Document::new(100.0, 100.0);
    let square = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0),
    );
    let art = Node::group(d.alloc_id(), vec![Arc::new(square)]);
    d.symbols.push(Symbol { dynamic: false, name: "Frame".into(), art: Arc::new(art) });
    let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Frame".into(), xf: Affine::scale(2.0) });
    let id = inst.id;
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, inst).unwrap();
    (d, id)
}

fn alpha(img: &Rendered, x: usize, y: usize) -> u8 {
    img.pixels[(y * 100 + x) * 4 + 3]
}

#[test]
fn an_instance_draws_the_strokes_in_its_art_scaled() {
    let mut r = Renderer::new();
    let render = |r: &mut Renderer, d: &Document| r.render(d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    // The 2 pt stroke of the left side covers x 19 to 21; scaled by 3 it covers 17 to 23.
    let (thin, id) = doc();
    let drawn = render(&mut r, &thin);
    assert_eq!(alpha(&drawn, 20, 40), 255, "the stroke draws");
    assert_eq!(alpha(&drawn, 17, 40), 0, "a 2 pt stroke stops at x = 19");
    // The same symbol art and transform, drawn by the same renderer: the art placed for the first
    // instance is not drawn again for this one.
    let mut thick = thin.clone();
    thick.node_mut(id).unwrap().scale_art_strokes(3.0);
    let drawn = render(&mut r, &thick);
    assert_eq!(alpha(&drawn, 17, 40), 255, "the 6 pt stroke reaches x = 17");
    assert_eq!(alpha(&drawn, 15, 40), 0, "and stops there");
}
