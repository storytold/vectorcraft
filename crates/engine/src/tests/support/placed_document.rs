/// A VectorCraft document at `path`: one `w`×`h` artboard filled with `rgb` (and `extra` more
/// rectangles, which change the file's size).
fn source(path: &str, w: f64, h: f64, rgb: [u8; 3], extra: usize) {
    let mut d = Document::new(w, h);
    let layer = d.layers[0].id;
    let [r, g, b] = rgb;
    for i in 0..=extra {
        let id = d.alloc_id();
        let look = Appearance::basic(Paint::solid(Color::rgb8(r, g, b)), Paint::None, 0.0);
        d.insert(Some(layer), i, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, w, h)), look)).unwrap();
    }
    write(path, &vectorcraft_format::save_file(&d));
}

/// A document drawing symbol `Star` (a blue 100×50 rectangle) at `path`, titled `title` (tests
/// that remove the file give it content of its own: files read are cached by content).
fn star_source(path: &str, title: &str) {
    let mut d = Document::new(100.0, 50.0);
    d.title = title.into();
    let layer = d.layers[0].id;
    let art = Node::path(vectorcraft_doc::NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(BLUE));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Star".into(), art: std::sync::Arc::new(art) });
    let id = d.alloc_id();
    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    write(path, &vectorcraft_format::save_file(&d));
}

fn look(c: [u8; 3]) -> Appearance {
    Appearance::basic(Paint::solid(Color::rgb8(c[0], c[1], c[2])), Paint::None, 0.0)
}

/// Place `path` (linked: the default), centred on the artboard → its id.
fn place(s: &mut Session, path: &str) -> NodeId {
    let r = s.execute("file.place", &json!({"path": path, "at": [200, 150]})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    NodeId(r["ids"][0].as_u64().unwrap())
}

fn placed(s: &Session, id: NodeId) -> PlacedDocument {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::PlacedDocument(p) => (**p).clone(),
        k => panic!("not a placed document: {k:?}"),
    }
}

fn decode(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

/// What the sublayer in the art of [`dressed_art`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sublayer {
    /// An ordinary layer that holds a blue square.
    Art,
    /// A template layer that holds the blue square.
    Template,
    /// A template layer that holds nothing.
    EmptyTemplate,
}

/// Art of `d`: `art`, an empty layer or group, dressed by `look_id`, a fill or an effect of its own,
/// that holds a green square and the sublayer `Notes`.
fn dressed_art(d: &mut Document, mut art: Node, look_id: &str, sublayer: Sublayer) -> std::sync::Arc<Node> {
    use std::sync::Arc;
    use vectorcraft_doc::{Effect, LayerColor};

    let green = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), look([0, 255, 0]));
    let blue = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(60.0, 40.0, 80.0, 60.0)), look(BLUE));
    let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
    if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
        *template = sublayer != Sublayer::Art;
        if sublayer != Sublayer::EmptyTemplate {
            children.push(Arc::new(blue));
        }
    }
    *art.children_mut().unwrap() = vec![Arc::new(green), Arc::new(notes)];
    if look_id == "fill" {
        art.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    } else {
        // Scales about the center of all the art it reads.
        art.appearance.effects.push(Effect { id: look_id.into(), params: json!({"scaleH": 50, "scaleV": 50}), visible: true });
    }
    Arc::new(art)
}

/// A 100×80 pt document at `path` that shows symbol `Dressed`, a layer of [`dressed_art`].
fn dressed_symbol_source(path: &str, look_id: &str, sublayer: Sublayer) {
    let mut d = Document::new(100.0, 80.0);
    let art = Node::layer(d.alloc_id(), "Art", vectorcraft_doc::LayerColor::Preset(0));
    let art = dressed_art(&mut d, art, look_id, sublayer);
    d.symbols.push(vectorcraft_doc::Symbol { name: "Dressed".into(), art, dynamic: false });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dressed".into(), xf: craft_geom::Affine::IDENTITY });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance).unwrap();
    write(path, &vectorcraft_format::save_file(&d));
}

/// A 100×80 pt document at `path` that shows a group of [`dressed_art`] and holds symbol, pattern
/// and graph design `Dressed` of such art, which nothing uses.
fn dressed_group_source(path: &str, look_id: &str, sublayer: Sublayer) {
    let mut d = Document::new(100.0, 80.0);
    let [shown, symbol, tile, design] = [(); 4].map(|()| {
        let group = Node::group(d.alloc_id(), vec![]);
        dressed_art(&mut d, group, look_id, sublayer)
    });
    d.symbols.push(vectorcraft_doc::Symbol { name: "Dressed".into(), art: symbol, dynamic: false });
    d.patterns.push(vectorcraft_doc::PatternDef::new("Dressed", vec![tile]));
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Dressed".into(), art: design });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, std::sync::Arc::unwrap_or_clone(shown)).unwrap();
    write(path, &vectorcraft_format::save_file(&d));
}

/// The number of objects in the `Notes` sublayers of `n`.
fn notes_in(n: &Node) -> usize {
    let mut held = 0;
    n.walk(&mut |c| {
        if c.name.as_deref() == Some("Notes") {
            held += c.children().map_or(0, Vec::len);
        }
    });
    held
}

/// A file made from scratch at `path` in `format` (`pdf`, or `ai`: a PDF-compatible .ai): one
/// 100×50 page per color of `pages`, filled with it (`extra` more rectangles on each change the
/// file's size).
fn pdf_source(path: &str, format: &str, pages: &[[u8; 3]], extra: usize) {
    let d = pdf_artwork(pages, extra);
    let p = if format == "ai" { json!({"pdfCompatible": true}) } else { json!({"range": "all", "preserveEditing": false}) };
    write(path, &cmd::fileio::encode_all(&d, format, &p).unwrap().files[0].1);
}

fn pdf_artwork(pages: &[[u8; 3]], extra: usize) -> Document {
    let mut d = Document::new(100.0, 50.0);
    let layer = d.layers[0].id;
    for (i, rgb) in pages.iter().enumerate() {
        let x = i as f64 * 150.0;
        let page = Rect::new(x, 0.0, x + 100.0, 50.0);
        if i > 0 {
            let mut b = d.artboards[0].clone();
            (b.id, b.rect) = (i as u32 + 1, page);
            d.artboards.push(b);
        }
        for _ in 0..=extra {
            let id = d.alloc_id();
            d.insert(Some(layer), usize::MAX, Node::path(id, shapes::rectangle(page), look(*rgb))).unwrap();
        }
    }
    d
}

// A synthetic editing-data file whose placed art is initially available only as its preview.
fn placed_preview_source(path: &str, link: &str, page: bool) {
    use vectorcraft_testkit::ai;

    let at = link.replace('\\', "/");
    let dictionary = if page { "%_/ArtDictionary :\n%_1 /Int (AI11 PlacedPDFPageIndex) ,\n%_4 /Int (AI11 PlacedPDFCropTo) ,\n%_;\n%_\n" } else { "" };
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 20 80] 0 0 600 600 4 4 0\n({at})`\n%%IncludeFile:{at}\n\
         %AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x0a\x0a\x73\x7f\x0a\x0a\x73\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n{dictionary}"
    );
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &place));
    let pdf = if page { "0.54 0.54 0.95 rg 20 20 60 60 re f" } else { "BT /F1 12 Tf 10 50 Td (Saved without its PDF part) Tj ET" };
    write(path, &ai::ai(data.as_bytes(), pdf));
}

/// The document at 1 px per point over white, as RGBA rows.
fn picture(s: &Session) -> Vec<u8> {
    vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixels
}

/// The share of channel values more than 8 apart between `a` and `b`.
fn changed(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).filter(|(x, y)| x.abs_diff(**y) > 8).count() as f64 / a.len() as f64
}

/// The red, green and blue of `picture` at (`x`, `y`).
fn picture_at(picture: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = (y * 400 + x) * 4;
    [picture[i], picture[i + 1], picture[i + 2]]
}

/// A blend with four steps between a blue 40 by 20 pt placed document and a red one turned by 90°,
/// each in a group of its own when `grouped`.
fn blend_of_placed(s: &mut Session, dir: &Folder, grouped: bool) -> NodeId {
    let keys = [("blue.vectorcraft", BLUE, 100.0, 0.0), ("red.vectorcraft", RED, 300.0, 90.0)].map(|(name, rgb, x, turn)| {
        let src = dir.file(name);
        source(&src, 40.0, 20.0, rgb, 0);
        let r = s.execute("file.place", &json!({"path": src, "at": [x, 150]})).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        s.edit("Turn", |d, _| {
            let layer = d.layers[0].id;
            let mut n = (*d.remove(id)?).clone();
            n.transform(craft_geom::Affine::rotate_about(f64::to_radians(turn), craft_geom::Point::new(x, 150.0)), false);
            if grouped {
                n = Node::group(d.alloc_id(), vec![n.into()]);
            }
            Ok(d.insert(Some(layer), usize::MAX, n)?)
        })
        .unwrap()
    });
    let blend = s.execute("object.blend.make", &json!({"ids": keys.map(|k| k.0), "steps": 4})).unwrap();
    NodeId(blend["id"].as_u64().unwrap())
}

/// A document at `path` of `paints`, each filling a strip of the 100×50 artboard, at `opacity`.
fn strips_source(path: &str, swatches: &[vectorcraft_color::Swatch], paints: &[Paint], opacity: f32) {
    let mut d = Document::new(100.0, 50.0);
    d.swatches.extend(swatches.iter().cloned());
    let layer = d.layers[0].id;
    let w = 100.0 / paints.len() as f64;
    for (i, paint) in paints.iter().enumerate() {
        let id = d.alloc_id();
        let x = i as f64 * w;
        let mut n = Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + w, 50.0)), Appearance::basic(paint.clone(), Paint::None, 0.0));
        n.opacity = opacity;
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    write(path, &vectorcraft_format::save_file(&d));
}

/// A small opaque or translucent image, made here for the flattening fixtures.
fn flatten_image(alpha: u8) -> vectorcraft_doc::ImageBlob {
    let img = craft_image_codecs::Image::from_raw(
        4,
        4,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        [200, 30, 30, alpha].repeat(16),
    )
    .unwrap();
    vectorcraft_doc::ImageBlob::new("image/png", craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &Default::default()).unwrap())
}

fn flatten_image_node(id: NodeId, rect: Rect) -> Node {
    Node::new(
        id,
        NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
            key: "pic".into(),
            width: 4,
            height: 4,
            xf: craft_geom::Affine::translate(rect.origin().to_vec2())
                * craft_geom::Affine::scale_non_uniform(rect.width() / 4.0, rect.height() / 4.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    )
}

/// `path` with a 1 pt stroke in art brush `Pale`, a red 100×50 rectangle of `opacity`, which `d` gets.
fn pale_brushed(d: &mut Document, opacity: f32, path: craft_geom::PathData) -> Node {
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
    art.opacity = opacity;
    let brush = vectorcraft_brush::ArtBrush { art, colorization: vectorcraft_brush::Colorization::None, ..Default::default() };
    vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Pale".into(), kind: vectorcraft_brush::BrushKind::Art(brush) }]);
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Pale".into());
    Node::path(d.alloc_id(), path, appearance)
}

/// Whether the warnings of an export or print reply say that transparency is flattened.
fn warns_flattened(reply: &Value) -> bool {
    reply["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(|w| w.contains("transparency is flattened"))))
}
