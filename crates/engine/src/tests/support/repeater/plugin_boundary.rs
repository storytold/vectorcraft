/// The module of a live effect `id` that draws a 40 point square whatever it is given.
fn wasm(id: &str) -> Vec<u8> {
    let output = json!({"objects": [{"path": shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0))}]}).to_string();
    wat::parse_str(vectorcraft_plugins::wat::returning(&vectorcraft_plugins::wat::manifest(id, "effect", "{}"), &output)).unwrap()
}

/// [`wasm`], as `plugin.install` takes it.
fn module(id: &str) -> String {
    vectorcraft_format::base64_encode(&wasm(id))
}

fn install(s: &mut Session, id: &str) {
    s.execute("plugin.install", &json!({"dataBase64": module(id), "replace": true})).unwrap();
}

/// Gives object `node` the live effect of plug-in `id`, installed or not.
fn add_effect(s: &mut Session, node: NodeId, id: &str) {
    s.edit("Add the plug-in effect", |doc, _| {
        let effect = vectorcraft_doc::Effect { id: vectorcraft_plugins::effect::effect_id(id), params: json!({}), visible: true };
        doc.node_mut(node).unwrap().appearance.effects.push(effect);
        Ok(())
    })
    .unwrap();
}

/// A Repeater that samples its 100 point black boundary.
fn sampled(s: &mut Session, effect: Option<&str>) -> NodeId {
    let (boundary, square) = shapes(s);
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [boundary.0, square.0], "none": true})).unwrap();
    if let Some(id) = effect {
        add_effect(s, boundary, id);
    }
    select(s, &[boundary, square]);
    id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap())
}

/// The width of the outline that Repeater `r` in `doc` stores, and its backdrop sample.
fn stored(doc: &Document, r: NodeId) -> (f64, Arc<BackdropSample>) {
    let NodeKind::Repeat(spec) = &doc.node(r).unwrap().kind else { panic!("a Repeat") };
    let RepeatKind::Repeater(grid) = &spec.kind else { panic!("a Repeater") };
    let (outline, _) = grid.boundary_distortion.as_ref().unwrap().outline.as_ref().unwrap();
    (outline.bounds().unwrap().width(), grid.backdrop.sample.clone().unwrap())
}

fn active(s: &Session, r: NodeId) -> (f64, Arc<BackdropSample>) {
    stored(&s.doc().unwrap().doc, r)
}
