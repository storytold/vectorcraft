fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    s
}

fn id(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// An image Object › Rasterize or Expand Appearance made, `n` or the image in its clip group:
/// (width, height, where its pixels lie, its PNG, the clipping path's geometry).
fn rasterized(d: &Document, n: &vectorcraft_doc::Node) -> (u32, u32, craft_geom::Affine, Vec<u8>, Option<craft_geom::PathData>) {
    // An outline of several contours is a compound path.
    let outline = |clip: &vectorcraft_doc::Node| match &clip.kind {
        NodeKind::Compound { children, .. } => {
            Some(craft_geom::PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect()))
        }
        _ => clip.path_data().cloned(),
    };
    let (image, clip) = match &n.kind {
        NodeKind::Group { children, clip: true } => (&*children[1], outline(&children[0])),
        _ => (n, None),
    };
    let NodeKind::Image(im) = &image.kind else { panic!("an image: {:?}", image.kind_label()) };
    (im.width, im.height, im.xf, d.images[&im.key].bytes.to_vec(), clip)
}

/// A document in `mode` with spot swatches "Ink" and "Gold" and, at (50, 50), a 100 pt square
/// filled with "Ink" at `tint` percent, with no stroke.
fn inked(mode: &str, tint: u32) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300, "colorMode": mode})).unwrap();
    for (name, color) in [("Ink", "#cc0066"), ("Gold", "#b08d2e")] {
        s.execute("swatch.new", &json!({"name": name, "color": color, "spot": true})).unwrap();
    }
    let r = id(&s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink", "tint": tint})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    (s, r)
}

/// A document of its own holding black 1 pt strokes under a brush whose 20 pt nib paints 10 pt past
/// each path, and the object made of them: `what` is a path that a Transform effect moves, a clip
/// group whose clipping path is brushed, a blend or a repeat.
fn nib_art(what: &str) -> (Session, NodeId) {
    use craft_geom::{Point, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};
    let mut d = Document::new(300.0, 300.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 20.0;
    vectorcraft_brush::store(&mut d, &lib);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let layer = d.layers[0].id;
    let mut add = |path, look: &Appearance| {
        let id = d.alloc_id();
        d.insert(Some(layer), 0, Node::path(id, path, look.clone())).unwrap();
        id
    };
    let line = |x: f64| shapes::line(Point::new(x, 140.0), Point::new(x, 160.0));
    let (ids, command, params) = match what {
        "a moved path" => {
            look.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 100}), visible: true });
            (vec![add(line(100.0), &look)], None, json!({}))
        }
        "a clip group" => {
            let fill = Appearance::basic(Paint::solid(Color::rgb(0.2, 0.4, 0.6)), Paint::None, 0.0);
            let art = add(shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), &fill);
            let clip = add(shapes::rectangle(Rect::new(140.0, 140.0, 160.0, 160.0)), &look);
            let (mut children, id) = (vec![], d.alloc_id());
            for n in [clip, art] {
                children.push(d.remove(n).unwrap());
            }
            if let Some(clip) = children.first_mut() {
                std::sync::Arc::make_mut(clip).set_clipping_path(true);
            }
            d.insert(Some(layer), 0, Node::new(id, NodeKind::Group { children, clip: true })).unwrap();
            (vec![id], None, json!({}))
        }
        "a blend" => (vec![add(line(100.0), &look), add(line(200.0), &look)], Some("object.blend.make"), json!({"steps": 1})),
        "a repeat" => (vec![add(line(150.0), &look)], Some("object.repeat.radial"), json!({"instances": 4, "radius": 40})),
        _ => panic!("{what}"),
    };
    let mut s = Session::new();
    s.add_document(d, None);
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let n = match command {
        Some(command) => id(&s.execute(command, &params).unwrap()),
        None => ids[0],
    };
    (s, n)
}
