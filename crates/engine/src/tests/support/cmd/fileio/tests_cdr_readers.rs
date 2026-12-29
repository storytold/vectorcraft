fn walk(nodes: &[std::sync::Arc<Node>], out: &mut Vec<Node>) {
    for n in nodes {
        match &n.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => walk(children, out),
            NodeKind::RulerGuide { .. } => {}
            _ => out.push((**n).clone()),
        }
    }
}

fn paths(doc: &vectorcraft_doc::Document) -> Vec<Node> {
    let mut out = Vec::new();
    walk(&doc.layers, &mut out);
    out
}
