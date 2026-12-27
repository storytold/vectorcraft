fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn rect(s: &mut Session) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].as_u64().unwrap())
}

fn doc(s: &Session) -> &vectorcraft_doc::Document {
    &s.doc().unwrap().doc
}

fn color_mode_preview_session(selected: bool) -> Session {
    let mut s = session();
    if selected {
        rect(&mut s);
    }
    run(&mut s, "paint.setFill", json!({"color": "#808080"}));
    run(&mut s, "paint.setStroke", json!({"color": "#123456"}));
    let mut appearance = s.new_art();
    appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({"color":"#d37a42"}), visible: true });
    s.paint.appearance = Some(appearance);
    s
}
