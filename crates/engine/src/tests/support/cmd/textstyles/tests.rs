fn session_with_text(text: &str) -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": text})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    (s, id)
}

fn runs(s: &Session, id: u64) -> Vec<vectorcraft_doc::TextRun> {
    match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.runs.clone(),
        _ => panic!(),
    }
}

fn embedded_style(s: &Session, container: &str) -> (Option<String>, f64, Option<String>) {
    let d = &s.doc().unwrap().doc;
    let brushes = vectorcraft_brush::library(d);
    let roots: Vec<&Node> = match container {
        "symbol" => d.symbols.iter().map(|s| &*s.art).collect(),
        "pattern" => d.patterns.iter().flat_map(|p| p.art.iter().map(|a| &**a)).collect(),
        "graph" => d.graph_designs.iter().map(|g| &*g.art).collect(),
        "brush" => brushes.iter().flat_map(|b| b.art()).collect(),
        _ => panic!("unknown container"),
    };
    let mut found = None;
    for root in roots {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                found = Some((t.runs[0].style.style_name.clone(), t.runs[0].style.size, t.para.style_name.clone()));
            }
        });
    }
    found.unwrap()
}

fn embedded_style_session(kind: &str, container: &str) -> Session {
    let (mut s, id) = session_with_text("Styled");
    s.execute(&format!("{kind}Style.new"), &json!({"name": "Body", "attrs": if kind == "char" { json!({"size": 24}) } else { json!({}) }})).unwrap();
    s.execute(&format!("{kind}Style.apply"), &json!({"name": "Body", "id": id})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    match container {
        "symbol" => {
            let symbol = s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
            s.execute("edit.clear", &json!({"ids": [symbol["id"]]})).unwrap();
        }
        "pattern" => {
            s.execute("object.pattern.make", &json!({"edit": false})).unwrap();
            if s.doc().unwrap().doc.node(NodeId(id)).is_some() {
                s.execute("edit.clear", &json!({"ids": [id]})).unwrap();
            }
        }
        "graph" => {
            s.execute("graph.design", &json!({"new": "Bar"})).unwrap();
            s.execute("edit.clear", &json!({"ids": [id]})).unwrap();
        }
        "brush" => {
            s.execute("brush.new", &json!({"type": "art", "name": "Lettering"})).unwrap();
            s.execute("edit.clear", &json!({"ids": [id]})).unwrap();
        }
        _ => panic!("unknown container"),
    }
    s
}

fn listed(s: &mut Session, p: &str) -> Vec<String> {
    let list = s.execute(&format!("{p}.list"), &json!({})).unwrap();
    list["styles"].as_array().unwrap().iter().filter_map(|x| x["name"].as_str()).map(str::to_string).collect()
}

fn paras(s: &Session, id: u64) -> Vec<ParaStyle> {
    match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.paragraph_styles(),
        _ => panic!("not text"),
    }
}
