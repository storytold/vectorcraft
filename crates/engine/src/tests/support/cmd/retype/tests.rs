fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

/// Point text, outlined: the id of the outlines' group.
fn outlined(s: &mut Session, mut p: serde_json::Value) -> u64 {
    // A text without a font is set in the system's default face, which differs from machine to
    // machine and decides which glyphs a near match can tell apart.
    if p.get("font").is_none() {
        p["font"] = json!("Source Sans 3");
        p["style"] = json!("Regular");
    }
    let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap()
}

fn text_of(s: &Session, id: u64) -> TextObject {
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text object") };
    (**t).clone()
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

/// Where type `t` draws each glyph that has ink, in document space.
fn glyph_places(t: &TextObject) -> Vec<kurbo::Point> {
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    lay.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| t.xf * (g.xf * kurbo::Point::ORIGIN)).collect()
}

fn assert_same_places(a: &TextObject, b: &TextObject) {
    let (pa, pb) = (glyph_places(a), glyph_places(b));
    assert_eq!(pa.len(), pb.len());
    for (x, y) in pa.iter().zip(&pb) {
        assert!(x.distance(*y) < 0.05, "{x:?} vs {y:?}");
    }
}

/// Every path of object `id` and the objects inside it, as one path in document space.
fn outline_of(s: &Session, id: u64) -> kurbo::BezPath {
    let mut out = kurbo::BezPath::new();
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().walk(&mut |n: &vectorcraft_doc::Node| {
        if let NodeKind::Path { path, .. } = &n.kind {
            out.extend(path.to_bezpath().iter());
        }
    });
    out
}

/// `path` drawn black on white, anti-aliased, at `k` pixels per point with a margin of `pad`
/// pixels: the PNG, and the transform from document space to its pixels.
fn drawn(path: &kurbo::BezPath, k: f64, pad: f64) -> (Vec<u8>, kurbo::Affine) {
    use kurbo::Shape;
    let bb = path.bounding_box();
    let xf = kurbo::Affine::translate((pad, pad)) * kurbo::Affine::scale(k) * kurbo::Affine::translate((-bb.x0, -bb.y0));
    let (w, h) = ((bb.width() * k + 2.0 * pad).ceil() as usize, (bb.height() * k + 2.0 * pad).ceil() as usize);
    let mut lines: Vec<(kurbo::Point, kurbo::Point)> = vec![];
    let (mut start, mut at) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
    kurbo::flatten((xf * path.clone()).iter(), 0.02, |el| match el {
        kurbo::PathEl::MoveTo(p) => (start, at) = (p, p),
        kurbo::PathEl::LineTo(p) => {
            lines.push((at, p));
            at = p;
        }
        kurbo::PathEl::ClosePath => {
            lines.push((at, start));
            at = start;
        }
        _ => {}
    });
    // Coverage by nonzero winding, from four rows of samples per pixel and exact spans across.
    const SUB: usize = 4;
    let mut cover = vec![0f64; w * h];
    for row in 0..h {
        for sub in 0..SUB {
            let y = row as f64 + (sub as f64 + 0.5) / SUB as f64;
            let mut xs: Vec<(f64, i32)> = lines
                .iter()
                .filter(|(a, b)| (a.y <= y) != (b.y <= y))
                .map(|(a, b)| (a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x), if b.y > a.y { 1 } else { -1 }))
                .collect();
            xs.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut wind, mut from) = (0, 0.0);
            for (x, d) in xs {
                let before = wind;
                wind += d;
                if before == 0 && wind != 0 {
                    from = x;
                } else if before != 0 && wind == 0 {
                    for px in (from.floor().max(0.0) as usize)..(x.ceil().min(w as f64) as usize) {
                        let part = x.min(px as f64 + 1.0) - from.max(px as f64);
                        cover[row * w + px] += part.max(0.0) / SUB as f64;
                    }
                }
            }
        }
    }
    let png = vectorcraft_trace::Raster::from_fn(w as u32, h as u32, |x, y| {
        let c = 255 - (cover[y as usize * w + x as usize].min(1.0) * 255.0).round() as u8;
        [c, c, c, 255]
    })
    .encode_png();
    (png, xf)
}

/// `png` placed embedded and selected alone: its id and its pixels-to-document transform.
fn placed_image(s: &mut Session, png: &[u8]) -> (u64, kurbo::Affine) {
    s.execute("file.place", &json!({"name": "lettering.png", "dataBase64": vectorcraft_format::base64_encode(png), "link": false})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let NodeKind::Image(img) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("an image") };
    let xf = img.xf;
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    (id.0, xf)
}

/// Point text drawn into an image at `k` pixels per point and placed, its outlines left aside: the
/// image's id and the transform from the text's document space to the image's.
fn lettering(s: &mut Session, p: serde_json::Value, k: f64) -> (u64, kurbo::Affine) {
    let g = outlined(s, p);
    let (png, to_pixels) = drawn(&outline_of(s, g), k, 12.0);
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    let (id, img_xf) = placed_image(s, &png);
    (id, img_xf * to_pixels)
}

/// "Type" in white on black, drawn into an image that is placed and selected alone: its id.
fn light_lettering(s: &mut Session) -> u64 {
    let g = outlined(s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    let (png, _) = drawn(&outline_of(s, g), 3.0, 12.0);
    let r = vectorcraft_trace::Raster::decode_to_fit(&png).unwrap();
    let inverted = vectorcraft_trace::Raster::from_fn(r.width, r.height, |x, y| {
        let [c, ..] = r.pixel(x, y);
        [255 - c, 255 - c, 255 - c, 255]
    })
    .encode_png();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    placed_image(s, &inverted).0
}
