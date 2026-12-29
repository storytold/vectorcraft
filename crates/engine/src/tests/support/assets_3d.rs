fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    // Unstroked art: each object is one solid.
    s.paint.stroke = Paint::None;
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A rectangle with Extrude & Bevel, named `name`.
fn extruded(s: &mut Session, x: f64, name: &str) -> u64 {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": 10.0, "width": 40.0, "height": 30.0}))["id"].as_u64().unwrap();
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20.0}}));
    run(s, "layer.setProps", json!({"id": id, "name": name}));
    id
}

/// `(name, bytes)` of each file an export returned.
fn files(r: &Value) -> Vec<(String, Vec<u8>)> {
    r["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["name"].as_str().unwrap().to_string(), vectorcraft_format::base64_decode(f["dataBase64"].as_str().unwrap()).unwrap()))
        .collect()
}

/// A blue 100 × 100 square extruded straight on, with a red 10 × 20 graphic "Mark" mapped onto its
/// front at its center and onto its back 30 pt to the right (as the back is seen from behind),
/// collected as a 3D asset in `format`.
fn mapped(format: &str) -> (Session, u64) {
    let mut s = session();
    let mark = run(&mut s, "path.create", json!({"d": "M300 300L310 300L310 320L300 320Z"}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "threeD.addGraphic", json!({"name": "Mark", "ids": [mark]}));
    let id = run(&mut s, "path.create", json!({"d": "M100 100L200 100L200 200L100 200Z"}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "depth": 20.0}}));
    run(&mut s, "threeD.mapGraphic", json!({"symbol": "Mark", "ids": [id]}));
    run(&mut s, "threeD.mapGraphic", json!({"symbol": "Mark", "face": "back", "x": 30.0, "ids": [id]}));
    run(&mut s, "layer.setProps", json!({"id": id, "name": "Box"}));
    let asset = run(&mut s, "assets.add3D", json!({"ids": [id], "format": format}))["assets"][0].as_u64().unwrap();
    (s, asset)
}

/// The color of pixel `(x, y)` of PNG `png`.
fn pixel(png: &[u8], x: u32, y: u32) -> [u8; 4] {
    image::load_from_memory(png).unwrap().to_rgba8().get_pixel(x, y).0
}

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] < 50 && p[2] < 50 && p[3] == 255
}

fn is_blue(p: [u8; 4]) -> bool {
    p[0] < 50 && p[1] < 50 && p[2] > 200 && p[3] == 255
}

/// A blue 100 × 100 square revolved straight on about its left edge with `params`, with the red
/// 10 × 20 graphic "Mark" mapped onto its side `x` pt from the middle, collected as a 3D asset named
/// "Ball" in `format`.
fn revolved(format: &str, params: Value, x: f64) -> (Session, u64) {
    let mut s = session();
    let mark = run(&mut s, "path.create", json!({"d": "M300 300L310 300L310 320L300 320Z"}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "threeD.addGraphic", json!({"name": "Mark", "ids": [mark]}));
    let id = run(&mut s, "path.create", json!({"d": "M100 100L200 100L200 200L100 200Z"}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    let mut p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    p.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
    run(&mut s, "effect.apply", json!({"effect": "threeD.revolve", "params": p}));
    run(&mut s, "threeD.mapGraphic", json!({"symbol": "Mark", "x": x, "ids": [id]}));
    run(&mut s, "layer.setProps", json!({"id": id, "name": "Ball"}));
    let asset = run(&mut s, "assets.add3D", json!({"ids": [id], "format": format}))["assets"][0].as_u64().unwrap();
    (s, asset)
}

/// A blue 100 × 100 square extruded 40 pt straight on, with the red 10 × 20 graphic "Mark" mapped
/// onto its side `x` pt clockwise from its top's middle, collected as a 3D asset named "Box" in
/// `format`.
fn wrapped(format: &str, x: f64) -> (Session, u64) {
    let (mut s, asset) = mapped(format);
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(&mut s, "select.set", json!({"ids": [id]}));
    let side = json!([{"symbol": "Mark", "face": "side", "x": x}]);
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"depth": 40.0, "graphics": side}}));
    (s, asset)
}

/// The meshes of the object of 3D asset `asset`.
fn meshes_of(s: &Session, asset: u64) -> Vec<vectorcraft_render::effects::SolidMesh> {
    let d = &s.doc().unwrap().doc;
    vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(d.asset(asset).unwrap().nodes[0]).unwrap()).unwrap()
}

/// The object of [`mapped`] with Extrude & Bevel (Classic) 40 pt deep in place of its effect, seen
/// straight on, with `params` over it.
fn classic(format: &str, params: Value) -> (Session, u64) {
    let (mut s, asset) = mapped(format);
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "effect.remove", json!({"index": 0}));
    let mut p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "depth": 40.0});
    p.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
    run(&mut s, "effect.apply", json!({"effect": "threeD.classicExtrude", "params": p}));
    (s, asset)
}

/// Fill the object of 3D asset `asset` with the gradient `params` describes, and return its id.
fn fill_with_gradient(s: &mut Session, asset: u64, params: Value) -> u64 {
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "paint.setFill", json!({"gradient": params}));
    id
}

/// Red at the left to blue at the right.
fn red_to_blue() -> Value {
    json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]})
}

/// A contour gradient from `edge` at the outline to blue 20 pt inside it.
fn contour_from(edge: &str) -> Value {
    json!({"kind": "contour", "contour": {"distance": 20.0}, "stops": [{"offset": 0, "color": edge}, {"offset": 1, "color": "#0000ff"}]})
}

/// Fill the object of 3D asset `asset` with a pattern of tiles 40 pt wide, red in their left half.
fn fill_with_bars(s: &mut Session, asset: u64) {
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0];
    s.edit("Pattern", |d, _| {
        let bar = vectorcraft_doc::Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 40.0)),
            vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        d.patterns.push(vectorcraft_doc::PatternDef {
            tile: craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0),
            ..vectorcraft_doc::PatternDef::new("Bars", vec![std::sync::Arc::new(bar)])
        });
        d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Bars"));
        Ok(())
    })
    .unwrap();
}

/// The 100 × 100 square of [`mapped`] without its graphics.
fn painted(format: &str) -> (Session, u64) {
    let (mut s, asset) = mapped(format);
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": []}}));
    (s, asset)
}

/// `(path, bytes)` of each file an export makes.
type Made = Vec<(String, Vec<u8>)>;

/// What a prepared export replies, and the files it makes.
fn write_prepared(export: &MeshExport) -> Result<(Value, Made)> {
    let mut made = vec![];
    let reply = export.write(&mut |path, bytes| {
        made.push((path.to_string(), bytes.to_vec()));
        Ok(())
    })?;
    Ok((reply, made))
}
