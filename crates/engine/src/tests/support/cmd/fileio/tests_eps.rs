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

/// A red rectangle under a blue one that is alone in a layer at the top of the document, in a
/// sublayer or in a group (`owner`). → the session and the id of what holds the blue rectangle.
fn blue_over_red(owner: &str) -> (Session, vectorcraft_doc::NodeId) {
    use std::sync::Arc;
    use vectorcraft_doc::{LayerColor, Node};
    let mut s = session(400.0, 200.0, 1);
    filled_rect(&mut s, [20.0, 20.0, 120.0, 120.0], "#ff0000");
    filled_rect(&mut s, [80.0, 60.0, 120.0, 100.0], "#0000ff");
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let id = doc.alloc_id();
    let members = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
    let blue = members.pop().unwrap();
    let mut over = if owner == "group" { Node::group(id, vec![]) } else { Node::layer(id, "Over", LayerColor::Preset(1)) };
    over.children_mut().unwrap().push(blue);
    if owner == "layer" {
        doc.layers.push(Arc::new(over));
    } else {
        members.push(Arc::new(over));
    }
    (s, id)
}

/// The opacity of a layer at the top of the document is flattened as that of a sublayer or a group
/// with the same art is, and nothing is written opaque.
#[test]
fn the_opacity_of_a_top_layer_is_flattened_as_that_of_a_sublayer_or_group() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for owner in ["layer", "sublayer", "group"] {
        let (mut s, over) = blue_over_red(owner);
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(over).unwrap().opacity = 0.5;
        let (bytes, code, w) = flat_eps(&mut s, "medium");
        assert!(image_notes(&w).0 && !w.iter().any(|w| w.contains("written opaque")), "{owner}: {w:?}");
        let mut colors: Vec<&str> = code.lines().filter(|l| l.ends_with(" rg")).collect();
        colors.sort_unstable();
        assert_eq!(colors, ["0.5 0 0.5 rg", "0.5 0.5 1 rg", "1 0 0 rg"], "{owner}: {code}");
        // The document in the file keeps the opacity.
        let native = vectorcraft_format::load(&vectorcraft_eps::native(&bytes).unwrap()).unwrap();
        assert!(native.any_node(|n| n.opacity == 0.5), "{owner}");
    }
}

/// The step that a blend draws between two hidden keys at half opacity is flattened over the art below
/// it, and the file prints the step as the document shows it. Between hidden opaque keys nothing is
/// flattened.
#[test]
fn a_step_between_hidden_see_through_keys_is_flattened() {
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Node, NodeKind};
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for (opacity, flattened) in [(0.5, true), (1.0, false)] {
        let mut s = session(400.0, 200.0, 1);
        filled_rect(&mut s, [20.0, 20.0, 200.0, 120.0], "#ff0000");
        filled_rect(&mut s, [30.0, 60.0, 40.0, 40.0], "#0000ff");
        filled_rect(&mut s, [170.0, 60.0, 40.0, 40.0], "#0000ff");
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let id = doc.alloc_id();
        let members = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
        let mut keys = members.split_off(1);
        assert_eq!(keys.len(), 2, "the two blue squares");
        for key in &mut keys {
            let key = Arc::make_mut(key);
            (key.opacity, key.visible) = (opacity, false);
        }
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        members.push(Arc::new(Node::new(id, NodeKind::Blend { children: keys, spec })));
        let (bytes, _, w) = flat_eps(&mut s, "high");
        assert_eq!(image_notes(&w).0, flattened, "opacity {opacity}: {w:?}");
        assert!(!w.iter().any(|w| w.contains("written opaque")), "opacity {opacity}: {w:?}");
        let near = |v: f64, edges: &[f64]| edges.iter().any(|e| (v - e).abs() < 2.0);
        let edge = |x: f64, y: f64| near(x, &[20.0, 100.0, 140.0, 220.0]) || near(y, &[20.0, 60.0, 100.0, 140.0]);
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(10.0, 10.0, 230.0, 150.0), edge);
        assert!(off <= 6, "opacity {opacity}: the file prints colors {off}/255 off at {at:?}");
    }
}

/// The blend mode and the opacity mask of a layer at the top of the document print over the art of
/// the layer below as the document shows them.
#[test]
fn a_top_layer_prints_its_blend_mode_and_opacity_mask() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for kind in ["blend", "mask"] {
        let (mut s, over) = blue_over_red("layer");
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let window = vectorcraft_doc::Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 80.0, 180.0, 150.0)),
            vectorcraft_doc::Appearance::basic(
                vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 255, 255)),
                vectorcraft_color::Paint::None,
                0.0,
            ),
        );
        let layer = doc.node_mut(over).unwrap();
        if kind == "mask" {
            layer.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(window, true)));
        } else {
            layer.blend = vectorcraft_color::BlendMode::Multiply;
        }
        let (bytes, _, w) = flat_eps(&mut s, "high");
        assert!(image_notes(&w).0 && !w.iter().any(|w| w.contains("written opaque")), "{kind}: {w:?}");
        // The edges of the two rectangles and of the mask are resampled.
        let near = |v: f64, edges: &[f64]| edges.iter().any(|e| (v - e).abs() < 2.0);
        let edge = |x: f64, y: f64| near(x, &[20.0, 80.0, 100.0, 140.0, 180.0, 200.0]) || near(y, &[20.0, 60.0, 80.0, 140.0, 150.0, 160.0]);
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(10.0, 10.0, 210.0, 170.0), edge);
        assert!(off <= 6, "{kind}: the file prints colors {off}/255 off at {at:?}");
    }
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
