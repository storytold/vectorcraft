fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, w: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": w, "height": 200})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

/// An object (0..200) masked by a white rectangle (0..100), with the mask being edited.
fn editing_mask(s: &mut Session) -> NodeId {
    let obj = rect(s, 0.0, 200.0);
    let m = rect(s, 0.0, 100.0);
    s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [m.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [obj.0, m.0]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({})).unwrap();
    obj
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn mask(s: &Session, id: NodeId) -> Option<&vectorcraft_doc::OpacityMask> {
    doc(s).node(id).and_then(|n| n.extras().mask.as_deref())
}

fn data(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

fn test_png() -> Vec<u8> {
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([220, 30, 10, 255])));
    let mut bytes = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    bytes
}

fn add_test_bitmap(s: &mut Session, x: f64, y: f64, width: f64, height: f64) -> NodeId {
    use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};

    let source =
        ImageObject { key: "test-bitmap".into(), width: 2, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let corners = [
        craft_geom::Point::new(x, y),
        craft_geom::Point::new(x + width, y),
        craft_geom::Point::new(x + width, y + height),
        craft_geom::Point::new(x, y + height),
    ];
    s.edit("Place test bitmap", |d, sel| {
        let mut node = Node::new(d.alloc_id(), NodeKind::Image(Box::new(source.clone())));
        node.set_image_corners(corners).map_err(|e| EngineError::Other(e.to_string()))?;
        d.images.insert(source.key.clone(), ImageBlob::new("image/png", test_png()));
        let id = d.insert(Some(d.layers[0].id), usize::MAX, node)?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

#[test]
fn bitmap_gradient_mask_changes_render_and_exports_as_a_soft_mask() {
    use vectorcraft_render::{RenderOptions, Renderer};

    let mut s = session();
    let background = rect(&mut s, 0.0, 300.0);
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [background.0]})).unwrap();
    add_test_bitmap(&mut s, 20.0, 20.0, 200.0, 200.0);
    let original = Renderer::new().render(doc(&s), 300, 300, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(original.pixel(40, 100), [220, 30, 10, 255]);
    assert_eq!(original.pixel(210, 100), [220, 30, 10, 255]);

    s.execute("transparency.makeOpacityMask", &json!({"gradient": true})).unwrap();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    let rendered = Renderer::new().render(doc(&s), 300, 300, Affine::IDENTITY, &RenderOptions::default());
    let opaque_side = rendered.pixel(40, 100);
    let faded_side = rendered.pixel(210, 100);
    assert!(opaque_side[0] > faded_side[0] + 100, "the red image fades across its frame: {opaque_side:?} → {faded_side:?}");
    assert!(faded_side[2] > opaque_side[2] + 100, "the underlying blue artwork shows through: {opaque_side:?} → {faded_side:?}");

    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap()["text"].as_str().unwrap().to_string();
    assert!(svg.contains("<mask") && svg.contains("linearGradient"), "SVG carries the editable gradient opacity mask");
    let pdf = crate::export_pdf(doc(&s), &Default::default()).unwrap();
    let pdf_text = String::from_utf8_lossy(&pdf).replace(' ', "");
    assert!(pdf_text.contains("/SMask") && pdf_text.contains("/S/Luminosity"), "PDF carries a luminosity soft mask");

    let before_doc = doc(&s).clone();
    let before_selection = s.doc().unwrap().selection.clone();
    let before_undo = s.doc().unwrap().history.undo.len();
    assert!(s.execute("transparency.makeOpacityMask", &json!({"gradient": true})).is_err(), "an existing gradient mask cannot be replaced");
    assert!(*doc(&s) == before_doc);
    assert_eq!(s.doc().unwrap().selection, before_selection);
    assert_eq!(s.doc().unwrap().history.undo.len(), before_undo);
}

#[test]
fn a_sheared_bitmap_fades_along_its_edges_and_opens_with_fill_active() {
    use craft_geom::Point;
    use vectorcraft_color::Paint;

    let mut s = session();
    let image = add_test_bitmap(&mut s, 20.0, 20.0, 120.0, 80.0);
    let corners = [Point::new(20.0, 30.0), Point::new(140.0, 30.0), Point::new(170.0, 110.0), Point::new(50.0, 110.0)];
    s.edit("Shear test bitmap", |d, _| {
        d.node_mut(image).unwrap().set_image_corners(corners).unwrap();
        Ok(())
    })
    .unwrap();
    let stroke = s.execute("paint.toggleActive", &json!({"fill": false})).unwrap();
    assert_eq!(stroke["fillActive"], false);
    s.execute("transparency.makeOpacityMask", &json!({"gradient": true})).unwrap();
    assert!(s.fill_active, "editing a new gradient mask brings Fill forward");

    let Paint::Gradient(paint) = mask(&s, image).unwrap().art.appearance.fill_paint() else { panic!("gradient mask fill") };
    let geom = paint.geom.unwrap();
    let axis = geom.end - geom.start;
    let opacity_position = |point: Point| (point - geom.start).dot(axis) / axis.hypot2();
    for (i, point) in corners.into_iter().enumerate() {
        let expected = if i == 0 || i == 3 { 0.0 } else { 1.0 };
        assert!((opacity_position(point) - expected).abs() < 1e-9, "gradient aligns with edge at {point:?}");
    }

    s.select_tool("gradient", crate::tooling::ViewInfo::default()).unwrap();
    assert_eq!(s.tool_id(), "gradient");
    // This command uses the active paint when its own stroke argument is omitted.
    let (start, end) = ([28.0, 42.0], [138.0, 58.0]);
    s.execute("paint.setGradientGeom", &json!({"start": start, "end": end})).unwrap();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    let Paint::Gradient(edited) = mask(&s, image).unwrap().art.appearance.fill_paint() else { panic!("edited gradient mask fill") };
    let edited = edited.geom.unwrap();
    assert_eq!(([edited.start.x, edited.start.y], [edited.end.x, edited.end.y]), (start, end));
}

#[test]
fn bitmap_gradient_mask_refuses_to_replace_an_existing_opacity_mask() {
    let mut s = session();
    let image = add_test_bitmap(&mut s, 20.0, 20.0, 200.0, 200.0);
    s.execute("transparency.makeOpacityMask", &json!({"gradient": false})).unwrap();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    let original_mask = mask(&s, image).unwrap().clone();
    let before_doc = doc(&s).clone();
    let before_selection = s.doc().unwrap().selection.clone();
    let before_undo = s.doc().unwrap().history.undo.len();
    let err = s.execute("transparency.makeOpacityMask", &json!({"ids": [image.0], "gradient": true})).unwrap_err();
    assert!(err.to_string().ends_with("the bitmap already has an opacity mask"), "{err}");
    assert!(*doc(&s) == before_doc);
    assert_eq!(mask(&s, image), Some(&original_mask));
    assert_eq!(s.doc().unwrap().selection, before_selection);
    assert_eq!(s.doc().unwrap().history.undo.len(), before_undo);
}
