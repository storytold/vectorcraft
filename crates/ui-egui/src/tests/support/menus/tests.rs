/// The nodes of the top-level menu `title`.
fn menu_nodes(title: &str) -> Vec<Node> {
    menu_tree().into_iter().find(|(name, _)| *name == title).map(|(_, children)| children).unwrap_or_default()
}

/// The children of the submenu `label` among `nodes`.
fn submenu_nodes<'a>(nodes: &'a [Node], label: &str) -> Option<&'a [Node]> {
    nodes.iter().find_map(|n| match n {
        Node::Submenu { label: l, children, .. } if l == label => Some(children.as_slice()),
        _ => None,
    })
}

/// `(label, command id, params)` of the command items directly among `nodes`.
fn command_rows(nodes: &[Node]) -> Vec<(&str, &str, &Value)> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::Item(it) => Some((it.label.as_str(), it.command.id.as_str(), &it.command.params)),
            _ => None,
        })
        .collect()
}

/// The command ids of the items labelled `label` directly among `nodes`.
fn ids_labelled(nodes: &[Node], label: &str) -> Vec<String> {
    command_rows(nodes).into_iter().filter(|(l, ..)| *l == label).map(|(_, id, _)| id.to_string()).collect()
}

/// The positions of the separators among `nodes`.
fn separators(nodes: &[Node]) -> Vec<usize> {
    nodes.iter().enumerate().filter(|(_, n)| matches!(n, Node::Separator)).map(|(i, _)| i).collect()
}

fn app_with_a_rectangle() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app
}
