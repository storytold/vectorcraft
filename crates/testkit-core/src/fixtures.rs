//! Documents in known states, built without the engine.

use std::sync::Arc;

use craft_geom::{PathData, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind};

/// Build documents directly (without the engine), e.g. for render tests.
pub struct DocBuilder {
    /// The document so far.
    pub doc: Document,
    /// The layer that new art goes into.
    pub layer: NodeId,
}

impl DocBuilder {
    /// A `w` × `h` document, whose first layer takes the art.
    pub fn new(w: f64, h: f64) -> Self {
        let doc = Document::new(w, h);
        let layer = doc.layers[0].id;
        Self { doc, layer }
    }
    /// An id for a node that the caller makes.
    pub fn alloc(&mut self) -> NodeId {
        self.doc.alloc_id()
    }
    /// A path node (not inserted).
    pub fn path_node(&mut self, path: PathData, appearance: Appearance) -> Node {
        let id = self.alloc();
        Node::path(id, path, appearance)
    }
    /// A filled, unstroked rectangle node (not inserted).
    pub fn rect_node(&mut self, r: Rect, fill: Color) -> Node {
        self.path_node(shapes::rectangle(r), Appearance::basic(Paint::solid(fill), Paint::None, 0.0))
    }
    /// Append `node` at the top of the current layer.
    pub fn add(&mut self, node: Node) -> NodeId {
        let l = self.layer;
        self.doc.insert(Some(l), usize::MAX, node).expect("insert")
    }
    /// Add a filled rectangle; `f` may tweak the node first.
    pub fn rect(&mut self, r: Rect, fill: Color, f: impl FnOnce(&mut Node)) -> NodeId {
        let mut n = self.rect_node(r, fill);
        f(&mut n);
        self.add(n)
    }
    /// Add any path with an appearance; `f` may tweak the node first.
    pub fn path(&mut self, path: PathData, appearance: Appearance, f: impl FnOnce(&mut Node)) -> NodeId {
        let mut n = self.path_node(path, appearance);
        f(&mut n);
        self.add(n)
    }
    /// Add a group of `children` (bottom first). With `clip`, the first child is the clipping path.
    pub fn group(&mut self, mut children: Vec<Node>, clip: bool) -> NodeId {
        if clip && let Some(NodeKind::Path { clipping, .. }) = children.first_mut().map(|n| &mut n.kind) {
            *clipping = true;
        }
        let id = self.alloc();
        let mut g = Node::group(id, children.into_iter().map(Arc::new).collect());
        if let NodeKind::Group { clip: c, .. } = &mut g.kind {
            *c = clip;
        }
        self.add(g)
    }
    /// Add a new layer and make it current.
    pub fn layer(&mut self, name: &str) -> NodeId {
        self.layer = self.doc.add_layer(Some(name));
        self.layer
    }
    /// The document as built.
    pub fn build(self) -> Document {
        self.doc
    }
}

/// Objects that draw something other than their own paths, each with what it is: a square with a Zig
/// Zag, one that a Transform effect copies, a compound shape that excludes where its two squares
/// overlap, and a square with a 3D Extrude. They draw within (0, 0) to (100, 100) or near it.
pub fn live_art() -> Vec<(&'static str, Node)> {
    let square = |id, at: f64| {
        let fill = Appearance::basic(Paint::solid(Color::rgb(0.9, 0.8, 0.2)), Paint::None, 0.0);
        Node::path(NodeId(id), shapes::rectangle(Rect::new(at, at, at + 30.0, at + 30.0)), fill)
    };
    let with = |effect: &str, params: Value| {
        let mut n = square(500, 20.0);
        n.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
        n
    };
    let mut front = square(502, 35.0);
    front.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Exclude;
    let mut excluded = Node::group(NodeId(500), vec![Arc::new(square(501, 20.0)), Arc::new(front)]);
    excluded.extras_mut().compound_shape = true;
    excluded.appearance.set_fill(Paint::solid(Color::rgb(0.9, 0.8, 0.2)));
    vec![
        ("Zig Zag", with("distort.zigZag", json!({"size": 4, "ridges": 3}))),
        ("Transform copy", with("distort.transform", json!({"moveH": 35, "copies": 1}))),
        ("Exclude", excluded),
        ("3D Extrude", with("threeD.extrude", json!({"depth": 20, "position": "isometricTop"}))),
    ]
}

/// A 200 × 200 pt document with a square painted by pattern "Tile", whose 100 pt tile holds `art`.
pub fn tiled(art: Node) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let mut def = vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
    d.patterns.push(def);
    insert_square(&mut d, Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tile"), Paint::None, 0.0), None);
    d
}

/// A 200 × 200 pt document with a red square whose opacity mask is `art`.
pub fn masked(art: Node) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    insert_square(&mut d, red, Some(vectorcraft_doc::OpacityMask::new(art, true)));
    d
}

/// Put a 180 pt square into the layer of 200 × 200 pt document `d`.
fn insert_square(d: &mut Document, appearance: Appearance, mask: Option<vectorcraft_doc::OpacityMask>) {
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 190.0, 190.0)), appearance);
    n.extras_mut().mask = mask.map(Box::new);
    let layer = d.default_layer();
    d.insert(layer, 0, n).unwrap();
}

/// All nodes of a document other than layers and ruler guides, in paint order.
pub fn art_nodes(doc: &Document) -> Vec<&Node> {
    let mut v = Vec::new();
    doc.walk(|n| {
        if !n.is_layer() && !n.is_ruler_guide() {
            v.push(n)
        }
    });
    v
}

/// Ids of the top-level art (direct children of layers other than ruler guides), bottom first.
pub fn top_level_ids(doc: &Document) -> Vec<NodeId> {
    doc.layers.iter().flat_map(|l| l.children().into_iter().flatten().filter(|n| !n.is_ruler_guide()).map(|n| n.id)).collect()
}

/// Every node id (layers included), paint order.
pub fn all_ids(doc: &Document) -> Vec<NodeId> {
    let mut v = Vec::new();
    doc.walk(|n| v.push(n.id));
    v
}
