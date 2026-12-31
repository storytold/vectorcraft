//! Documents with brushed strokes and placed files with brushes of their own, for the writers' tests.

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use vectorcraft_brush::{Brush, BrushKind, Calligraphic};
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::placed_document::{PlacedDocument, prime};
use vectorcraft_doc::{Appearance, Document, ImageBlob, LinkInfo, Node, NodeId, NodeKind};

/// The page of the samples' documents and placed files.
const PAGE: Rect = Rect::new(0.0, 0.0, 300.0, 100.0);

/// The round Calligraphic brush `name`, `size` points across.
fn nib(name: &str, size: f64) -> Brush {
    Brush { name: name.into(), kind: BrushKind::Calligraphic(Calligraphic { size, ..Default::default() }) }
}

/// A document that holds the round brushes `brushes`, by name and size, and no art.
pub(crate) fn with_nibs(brushes: &[(&str, f64)]) -> Document {
    let mut doc = Document::new(PAGE.width(), PAGE.height());
    vectorcraft_brush::store(&mut doc, &brushes.iter().map(|(name, size)| nib(name, *size)).collect::<Vec<_>>());
    doc
}

/// A black outline 1 pt wide with the brush `brush` of a rectangle 40 × 40 pt at (`x`, 30).
pub(crate) fn brushed(doc: &mut Document, brush: &str, x: f64) -> Node {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some(brush.into());
    Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 30.0, x + 40.0, 70.0)), look)
}

/// Put `node` in front on the first layer of `doc`.
pub(crate) fn put(doc: &mut Document, node: Node) {
    doc.insert(doc.default_layer(), usize::MAX, node).unwrap();
}

/// The file `source` placed over the page of `doc`, drawn as `art`. `key` is its own among the tests.
pub(crate) fn place(doc: &mut Document, source: Document, art: Vec<Node>, key: &str) {
    let node = placed(doc, source, art, key);
    put(doc, node);
}

/// The object that [`place`] puts in `doc`, which gets the file but not the object.
pub(crate) fn placed(doc: &mut Document, source: Document, art: Vec<Node>, key: &str) -> Node {
    let placed = PlacedDocument {
        link: LinkInfo::new("brushes.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: PAGE.width(),
        height: PAGE.height(),
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
    let art = Node::group(NodeId(0), art.into_iter().map(Arc::new).collect());
    prime(&placed, blob.bytes.clone(), (source, art, PAGE));
    doc.images.insert(placed.key.clone(), blob);
    Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)))
}
