fn is_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_))
}

/// Point type at (`x`, `y`), 40 pt.
fn label(d: &mut Document, text: &str, (x, y): (f64, f64), color: Color) -> Node {
    let style = CharStyle { size: 40.0, fill: Paint::solid(color), ..CharStyle::default() };
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(x, y), text, style))))
}

fn square(d: &mut Document, r: Rect, color: Color) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
}

fn masked(n: Node, art: Node) -> Node {
    n.with_mask(Some(Box::new(OpacityMask::new(art, true))))
}

fn add(d: &mut Document, n: Node) {
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, n).unwrap();
}

fn add_symbol(d: &mut Document, name: &str, art: Node) {
    d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
}

fn instance(d: &mut Document, name: &str, x: f64, y: f64) -> Node {
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((x, y)) })
}

/// How many objects of `d`'s art, opacity masks included, `wants` holds for.
fn count(d: &Document, wants: impl Fn(&Node) -> bool) -> usize {
    let mut found = 0;
    for root in d.art_roots() {
        walk_with_masks(root, &mut |n| found += usize::from(wants(n)));
    }
    found
}
