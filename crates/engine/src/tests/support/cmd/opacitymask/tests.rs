fn session_with_two() -> (Session, u64, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 100})).unwrap()["id"].as_u64().unwrap();
    (s, a, b)
}

fn select(s: &mut Session, ids: &[u64]) {
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
}

fn test_png() -> Vec<u8> {
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([220, 30, 10, 255])));
    let mut bytes = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    bytes
}

#[test]
fn an_image_gradient_mask_follows_the_exact_frame_and_keeps_its_source() {
    use craft_geom::{Affine, Point, Vec2};
    use vectorcraft_color::{Color, GradientKind, Paint};
    use vectorcraft_doc::{Document, ImageBlob, ImageObject, LinkInfo, NodeKind};

    let source_png = test_png();
    let corners = [Point::new(10.0, 20.0), Point::new(130.0, 25.0), Point::new(120.0, 90.0), Point::new(5.0, 80.0)];
    for link in [None, Some(LinkInfo::new("photo.png"))] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
        let source = ImageObject {
            key: "source".into(),
            width: 100,
            height: 50,
            xf: Affine::IDENTITY,
            link: link.clone(),
            placement: Default::default(),
            pixels: None,
        };
        let id = s
            .edit("Place test image", |d, sel| {
                let id = d.alloc_id();
                let mut image = Node::new(id, NodeKind::Image(Box::new(source.clone())));
                image.set_image_corners(corners).unwrap();
                d.images.insert(source.key.clone(), ImageBlob::new("image/png", source_png.clone()));
                let id = d.insert(Some(d.layers[0].id), usize::MAX, image)?;
                sel.set([id]);
                Ok(id)
            })
            .unwrap();

        let result = s.execute("transparency.makeOpacityMask", &json!({"gradient": true})).unwrap();
        assert_eq!(result["id"], json!(id.0));
        assert_eq!(result["editing"], json!(true));
        let doc = &s.doc().unwrap().doc;
        let image = doc.node(id).unwrap();
        assert_eq!(image.image_corners(), Some(corners));
        let NodeKind::Image(image_source) = &image.kind else { panic!("image source kind") };
        assert_eq!(image_source.link, link, "the linked or embedded source is unchanged");
        let source_bytes = doc.images["source"].bytes.as_ref();
        assert_eq!(source_bytes, &source_png, "the exact source bytes are unchanged");
        let mask = image.extras().mask.as_deref().unwrap();
        assert!(mask.linked && !mask.disabled && !mask.invert);
        let path = mask.art.path_data().unwrap().clone();
        assert_eq!(path.subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>(), corners);
        let Paint::Gradient(paint) = mask.art.appearance.fill_paint() else { panic!("gradient mask paint") };
        assert_eq!(paint.gradient.kind, GradientKind::Linear);
        assert_eq!(paint.gradient.stops.len(), 2);
        assert_eq!((paint.gradient.stops[0].color, paint.gradient.stops[1].color), (Color::WHITE, Color::BLACK));
        let geom = paint.geom.unwrap();
        let middle = image.image_map().unwrap().apply(Point::new(50.0, 25.0)).unwrap();
        let axis = geom.end - geom.start;
        let factor = (middle - geom.start).dot(axis) / axis.hypot2();
        assert!((factor - 0.5).abs() < 1e-9, "projective seed puts the middle of the image at half opacity");

        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(id).unwrap().extras().mask.is_none(), "one Undo removes the new mask");
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().image_corners(), Some(corners));
        s.execute("edit.redo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.mask_edit.is_some(), "Redo restores the editable mask session");

        let start = corners[1] + (corners[2] - corners[1]) * 0.5;
        let end = corners[0] + (corners[3] - corners[0]) * 0.5;
        s.execute("paint.setGradientGeom", &json!({"start": [start.x, start.y], "end": [end.x, end.y]})).unwrap();
        s.execute("paint.editGradient", &json!({"stops": [{"offset": 0.0, "color": "#dddddd"}, {"offset": 1.0, "color": "#000000"}]})).unwrap();

        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        let bytes = serde_json::to_vec(&s.doc().unwrap().doc).unwrap();
        let reopened: Document = serde_json::from_slice(&bytes).unwrap();
        let reopened_image = reopened.node(id).unwrap();
        assert_eq!(reopened_image.image_corners(), Some(corners));
        assert_eq!(reopened_image.extras().mask.as_deref().unwrap().art.path_data().unwrap(), &path);
        let Paint::Gradient(reopened_paint) = reopened_image.extras().mask.as_deref().unwrap().art.appearance.fill_paint() else {
            panic!("reopened gradient mask paint")
        };
        let reopened_geom = reopened_paint.geom.unwrap();
        assert_eq!((reopened_geom.start, reopened_geom.end), (start, end), "the gradient vector remains editable and is saved");
        assert_eq!(reopened_paint.gradient.stops[0].color, Color::rgb8(221, 221, 221));

        s.edit("Move and scale linked image mask", |d, _| {
            d.node_mut(id).unwrap().transform(Affine::translate(Vec2::new(5.0, 6.0)) * Affine::scale(1.25), false);
            Ok(())
        })
        .unwrap();
        let doc = &s.doc().unwrap().doc;
        let image = doc.node(id).unwrap();
        let affine_corners = image.image_corners().unwrap();
        let affine_mask = image.extras().mask.as_deref().unwrap().art.path_data().unwrap();
        assert_eq!(affine_mask.subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>(), affine_corners);

        let before_warp = s.doc().unwrap().doc.node(id).unwrap().image_corners().unwrap();
        let bounds = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        let warped = [[12.0, 14.0], [145.0, 28.0], [124.0, 103.0], [7.0, 79.0]];
        s.execute("object.distort", &json!({"ids": [id.0], "from": [bounds.x0, bounds.y0, bounds.x1, bounds.y1], "corners": warped})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let image = doc.node(id).unwrap();
        let moved = image.image_corners().unwrap();
        assert_ne!(moved, before_warp);
        let mask_path = image.extras().mask.as_deref().unwrap().art.path_data().unwrap();
        assert_eq!(
            mask_path.subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>(),
            moved,
            "a projective image warp carries its linked mask frame"
        );
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(id).unwrap().extras().mask.is_some());
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().image_corners(), Some(before_warp));
    }
}
