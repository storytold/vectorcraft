/// Shapes in four colors on white: a red disc, a blue bar, a green square and a thin black line.
fn art() -> Raster {
    Raster::from_fn(120, 90, |x, y| {
        let (fx, fy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        if (fx - 30.0).powi(2) + (fy - 30.0).powi(2) <= 400.0 {
            [220, 30, 30, 255]
        } else if (60.0..110.0).contains(&fx) && (10.0..25.0).contains(&fy) {
            [30, 60, 200, 255]
        } else if (70.0..100.0).contains(&fx) && (45.0..75.0).contains(&fy) {
            [40, 160, 60, 255]
        } else if (10.0..110.0).contains(&fx) && (82.0..84.0).contains(&fy) {
            [0, 0, 0, 255]
        } else {
            [255, 255, 255, 255]
        }
    })
}

/// A document with `r` placed at (100, 100), scaled ×2, and selected.
fn doc_with(r: &Raster) -> (Session, NodeId) {
    let mut s = Session::new();
    let id = new_doc_with(&mut s, r);
    (s, id)
}

/// A new document in `s` holding `r` as a selected image.
fn new_doc_with(s: &mut Session, r: &Raster) -> NodeId {
    s.execute("file.new", &json!({"width": 2000, "height": 1000})).unwrap();
    let png = r.encode_png();
    let (w, h) = (r.width, r.height);
    s.edit("img", |d, sel| {
        d.images.insert("img1".into(), ImageBlob::new("image/png", png));
        let id = d.alloc_id();
        let l = d.default_layer();
        let image = ImageObject {
            key: "img1".into(),
            width: w,
            height: h,
            xf: Affine::translate((100.0, 100.0)) * Affine::scale(2.0),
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

fn all_styles() -> Vec<&'static str> {
    offline::STYLES.iter().map(|s| s.id).collect()
}

fn generate(s: &mut Session, p: Value) -> crate::Result<Value> {
    s.execute("conceptVector.generate", &p)
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// The seam fills before the unchanged traced fills, mapped back to the image's pixels.
fn seam_fills_before_trace<'a>(raster: &Raster, variation: &'a Variation, back: Affine) -> &'a [VectorPath] {
    let params = offline::style_params(&variation.style, 50).unwrap();
    let traced = vectorcraft_trace::trace(raster, &params);
    let fills: Vec<_> = traced
        .paths
        .into_iter()
        .map(|p| VectorPath { path: p.path.transformed(back), fill: Some(p.color), stroke: None, square_caps: false })
        .collect();
    assert!(!fills.is_empty(), "the reference trace has fills");
    let seams = variation.paths.len().checked_sub(fills.len()).expect("the traced fills are kept");
    assert_eq!(&variation.paths[seams..], fills, "the traced fills follow the seam fills unchanged");
    &variation.paths[..seams]
}

/// Every filled path stays inside the image's pixel box.
fn fills_stay_inside_image(variation: &Variation, width: u32, height: u32) {
    for p in &variation.paths {
        assert!(p.fill.is_some() && p.stroke.is_none(), "seams and traced paths are filled");
        let b = p.path.bounds().expect("a filled path has bounds");
        assert!(
            b.x0 >= -1e-6 && b.y0 >= -1e-6 && b.x1 <= f64::from(width) + 1e-6 && b.y1 <= f64::from(height) + 1e-6,
            "{b:?} reaches past the border"
        );
    }
}

/// The bounds of object `id` in the document.
fn bounds(s: &Session, id: u64) -> craft_geom::Rect {
    let d = &s.doc().unwrap().doc;
    vectorcraft_render::painted_bounds(d, d.node(NodeId(id)).unwrap()).unwrap()
}
