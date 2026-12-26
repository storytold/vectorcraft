fn type_clip_fixture(layer: bool, mask: bool, stage: bool, clipping: bool) -> vectorcraft_doc::Document {
    use craft_geom::{Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node, NodeId, OpacityMask};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = s.execute("text.create", &json!({"x": 20, "y": 20, "size": 48, "area": {"width": 160, "height": 120}, "text": "H"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let mut text = doc.node(NodeId(id)).unwrap().clone();
    let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
    for run in &mut t.runs {
        run.style.stroke = Paint::solid(Color::BLACK);
        run.style.stroke_width = 1.0;
    }
    let mut frame = Appearance::default_art();
    frame.set_fill(Paint::solid(Color::from_hex("#ff0000").unwrap()));
    frame.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 3}), visible: true });
    if stage {
        frame.effects.push(Effect { id: "rasterize".into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true });
        frame.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
    }
    t.type_path_paint = Some(Box::new(frame));
    let mut blue = Appearance::default_art();
    blue.set_fill(Paint::solid(Color::from_hex("#0000ff").unwrap()));
    let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), blue);
    let mut group = if layer { (*doc.layers[0]).clone() } else { Node::group(doc.alloc_id(), vec![]) };
    *group.children_mut().unwrap() = vec![Arc::new(text), Arc::new(art)];
    match &mut group.kind {
        NodeKind::Group { clip, .. } | NodeKind::Layer { clip, .. } => *clip = clipping,
        _ => panic!("container fixture"),
    }
    let root = if mask {
        let mut host = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        host.extras_mut().mask = Some(Box::new(OpacityMask::new(group, true)));
        host
    } else {
        group
    };
    doc.layers = if layer && !mask {
        vec![Arc::new(root)]
    } else {
        let mut top = Node::layer(doc.alloc_id(), "Art", vectorcraft_doc::LayerColor::Preset(0));
        *top.children_mut().unwrap() = vec![Arc::new(root)];
        vec![Arc::new(top)]
    };
    doc
}

fn type_clip_pixels(doc: &vectorcraft_doc::Document) -> vectorcraft_render::Rendered {
    vectorcraft_render::Renderer::new().render(
        doc,
        200,
        200,
        craft_geom::Affine::IDENTITY,
        &vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() },
    )
}

fn assert_type_clip_art(before: &vectorcraft_doc::Document, after: &vectorcraft_doc::Document) {
    let mut ids = std::collections::HashSet::new();
    for layer in &after.layers {
        vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| assert!(ids.insert(n.id), "duplicate clipping artwork ID {}", n.id));
    }
    let canvas = type_clip_pixels(before);
    let prepared = type_clip_pixels(after);
    for (x, y) in [(100, 100), (190, 180)] {
        let a = canvas.pixel(x, y);
        let b = prepared.pixel(x, y);
        assert!(a.iter().zip(b.iter()).all(|(a, b)| a.abs_diff(*b) <= 4), "outside glyphs at {x},{y}: canvas {a:?}, prepared {b:?}");
    }
    // The staged image has a different sampling grid at its halo. Compare coverage and hue
    // there, while the interior comparison above detects clipped art leaking over the frame.
    let halo = [(19, 100), (186, 100)].into_iter().max_by_key(|(x, y)| 255 - canvas.pixel(*x, *y)[1]).unwrap();
    assert!(canvas.pixel(halo.0, halo.1)[1] < 255, "the canvas draws the blurred frame outside its edge");
    let edge = prepared.pixel(halo.0, halo.1);
    assert!(edge[1] < 255 && edge[2] <= edge[0], "prepared artwork retains the frame halo: {edge:?}");
    let blue = |pixels: &vectorcraft_render::Rendered| {
        (0..200).flat_map(|y| (0..200).map(move |x| pixels.pixel(x, y))).filter(|p| p[2] > 150 && p[0] < 80 && p[1] < 80).count()
    };
    if blue(&canvas) > 0 {
        assert!(blue(&prepared) > 0, "clipped art still paints inside the glyphs");
    }
    let count = |doc: &vectorcraft_doc::Document| {
        let mut images = 0;
        for layer in &doc.layers {
            vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
        }
        images
    };
    assert!(count(after) > 0, "frame effects become images");
}
