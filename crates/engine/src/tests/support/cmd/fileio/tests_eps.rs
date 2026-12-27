fn session(width: f64, height: f64, artboards: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": width, "height": height, "artboards": artboards})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

/// The PostScript of an EPS file (behind its preview header, if any).
fn postscript(bytes: &[u8]) -> String {
    String::from_utf8(vectorcraft_eps::sections(bytes).unwrap().0.to_vec()).unwrap()
}

fn dsc(ps: &str, key: &str) -> Option<String> {
    let prefix = format!("%%{key}:");
    ps.lines().find_map(|l| l.strip_prefix(&prefix)).map(|v| v.trim().to_string())
}

fn warnings(r: &Value) -> Vec<String> {
    r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect()
}

/// A 300 × 160 pt rectangle at (20, 20) filled with a red-to-blue linear gradient (`end`: the
/// blue stop's opacity in percent).
fn gradient_rect(s: &mut Session, end: u32) -> u64 {
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 300, "height": 160})).unwrap()["id"].as_u64().unwrap();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff", "opacity": end}]);
    s.execute("paint.setFill", &json!({"ids": [id], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
    id
}

/// The EPS of the first artboard in RGB without preview or thumbnail, flattened with `preset`,
/// its page code without the comment lines, and the export's warnings.
fn flat_eps(s: &mut Session, preset: &str) -> (Vec<u8>, String, Vec<String>) {
    flat_eps_with(s, preset, json!({}))
}

/// The EPS, page code and warnings with extra export options.
fn flat_eps_with(s: &mut Session, preset: &str, extra: Value) -> (Vec<u8>, String, Vec<String>) {
    let mut opts = json!({"artboards": [0], "flattenerPreset": preset, "previewFormat": "none", "thumbnails": false, "cmykPostScript": false});
    opts.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let r = s.execute("document.exportEps", &opts).unwrap();
    let bytes = b64(&r);
    let code = postscript(&bytes).lines().filter(|l| !l.starts_with('%')).collect::<Vec<_>>().join("\n");
    (bytes, code, warnings(&r))
}

/// The most any channel of a pixel inside `area` (but for those `edge` names) differs between the
/// document of `s` and what the EPS `bytes` prints, both drawn over white at 1 px per point, and
/// that pixel.
fn printed_difference(s: &Session, bytes: &[u8], area: craft_geom::Rect, edge: impl Fn(f64, f64) -> bool) -> (u8, (u32, u32)) {
    drawn_difference(s, &vectorcraft_eps::import_with(bytes, false).unwrap().document, area, edge)
}

/// [`printed_difference`] for a file read back as `back`.
fn drawn_difference(s: &Session, back: &vectorcraft_doc::Document, area: craft_geom::Rect, edge: impl Fn(f64, f64) -> bool) -> (u8, (u32, u32)) {
    let page = craft_geom::Rect::new(0.0, 0.0, 400.0, 200.0);
    let want = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, page, 1.0, true);
    let got = vectorcraft_render::Renderer::new().render_region(back, page, 1.0, true);
    let mut most = (0, (0, 0));
    for y in area.y0 as u32..area.y1 as u32 {
        for x in area.x0 as u32..area.x1 as u32 {
            if edge(f64::from(x) + 0.5, f64::from(y) + 0.5) {
                continue;
            }
            let (a, b) = (want.pixel(x, y), got.pixel(x, y));
            let off = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).fold(0, u8::max);
            if off > most.0 {
                most = (off, (x, y));
            }
        }
    }
    most
}

/// A red PNG `w` by `h` pixels whose alpha at column x is `alpha(x)`.
fn red_png(w: u32, h: u32, alpha: impl Fn(u32) -> u8) -> Vec<u8> {
    let pixels = (0..h).flat_map(|_| (0..w).flat_map(|x| [220, 20, 40, alpha(x)])).collect();
    let layout = craft_image_codecs::ChannelLayout::Rgba;
    let img = craft_image_codecs::Image::from_raw(w, h, layout, craft_image_codecs::SampleType::U8, pixels).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &Default::default()).unwrap()
}

/// The alpha of a 120 pixel wide image that fades from opaque on the left to nearly clear.
fn fade(x: u32) -> u8 {
    250 - 2 * x as u8
}

/// Places `png` over (40, 40)–(160, 100), above a yellow rectangle `under` (x, y, width, height).
/// → the image's id.
fn image_over_yellow(s: &mut Session, png: &[u8], under: [f64; 4]) -> u64 {
    filled_rect(s, under, "#ffdd00");
    place_red(s, png, [40.0, 40.0, 120.0, 60.0])
}

/// A rectangle (x, y, width, height) filled with `color`, not selected.
fn filled_rect(s: &mut Session, [x, y, width, height]: [f64; 4], color: &str) {
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": color})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
}

/// A rectangle (x, y, width, height) without fill and stroke, not selected.
fn unpainted_rect(s: &mut Session, [x, y, width, height]: [f64; 4]) {
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].as_u64().unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(vectorcraft_doc::NodeId(id)).unwrap().appearance = Default::default();
    s.execute("select.none", &json!({})).unwrap();
}

/// Places `png` over `rect` (x, y, width, height). → its id.
fn place_red(s: &mut Session, png: &[u8], rect: [f64; 4]) -> u64 {
    let placed = json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(png), "rect": rect});
    s.execute("file.place", &placed).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut image = None;
    doc.layers.iter().for_each(|l| {
        l.walk(&mut |n| {
            if matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) {
                image = Some(n.id.0);
            }
        });
    });
    image.unwrap()
}

/// Whether a warning says transparency was flattened, and whether one says that image pixels were
/// written white or over white.
fn image_notes(w: &[String]) -> (bool, bool) {
    (w.iter().any(|w| w.contains("transparency is flattened")), w.iter().any(|w| w.contains("image pixels are written")))
}
