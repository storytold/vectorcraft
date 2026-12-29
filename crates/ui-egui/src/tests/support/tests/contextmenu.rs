fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

fn rect(app: &mut VectorcraftApp, x: f64, y: f64) -> NodeId {
    NodeId(app.run("shape.rectangle", json!({"x": x, "y": y, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap())
}

/// The labels of the menu's rows, submenus and headings included, depth first. A spelling suggestion
/// shows the word it puts in, not a label of the menu.
fn labels(app: &VectorcraftApp) -> Vec<String> {
    fn walk(nodes: &[Node], out: &mut Vec<String>) {
        for n in nodes {
            match n {
                Node::Item(it) if it.command.id == "text.editRange" => {}
                Node::Item(it) => out.push(it.label.clone()),
                Node::Heading(l) => out.push(l.clone()),
                Node::Submenu { label, children, .. } => {
                    out.push(label.clone());
                    walk(children, out);
                }
                _ => {}
            }
        }
    }
    let mut out = vec![];
    walk(&menus::context_items(app), &mut out);
    out
}

/// The command (id and params) of every row of the menu, depth first.
fn commands(app: &VectorcraftApp) -> Vec<(String, serde_json::Value)> {
    fn walk(nodes: &[Node], out: &mut Vec<(String, serde_json::Value)>) {
        for n in nodes {
            match n {
                Node::Item(it) => out.push((it.command.id.clone(), it.command.params.clone())),
                Node::Submenu { children, .. } => walk(children, out),
                _ => {}
            }
        }
    }
    let mut out = vec![];
    walk(&menus::context_items(app), &mut out);
    out
}

fn has(app: &VectorcraftApp, label: &str) -> bool {
    labels(app).iter().any(|l| l == label)
}

fn has_command(app: &VectorcraftApp, id: &str) -> bool {
    commands(app).iter().any(|(c, _)| c == id)
}
