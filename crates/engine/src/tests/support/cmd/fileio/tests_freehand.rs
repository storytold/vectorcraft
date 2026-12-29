fn walk(n: &vectorcraft_doc::Node, f: &mut impl FnMut(&vectorcraft_doc::Node)) {
    f(n);
    if let Some(kids) = n.children() {
        for kid in kids {
            walk(kid, f);
        }
    }
}
