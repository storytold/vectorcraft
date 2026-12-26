fn sampled_instance(doc: &mut Document) -> Node {
    let art = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0),
    );
    doc.symbols.push(Symbol { name: "Stamp".into(), art: Arc::new(art), dynamic: false });
    let mut inst = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    inst.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    inst
}
