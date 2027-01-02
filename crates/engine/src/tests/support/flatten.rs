/// Colours here go through the process-wide colour settings, which the colour management tests
/// change: one at a time with them.
fn settings_lock() -> std::sync::MutexGuard<'static, ()> {
    crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

/// An unstroked rectangle filled with `color`.
fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64, color: &str) -> u64 {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"color": color, "ids": [id]}));
    run(s, "paint.setStroke", json!({"none": true, "ids": [id]}));
    id
}

fn node(s: &Session, id: u64) -> Node {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone()
}

/// The document over white at 1 px per point.
fn picture(s: &Session) -> Rendered {
    Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true)
}

fn flatten(s: &mut Session, p: Value) -> (Vec<u64>, u64, u64) {
    let r = run(s, "object.flattenTransparency", p);
    let ids = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    (ids, r["vector"].as_u64().unwrap(), r["rasterized"].as_u64().unwrap())
}

/// The flat-colour regions in a flattened group.
fn regions(s: &Session, group: u64) -> Vec<Node> {
    let g = node(s, group);
    g.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })).map(|c| (**c).clone()).collect()
}

fn pixel(img: &Rendered, p: Point) -> [u8; 3] {
    let [r, g, b, _] = img.pixel(p.x as u32, p.y as u32);
    [r, g, b]
}

/// Share of pixels whose colour moved by more than 8/255.
fn changed(a: &Rendered, b: &Rendered) -> f64 {
    let n = a
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.pixels.as_chunks::<4>().0)
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 8))
        .count();
    n as f64 / (a.pixels.len() / 4) as f64
}

/// Our synthetic clipping type has a painted frame larger than its glyph and transparent art.
fn painted_type_clip(layer: bool) -> (Session, NodeId) {
    let mut s = session();
    let id =
        run(&mut s, "text.create", json!({"x": 20, "y": 20, "size": 48, "area": {"width": 160, "height": 120}, "text": "H"}))["id"].as_u64().unwrap();
    let root = s
        .edit("Clipping fixture", |d, _| {
            let mut text = d.node(NodeId(id)).unwrap().clone();
            let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
            for run in &mut t.runs {
                run.style.stroke = Paint::solid(Color::BLACK);
                run.style.stroke_width = 1.0;
            }
            t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(
                Paint::solid(Color::from_hex("#ff0000").unwrap()),
                Paint::solid(Color::from_hex("#00ff00").unwrap()),
                4.0,
            )));
            let mut art = Node::path(
                d.alloc_id(),
                craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)),
                vectorcraft_doc::Appearance::basic(Paint::solid(Color::from_hex("#0000ff").unwrap()), Paint::None, 0.0),
            );
            art.opacity = 0.5;
            let mut clip = if layer {
                Node::layer(d.alloc_id(), "Clipping type", vectorcraft_doc::LayerColor::Preset(0))
            } else {
                Node::group(d.alloc_id(), vec![])
            };
            *clip.children_mut().unwrap() = vec![Arc::new(text), Arc::new(art)];
            clip.set_clips(true);
            // Keep the clipping layer inside an object so the same traversal sees both kinds.
            let root = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
            let id = root.id;
            *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(root)];
            Ok(id)
        })
        .unwrap();
    (s, root)
}

fn assert_painted_type_clip(before: &Rendered, after: &Rendered) {
    let outside = before.pixel(140, 100);
    assert!(outside[0] > outside[2], "the frame paints outside the glyph without the clipped blue artwork");
    assert_eq!(after.pixel(140, 100), before.pixel(140, 100), "frame paint must not enlarge the glyph clip");
    let stroke = before.pixel(20, 100);
    assert!(stroke[1] > stroke[0] && stroke[1] > stroke[2], "the frame stroke paints outside the glyph");
    assert_eq!(after.pixel(20, 100), stroke, "retain the painted frame stroke");
    assert!(changed(before, after) < 0.02, "retain the glyph artwork and frame paint order");
}

/// A red-to-blue gradient fill of `kind` on `id`.
fn red_to_blue(s: &mut Session, id: u64, kind: &str) {
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(s, "paint.setFill", json!({"ids": [id], "gradient": {"kind": kind, "stops": stops}}));
}

/// The gradient paints of the regions in a flattened group.
fn region_gradients(s: &Session, group: u64) -> Vec<vectorcraft_color::GradientPaint> {
    regions(s, group)
        .iter()
        .filter_map(|n| match &n.appearance.items[0] {
            AppearanceItem::Fill(f) => match &f.paint {
                Paint::Gradient(g) => Some((**g).clone()),
                _ => None,
            },
            AppearanceItem::Stroke(_) => None,
        })
        .collect()
}
