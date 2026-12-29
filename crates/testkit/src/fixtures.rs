//! Sessions and documents in known states.

use std::sync::Arc;

use craft_geom::{PathData, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind};
use vectorcraft_engine::Session;

/// Execute a command and panic with context on error.
#[track_caller]
pub fn exec(s: &mut Session, id: &str, params: Value) -> Value {
    match s.execute(id, &params) {
        Ok(v) => v,
        Err(e) => panic!("`{id}` {params} failed: {e}"),
    }
}

/// The `id` field of a creation command's result.
#[track_caller]
pub fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}")))
}

/// The created date (Unix seconds) of every fixture document: File Info dates come from the clock
/// otherwise, and documents made a second apart would not compare equal.
pub const CREATED: i64 = 1_767_225_600;

/// A session with one new `w`×`h` document, dated [`CREATED`].
pub fn session_with(w: f64, h: f64) -> Session {
    let mut s = Session::new();
    exec(&mut s, "file.new", json!({"width": w, "height": h, "created": CREATED}));
    s
}

/// A session with one new 400×300 document.
pub fn session() -> Session {
    session_with(400.0, 300.0)
}

pub fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&exec(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})))
}
pub fn ellipse(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&exec(s, "shape.ellipse", json!({"x": x, "y": y, "width": w, "height": h})))
}
pub fn star(s: &mut Session, cx: f64, cy: f64, r1: f64, r2: f64) -> NodeId {
    id_of(&exec(s, "shape.star", json!({"cx": cx, "cy": cy, "radius1": r1, "radius2": r2, "points": 5})))
}
pub fn select(s: &mut Session, ids: &[NodeId]) {
    exec(s, "select.set", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
}

/// Place `png` as `cut.png` with `params` (`file.place`'s, besides `name` and `dataBase64`), then
/// cut the placed image's pixel data short right after its first `IDAT` chunk's type, as a
/// document saved with a damaged image holds it: the header still reads, but the renderer can't
/// decode the image and draws nothing. Place refuses such a file, so tests cut a placed one. The
/// image is stored under the key of its new bytes. → `file.place`'s reply.
pub fn place_cut_png(s: &mut Session, png: &[u8], params: Value) -> Value {
    let mut p = json!({"name": "cut.png", "dataBase64": vectorcraft_format::base64_encode(png)});
    if let (Some(o), Value::Object(extra)) = (p.as_object_mut(), params) {
        o.extend(extra);
    }
    let r = exec(s, "file.place", p);
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Image(im)) = doc.node(id).map(|n| &n.kind) else { panic!("{id:?} is not an image") };
    let old = im.key.clone();
    let mut bytes = doc.images[&old].bytes.to_vec();
    let idat = bytes.windows(4).position(|w| w == b"IDAT").unwrap();
    bytes.truncate(idat + 8);
    let cut = vectorcraft_doc::ImageBlob::new("image/png", bytes);
    let key = cut.content_key();
    doc.images.insert(key.clone(), cut);
    if let Some(Node { kind: NodeKind::Image(im), .. }) = doc.node_mut(id) {
        im.key = key;
    }
    let mut shown = false;
    doc.visit_images(|_, im| shown |= im.key == old);
    if !shown {
        doc.images.remove(&old);
    }
    r
}

/// The three standard fixture states for sweeping commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixture {
    /// A new document with nothing in it.
    Empty,
    /// One rectangle, selected.
    Single,
    /// Several overlapping objects of different kinds (paths, live shapes, text, a group), three selected.
    Multi,
}

impl Fixture {
    pub const ALL: [Fixture; 3] = [Fixture::Empty, Fixture::Single, Fixture::Multi];

    pub fn session(self) -> Session {
        let mut s = session();
        match self {
            Fixture::Empty => {}
            Fixture::Single => {
                rect(&mut s, 50.0, 50.0, 100.0, 60.0);
            }
            Fixture::Multi => {
                let a = rect(&mut s, 40.0, 40.0, 120.0, 80.0);
                let b = ellipse(&mut s, 100.0, 60.0, 90.0, 90.0);
                let c = star(&mut s, 200.0, 150.0, 50.0, 25.0);
                let t = id_of(&exec(&mut s, "text.create", json!({"x": 20, "y": 250, "text": "Hi", "size": 24})));
                let p = id_of(&exec(
                    &mut s,
                    "path.create",
                    json!({"anchors": [{"x": 250, "y": 30}, {"x": 330, "y": 60, "in": [300, 20], "out": [360, 100]}, {"x": 300, "y": 140}], "closed": false}),
                ));
                let g1 = rect(&mut s, 300.0, 200.0, 40.0, 40.0);
                let g2 = ellipse(&mut s, 320.0, 220.0, 40.0, 40.0);
                select(&mut s, &[g1, g2]);
                exec(&mut s, "object.group", json!({}));
                let _ = (t, p);
                select(&mut s, &[a, b, c]);
            }
        }
        s
    }
}

/// A document touching most node kinds and appearance features, built through commands (so its
/// history is non-trivial). Selection is left empty.
pub fn rich_session() -> Session {
    let mut s = session_with(500.0, 400.0);
    let a = rect(&mut s, 20.0, 20.0, 150.0, 100.0);
    exec(
        &mut s,
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}], "angle": 30}}),
    );
    let b = ellipse(&mut s, 100.0, 60.0, 120.0, 120.0);
    exec(&mut s, "transparency.set", json!({"opacity": 60, "blend": "Multiply"}));
    exec(&mut s, "stroke.set", json!({"weight": 4, "dash": [6, 3], "cap": "round"}));
    let c = star(&mut s, 300.0, 100.0, 60.0, 30.0);
    exec(&mut s, "effect.apply", json!({"effect": "distort.roughen", "params": {"size": 3, "detail": 5, "seed": 7}}));
    let l = id_of(&exec(&mut s, "shape.line", json!({"x1": 20, "y1": 300, "x2": 200, "y2": 350})));
    exec(&mut s, "stroke.set", json!({"weight": 3, "endArrow": "Arrow"}));
    let tx = id_of(&exec(&mut s, "text.create", json!({"x": 250, "y": 300, "text": "VectorCraft", "size": 30})));
    // A non-default paragraph composer, so format round trips cover it.
    exec(&mut s, "text.setFormat", json!({"ids": [tx.0], "composer": "singleLine"}));
    // Area type with non-default Area Type Options (vertical alignment, inset).
    let area = id_of(&exec(
        &mut s,
        "text.create",
        json!({"x": 250, "y": 340, "text": "Centred area type", "size": 12, "area": {"width": 120, "height": 50}}),
    ));
    select(&mut s, &[area]);
    exec(&mut s, "text.areaOptions", json!({"verticalAlign": "center", "inset": 2}));
    let _ = id_of(&exec(
        &mut s,
        "text.create",
        json!({"x": 300, "y": 330, "size": 14, "text": "Area type shrinks its text to fit the frame.",
               "area": {"width": 150, "height": 40, "fit": "shrinkText", "fitMinPercent": 40}}),
    ));
    // Area type whose paragraphs differ (alignment, spacing, tabs).
    let para = id_of(&exec(
        &mut s,
        "text.create",
        json!({"x": 20, "y": 360, "text": "Heading\nBody one\tx\nBody two", "size": 9, "area": {"width": 160, "height": 36}}),
    ));
    exec(&mut s, "text.setStyle", json!({"id": para, "justify": "center", "start": 0, "end": 0}));
    exec(&mut s, "text.setFormat", json!({"ids": [para], "spaceBefore": 3, "firstLineIndent": 6, "start": 9, "end": 9}));
    exec(&mut s, "text.tabs.set", json!({"ids": [para], "stops": [{"position": 80, "align": "right"}], "start": 9, "end": 9}));
    exec(&mut s, "layer.new", json!({"name": "Top"}));
    let d = rect(&mut s, 350.0, 200.0, 80.0, 80.0);
    let e = ellipse(&mut s, 380.0, 230.0, 80.0, 80.0);
    select(&mut s, &[d, e]);
    exec(&mut s, "object.compoundPath.make", json!({}));
    let clip = ellipse(&mut s, 30.0, 150.0, 80.0, 80.0);
    let inner = rect(&mut s, 10.0, 170.0, 140.0, 30.0);
    exec(&mut s, "paint.setFill", json!({"color": "#22aa44"}));
    select(&mut s, &[inner, clip]);
    exec(&mut s, "object.clippingMask.make", json!({}));
    // Type with an inline graphic: a symbol (a small circle, drawn here) set in a line of text.
    let dot = ellipse(&mut s, 440.0, 40.0, 12.0, 12.0);
    select(&mut s, &[dot]);
    exec(&mut s, "symbol.new", json!({"name": "Dot"}));
    let t = id_of(&exec(&mut s, "text.create", json!({"x": 250, "y": 370, "text": "Tap  to add", "size": 18})));
    exec(&mut s, "text.insertInline", json!({"id": t.0, "at": 4, "symbol": "Dot"}));
    // Variables (data merge): both kinds, bound to art, with two dataset rows and one applied,
    // so format round trips cover the definitions, the bindings and the rows.
    exec(&mut s, "variable.define", json!({"name": "Title", "kind": "text"}));
    exec(&mut s, "variable.define", json!({"name": "Badge", "kind": "visibility"}));
    exec(&mut s, "variable.bind", json!({"variable": "Title", "ids": [tx.0]}));
    exec(&mut s, "variable.bind", json!({"variable": "Badge", "ids": [a]}));
    exec(&mut s, "dataset.new", json!({"name": "Row 1", "values": {"Title": "Merged", "Badge": true}}));
    exec(&mut s, "dataset.new", json!({"name": "Row 2", "values": {"Title": "Other"}}));
    exec(&mut s, "dataset.select", json!({"name": "Row 1"}));
    let _ = (a, b, c, l);
    exec(&mut s, "select.none", json!({}));
    s
}

/// Build documents directly (without the engine), e.g. for render tests.
pub struct DocBuilder {
    pub doc: Document,
    pub layer: NodeId,
}

impl DocBuilder {
    pub fn new(w: f64, h: f64) -> Self {
        let doc = Document::new(w, h);
        let layer = doc.layers[0].id;
        Self { doc, layer }
    }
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

/// For a Scatter, an Art and a Pattern brush made of `art`, which draw it smaller, turned or stretched: a
/// 200 × 200 pt document with a path drawn with the brush, and one with the pieces that the brush draws,
/// their effects live, as objects in place of the path. Symbol "Zig" has art with a live Zig Zag. Only a
/// Scatter brush draws a symbol instance, so `art` that is one gives no other brush.
pub fn brushed(art: &Node) -> Vec<(&'static str, Document, Document)> {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, PatternBrush, Scatter};
    let scatter = Scatter { art: art.clone(), size: (60.0, 60.0), rotation: (30.0, 30.0), ..Default::default() };
    let along = ArtBrush { art: art.clone(), colorization: Colorization::None, ..Default::default() };
    let tiles = PatternBrush { side: art.clone(), scale: 50.0, colorization: Colorization::None, ..Default::default() };
    let kinds = [("Scatter", BrushKind::Scatter(scatter)), ("Art", BrushKind::Art(along)), ("Pattern", BrushKind::Pattern(tiles))];
    let line = PathData::from_bezpath(&craft_geom::BezPath::from_svg("M30 100H170").unwrap());
    let one = |(name, kind): (&'static str, BrushKind)| {
        let brush = Brush { name: name.into(), kind };
        let mut brushed = Document::new(200.0, 200.0);
        brushed.raise_next_id(10_000);
        let (_, zig_zag) = live_art().swap_remove(0);
        brushed.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Zig".into(), art: Arc::new(zig_zag) });
        vectorcraft_brush::store(&mut brushed, std::slice::from_ref(&brush));
        let mut pieces = brushed.clone();
        let layer = brushed.default_layer();
        let mut n = Node::path(brushed.alloc_id(), line.clone(), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        let stroke = n.appearance.stroke_mut().unwrap();
        stroke.brush = Some(name.into());
        let drawn = vectorcraft_brush::stroke_pieces(&brushed, &brush, &line.to_bezpath(), stroke);
        assert!(!drawn.is_empty(), "{name} draws nothing");
        for (at, mut piece) in drawn.into_iter().enumerate() {
            piece.id = pieces.alloc_id();
            pieces.insert(layer, at, piece).unwrap();
        }
        brushed.insert(layer, 0, n).unwrap();
        (name, brushed, pieces)
    };
    let drawn = if matches!(art.kind, NodeKind::SymbolInstance { .. }) { 1 } else { kinds.len() };
    kinds.into_iter().take(drawn).map(one).collect()
}

/// [`live_art`], and an instance of symbol "Zig" of [`brushed`] at half its size.
pub fn live_brush_art() -> Vec<(&'static str, Node)> {
    let instance = NodeKind::SymbolInstance { symbol: "Zig".into(), xf: craft_geom::Affine::scale(0.5) };
    live_art().into_iter().chain([("a symbol", Node::new(NodeId(500), instance))]).collect()
}

/// The lines of `text`, a PDF or PostScript page, that draw a path: coordinates and an operator other
/// than the ones that set a transform or a color.
pub fn path_lines(text: &str) -> Vec<&str> {
    let draws = |line: &&str| {
        let mut words: Vec<&str> = line.split_whitespace().collect();
        let operator = words.pop().unwrap_or_default();
        matches!(words.len(), 2 | 4 | 6)
            && !matches!(operator, "cm" | "concat" | "k" | "K" | "setcmykcolor")
            && words.iter().all(|w| w.parse::<f64>().is_ok())
    };
    text.lines().filter(draws).collect()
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
