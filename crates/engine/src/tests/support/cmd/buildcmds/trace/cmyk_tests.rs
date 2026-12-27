fn session(cmyk: bool) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    if cmyk {
        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    }
    s
}

/// Places `blob` as a `w` × `h` pixel image at the origin, selected, and gives its id.
fn place(s: &mut Session, blob: ImageBlob, w: u32, h: u32) -> NodeId {
    s.edit("img", |d, sel| {
        d.images.insert("img1".into(), blob);
        let id = d.alloc_id();
        let l = d.default_layer();
        let image = ImageObject {
            key: "img1".into(),
            width: w,
            height: h,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        d.insert(l, 0, Node::new(id, NodeKind::Image(Box::new(image))))?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

/// The solid fill colors of the paths Make and Expand traces with `params`.
fn traced_fills(s: &mut Session, params: Value) -> Vec<Color> {
    let r = s.execute("imageTrace.makeAndExpand", &json!({ "params": params })).unwrap();
    let g = s.doc().unwrap().doc.node(NodeId(r["id"].as_u64().unwrap())).cloned().unwrap();
    let mut fills = vec![];
    g.walk(&mut |n| {
        if let (NodeKind::Path { .. }, Some(c)) = (&n.kind, n.appearance.fill_paint().color()) {
            fills.push(c);
        }
    });
    fills
}

/// How far apart two display colors are, the largest difference of a channel (0 to 1).
fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|k| (a[k] - b[k]).abs()).fold(0.0, f32::max)
}

/// A 40 × 20 CMYK image: black of K alone, then cyan ink, then no ink, each 13 or 14 pixels wide.
fn three_inks() -> ImageBlob {
    let data = (0..800)
        .flat_map(|i| match i % 40 {
            0..13 => [0, 0, 0, 255],
            13..26 => [255, 0, 0, 0],
            _ => [0, 0, 0, 0],
        })
        .collect();
    ImageBlob::cmyk_tiff(&Inks::new(40, 20, data).unwrap()).unwrap()
}
