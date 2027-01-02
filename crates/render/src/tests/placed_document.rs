//! Placed documents on screen: drawn from bitmaps made in the background (a placeholder until
//! then), the same as drawn exactly; exports draw them exactly at once.

use craft_geom::shapes;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, ImageBlob, LinkInfo, Node, NodeId, NodeKind, PlacedDocument};

use crate::*;

/// A 4×4 CMYK image in magenta and yellow inks.
static RED_INKS: std::sync::LazyLock<ImageBlob> = std::sync::LazyLock::new(|| {
    let inks = vectorcraft_doc::cmyk::Inks::new(4, 4, [0, 233, 219, 3].repeat(16)).unwrap();
    ImageBlob::cmyk_tiff(&inks).unwrap()
});

/// Drop the decoded pixels of [`RED_INKS`], so that the next draw reads its inks.
fn forget_red_inks() {
    let (key, ..) = crate::blobs::blob_key(&RED_INKS);
    crate::images::store().remove(&key);
}

/// What a `nested-extent` file reads as ([`blue_page`]).
fn nested_extent_page(bytes: &[u8]) -> (Document, Node, Rect) {
    let mut d = Document::new(40.0, 20.0);
    let (key, inner) = if bytes.ends_with(b"nib") {
        ("inner-nib", b"nib".as_slice())
    } else if bytes.ends_with(b"bad") {
        ("inner-extent", b"bad".as_slice())
    } else if bytes.ends_with(b"moved") {
        ("inner-moved", b"moved inner page".as_slice())
    } else if bytes.ends_with(b"shadowed") {
        ("inner-shadowed", b"shadowed".as_slice())
    } else {
        ("inner-extent", b"tall".as_slice())
    };
    d.images.insert(key.into(), ImageBlob::new("application/json", inner.to_vec()));
    let mut art = placed_node(2, key, 40.0, 20.0, Affine::IDENTITY);
    if let NodeKind::PlacedDocument(p) = &mut art.kind {
        p.bounding = bytes.ends_with(b"shadowed");
    }
    if bytes.ends_with(b"moved") {
        art = reshaped(Arc::new(art), "effect");
    }
    if bytes.ends_with(b"symbol") {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nested extent".into(), art: Arc::new(art) });
        art = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Nested extent".into(), xf: Affine::IDENTITY });
    }
    (d, art, Rect::new(0.0, 0.0, 40.0, 20.0))
}

/// The page of a [`blue_page`] file whose bytes are `brushed-` and then `file`.
fn brushed_page(file: &[u8]) -> (Document, Node, Rect) {
    let mut d = Document::new(40.0, 20.0);
    let instance = |id, symbol: &str| Node::new(id, NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let brush = if file.starts_with(b"stamp") {
        let square = shapes::rectangle(Rect::new(-4.0, -4.0, 4.0, 4.0));
        let square = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Stamp".into(), art: Arc::new(square) });
        let scatter = vectorcraft_brush::Scatter { art: instance(d.alloc_id(), "Stamp"), ..Default::default() };
        vectorcraft_brush::Brush { kind: vectorcraft_brush::BrushKind::Scatter(scatter), ..nib(8.0) }
    } else {
        nib(if file.starts_with(b"wide") { 8.0 } else { 2.0 })
    };
    vectorcraft_brush::store(&mut d, &[brush]);
    let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
    let page = Node::path(d.alloc_id(), shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    let mut line = nib_line(d.alloc_id(), 5.0, 35.0, if file.ends_with(b"edge") { 20.0 } else { 10.0 });
    if file.starts_with(b"wide-symbol") || file.starts_with(b"thin-symbol") {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Line".into(), art: Arc::new(line) });
        line = instance(d.alloc_id(), "Line");
    }
    let art = Node::group(d.alloc_id(), vec![Arc::new(page), Arc::new(line)]);
    (d, art, frame)
}

thread_local! {
    /// The art of the tile of [`in_tile`], the same in every file read on this thread, so that a tile
    /// kept for one file serves the next.
    static TILE_ART: std::cell::OnceCell<Arc<Node>> = const { std::cell::OnceCell::new() };
}

/// `page`, or, with `tiled` set, a page filled with a pattern of `d` whose tile is the first such
/// `page` on this thread.
fn in_tile(d: &mut Document, page: Node, tiled: bool) -> Node {
    if !tiled {
        return page;
    }
    let tile = Rect::new(0.0, 0.0, 40.0, 20.0);
    let art = TILE_ART.with(|art| art.get_or_init(|| Arc::new(page)).clone());
    let mut def = vectorcraft_doc::pattern::PatternDef::new("Page", vec![art]);
    def.tile = tile;
    d.patterns.push(def);
    let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Page"), Paint::None, 0.0);
    Node::path(NodeId(2), shapes::rectangle(tile), look)
}

/// The page of a [`blue_page`] file that places the file `key`: `bytes` start with `places `,
/// `places-moved ` or `places-bent `.
fn placing_page(bytes: &[u8], key: &str) -> Option<(Document, Node, Rect)> {
    let mut d = Document::new(40.0, 20.0);
    d.images.insert(key.into(), white_preview());
    let mut art = placed_node(2, key, 40.0, 20.0, Affine::IDENTITY);
    if !bytes.starts_with(b"places ") {
        art = reshaped(Arc::new(art), if bytes.starts_with(b"places-bent") { "envelope" } else { "effect" });
    }
    Some((d, art, Rect::new(0.0, 0.0, 40.0, 20.0)))
}

/// The rectangle that covers the artboard of a [`blue_page`] file, blue or with the paint, effect or
/// blend mode that the start of `bytes` asks for. `d` gets the color mode and the pattern it needs.
fn painted_page(d: &mut Document, bytes: &[u8]) -> Node {
    let ink = if bytes.starts_with(b"black-plate") { Color::cmyk(0.0, 0.0, 0.0, 1.0) } else { Color::rgb(0.0, 0.0, 1.0) };
    let blue = Appearance::basic(Paint::solid(ink), Paint::None, 0.0);
    let mut page = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), blue);
    if bytes.starts_with(b"contour") {
        use vectorcraft_color::{ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};

        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let contour = Some(ContourGradient { distance: 10.0, ..Default::default() });
        let paint = GradientPaint { contour, ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) };
        page.appearance = Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0).into();
        page = in_tile(d, page, bytes.starts_with(b"contour-tile"));
    }
    for quality in ["low", "high"] {
        if bytes.starts_with(format!("extrude-{quality}").as_bytes()) {
            let params = serde_json::json!({"render": {"mode": "rendered", "quality": quality}});
            page.appearance.effects.push(vectorcraft_doc::Effect { id: vectorcraft_effects::EXTRUDE.into(), params, visible: true });
        }
    }
    if bytes.starts_with(b"cmyk-gray") {
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        page.appearance = Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0).into();
        if bytes.starts_with(b"cmyk-gray-half") {
            page.opacity = 0.5;
        }
    }
    if bytes.starts_with(b"cmyk-inks") {
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        page.appearance = Appearance::basic(Paint::solid(Color::cmyk(0.2, 0.7, 0.1, 0.1)), Paint::None, 0.0).into();
    }
    if bytes.starts_with(b"multiply") {
        page.blend = vectorcraft_color::BlendMode::Multiply;
    }
    page
}

/// Every file reads as a 40×20 artboard filled blue; a file whose bytes start with `loop` also
/// places itself (the same key) in its middle, one whose bytes start with `cut` also shows an
/// image whose pixels can't be decoded over its left half, one whose bytes start with `pict` also
/// shows a linked red image over its left half (its own Show Images in Outline Mode off), one
/// whose bytes start with `checker` also shows a 2×2 black and white checker image over all of it,
/// one whose bytes start with `missing-type` also shows type in a family no font has, one whose
/// bytes start with `plugin` also shows a 20×20 black square at its top left with live-effect
/// plug-in [`PLACED_PLUGIN`] as its effect, one whose bytes start with `type ` also shows black
/// 16 pt type in the family named by the rest of its first line, one whose bytes start with
/// `extrude-low` or `extrude-high` gives the blue a rendered Extrude at that quality, one whose
/// bytes start with `tall` also shows a black 10×40 rectangle at its top left that reaches 20
/// points below the artboard, one whose bytes start with `nib` also shows a black vertical line on
/// its left edge that its own brush paints 10 points either side (in a symbol instance with
/// `nib-symbol`), one whose bytes end with `clipped` has its art clipped to the artboard, and one whose bytes start with `bad` can't be read.
/// A file starting with `cmyk-gray` reads as CMYK Gray art, translucent with `-half`;
/// `cmyk-inks` reads as a CMYK fill whose display conversion depends on the working space.
/// A file starting with `torn` reads as a 400×300 page with a Torn Edges rectangle.
/// A file starting with `nested-extent` places a tall file under a prepared resource key;
/// the `symbol` suffix wraps it in a symbol and the `bad` suffix makes the inner file unreadable.
/// With the `nib` suffix the inner file is a `nib` file under a key of its own.
/// A file starting with `places ` places the file whose key follows, of which it stores only a white
/// preview, moved by an effect with `places-moved ` and in an envelope with `places-bent `; one
/// starting with `later-ink` reads as [`spot_page`] with the ink "Later Ink".
/// A file starting with `blank-result` returns a moved Divide result with one painted piece.
/// A file starting with `red-inks` also shows [`RED_INKS`] over its left half.
/// A file starting with `contour` has a contour gradient in place of the blue, which `contour-tile`
/// draws in the tile of a pattern ([`in_tile`]).
/// A file starting with `brushed-wide` or `brushed-thin` reads as a white artboard with a black
/// [`nib_line`] across its middle, along its bottom edge when the bytes end with `edge`, drawn with
/// the file's own [`nib`] of 8 or 2 points. A `-symbol` suffix puts the line in a symbol of the file.
/// In one starting with `brushed-stamp` the file's brush of that name scatters a black square symbol.
/// A file starting with `tiles` also shows the red image of `pict` over its left half, a rectangle
/// filled with a green pattern from x 20 to 30, and from x 30 to 40 an instance of a symbol whose
/// art is another such rectangle.
fn blue_page(p: &PlacedDocument, bytes: &[u8]) -> Option<(Document, Node, Rect)> {
    if let Some(file) = bytes.strip_prefix(b"brushed-") {
        return Some(brushed_page(file));
    }
    if bytes.starts_with(b"blank-result") {
        let mut d = Document::new(40.0, 20.0);
        let near = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 20.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let far = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 0.0, 40.0, 20.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut art = Node::group(d.alloc_id(), vec![Arc::new(near), Arc::new(far)]);
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveV": 1}),
            visible: true,
        });
        return Some((d, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
    }
    if bytes.starts_with(b"nested-extent") {
        return Some(nested_extent_page(bytes));
    }
    if let Some(key) = [b"places ".as_slice(), b"places-moved ", b"places-bent "].into_iter().find_map(|start| bytes.strip_prefix(start)) {
        return placing_page(bytes, std::str::from_utf8(key).ok()?);
    }
    if bytes.starts_with(b"later-ink") {
        return Some(spot_page("Later Ink"));
    }
    if bytes.starts_with(b"bad") {
        return None;
    }
    if bytes.starts_with(b"torn") {
        let d = Document::new(400.0, 300.0);
        let appearance = Appearance::basic(Paint::solid(Color::rgb(0.9, 0.4, 0.1)), Paint::None, 0.0);
        let mut art = Node::path(NodeId(1), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)), appearance);
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "sketch.tornEdges".into(), params: serde_json::json!({}), visible: true });
        return Some((d, art, Rect::new(0.0, 0.0, 400.0, 300.0)));
    }
    let mut d = Document::new(40.0, 20.0);
    d.layers.clear();
    let page = painted_page(&mut d, bytes);
    let mut children = vec![Arc::new(page)];
    if bytes.starts_with(b"multiply many") || bytes.starts_with(b"shadowed many") {
        // Hidden: they count, and the art shows the same.
        let mut hidden = Node::group(NodeId(20), vec![]);
        hidden.visible = false;
        children.extend(std::iter::repeat_n(Arc::new(hidden), 5_000));
    }
    if bytes.starts_with(b"cut") {
        d.images.insert("cut-image".into(), ImageBlob::new("image/png", b"not a PNG: placed document".to_vec()));
        let im = vectorcraft_doc::ImageObject {
            key: "cut-image".into(),
            width: 20,
            height: 20,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        children.push(Arc::new(Node::new(NodeId(3), NodeKind::Image(Box::new(im)))));
    }
    if bytes.starts_with(b"tiles") {
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let green = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
        let mut def = vectorcraft_doc::pattern::PatternDef::new("Green", vec![Arc::new(Node::path(NodeId(11), shapes::rectangle(tile), green))]);
        def.tile = tile;
        d.patterns.push(def);
        let filled = |id: u64, x: f64| {
            let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Green"), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 20.0)), look))
        };
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Tiled".into(), art: filled(12, 30.0) });
        children.push(filled(13, 20.0));
        children.push(Arc::new(Node::new(NodeId(14), NodeKind::SymbolInstance { symbol: "Tiled".into(), xf: Affine::IDENTITY })));
    }
    if bytes.starts_with(b"pict") || bytes.starts_with(b"tiles") {
        let raw = [255u8, 0, 0, 255].repeat(16);
        let red = craft_image_codecs::Image::from_raw(4, 4, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).ok()?;
        let png = craft_image_codecs::encode(&red, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).ok()?;
        d.images.insert("pict-image".into(), ImageBlob::new("image/png", png.to_vec()));
        let im = vectorcraft_doc::ImageObject {
            key: "pict-image".into(),
            width: 4,
            height: 4,
            xf: Affine::scale(5.0),
            link: Some(LinkInfo::new("/art/red.png")),
            placement: Default::default(),
            pixels: None,
        };
        children.push(Arc::new(Node::new(NodeId(4), NodeKind::Image(Box::new(im)))));
    }
    if bytes.starts_with(b"red-inks") {
        d.images.insert("red-inks-image".into(), RED_INKS.clone());
        let im = vectorcraft_doc::ImageObject {
            key: "red-inks-image".into(),
            width: 4,
            height: 4,
            xf: Affine::scale(5.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        children.push(Arc::new(Node::new(NodeId(4), NodeKind::Image(Box::new(im)))));
    }
    if bytes.starts_with(b"checker") {
        let raw: Vec<u8> = (0..4).flat_map(|i| if i == 0 || i == 3 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let checker =
            craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).ok()?;
        let png = craft_image_codecs::encode(&checker, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).ok()?;
        d.images.insert("checker-image".into(), ImageBlob::new("image/png", png.to_vec()));
        let im = vectorcraft_doc::ImageObject {
            key: "checker-image".into(),
            width: 2,
            height: 2,
            xf: Affine::scale_non_uniform(20.0, 10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        children.push(Arc::new(Node::new(NodeId(5), NodeKind::Image(Box::new(im)))));
    }
    if bytes.starts_with(b"missing-type") {
        use vectorcraft_doc::text::{CharStyle, TextObject};
        let style = CharStyle { size: 12.0, font_family: "No Such Family".into(), ..Default::default() };
        let t = TextObject::point(craft_geom::Point::new(2.0, 14.0), "Hamburg", style);
        children.push(Arc::new(Node::new(NodeId(6), NodeKind::Text(Box::new(t)))));
    }
    if bytes.starts_with(b"plugin") {
        let mut square = Node::path(
            NodeId(7),
            shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        square.appearance.effects =
            vec![vectorcraft_doc::Effect { id: format!("plugin.{PLACED_PLUGIN}"), params: serde_json::json!({}), visible: true }];
        children.push(Arc::new(square));
    }
    if let Some(family) = bytes.strip_prefix(b"type ") {
        use vectorcraft_doc::text::{CharStyle, TextObject};
        let family = String::from_utf8_lossy(family.split(|&b| b == b'\n').next().unwrap_or_default()).into_owned();
        let style = CharStyle { size: 16.0, font_family: family, ..Default::default() };
        let t = TextObject::point(craft_geom::Point::new(2.0, 16.0), "Hamburg", style);
        children.push(Arc::new(Node::new(NodeId(8), NodeKind::Text(Box::new(t)))));
    }
    if bytes.starts_with(b"tall") {
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        children.push(Arc::new(Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 40.0)), black)));
    }
    if bytes.starts_with(b"nib") {
        let mut lib = vectorcraft_brush::library(&d);
        let brush = lib.iter_mut().find(|b| b.name == "3 pt. Round")?;
        let vectorcraft_brush::BrushKind::Calligraphic(nib) = &mut brush.kind else { return None };
        nib.size = 20.0;
        vectorcraft_brush::store(&mut d, &lib);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut()?.brush = Some("3 pt. Round".into());
        let mut line = Arc::new(Node::path(NodeId(11), shapes::line((0.0, 9.0).into(), (0.0, 11.0).into()), look));
        if bytes.starts_with(b"nib-symbol") {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: line });
            line = Arc::new(Node::new(NodeId(12), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY }));
        }
        children.push(line);
    }
    if bytes.starts_with(b"loop") {
        d.images.insert(p.key.clone(), ImageBlob::new("application/json", bytes.to_vec()));
        let me = PlacedDocument { xf: Affine::translate((10.0, 5.0)) * Affine::scale(0.5), ..p.clone() };
        children.push(Arc::new(Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(me)))));
    }
    if let Some(count) = std::str::from_utf8(bytes).ok().and_then(|s| s.strip_prefix("wide ")).and_then(|s| s.parse::<usize>().ok()) {
        let key = format!("{}-leaf", p.key);
        d.images.insert(key.clone(), ImageBlob::new("application/json", b"pict".to_vec()));
        for i in 0..count {
            children.push(Arc::new(placed_node(100 + i as u64, &key, 40.0, 20.0, Affine::IDENTITY)));
        }
    }
    if bytes.starts_with(b"fan") {
        d.images.insert(p.key.clone(), ImageBlob::new("application/json", bytes.to_vec()));
        for i in 0..4u64 {
            let me = PlacedDocument { xf: Affine::translate((5.0 * i as f64, 5.0)) * Affine::scale(0.5), ..p.clone() };
            children.push(Arc::new(Node::new(NodeId(20 + i), NodeKind::PlacedDocument(Box::new(me)))));
        }
    }
    if bytes.starts_with(b"shadowed") || bytes.starts_with(b"loop shadowed") {
        // A layer with a drop shadow of its own.
        let mut layer = Node::group(NodeId(19), children);
        let params = serde_json::json!({"x": 14, "y": 10, "blur": 1, "opacity": 100});
        layer.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
        children = vec![Arc::new(layer)];
    }
    if bytes.ends_with(b"clipped") {
        let mut c = Node::path(NodeId(10), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        if let NodeKind::Path { clipping, .. } = &mut c.kind {
            *clipping = true;
        }
        children.insert(0, Arc::new(c));
        return Some((d, Node::new(NodeId(0), NodeKind::Group { children, clip: true }), Rect::new(0.0, 0.0, 40.0, 20.0)));
    }
    Some((d, Node::new(NodeId(0), NodeKind::Group { children, clip: false }), Rect::new(0.0, 0.0, 40.0, 20.0)))
}

/// A round calligraphic brush named "Nib" that is `size` points wide.
fn nib(size: f64) -> vectorcraft_brush::Brush {
    let nib = vectorcraft_brush::Calligraphic { size, ..Default::default() };
    vectorcraft_brush::Brush { name: "Nib".into(), kind: vectorcraft_brush::BrushKind::Calligraphic(nib) }
}

/// A black horizontal line with a 1 pt stroke that uses the brush "Nib".
fn nib_line(id: NodeId, x0: f64, x1: f64, y: f64) -> Node {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Nib".into());
    Node::path(id, shapes::line((x0, y).into(), (x1, y).into()), look)
}

/// The live-effect plug-in that files read by [`blue_page`] whose bytes start with `plugin` use.
const PLACED_PLUGIN: &str = "test.render.placed-art";

/// A 100×100 document showing one placed file (`bytes` under `key`) in the box (10, 10)–(90, 50).
pub(crate) fn doc_with(key: &str, bytes: &[u8]) -> Document {
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut d = Document::new(100.0, 100.0);
    d.images.insert(key.into(), ImageBlob::new("application/json", bytes.to_vec()));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, placed_node(50, key, 40.0, 20.0, Affine::translate((10.0, 10.0)) * Affine::scale(2.0))).unwrap();
    d
}

/// Object `id` showing file `key` in a `width`×`height` box placed by `xf`.
fn placed_node(id: u64, key: &str, width: f64, height: f64, xf: Affine) -> Node {
    let p = PlacedDocument {
        link: LinkInfo::new("/art/card.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width,
        height,
        xf,
        placement: Default::default(),
    };
    Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p)))
}

/// Held shut, [`gated_blue_page`] makes the background worker wait before reading a file, so a
/// frame drawn meanwhile shows the placeholders whatever the scheduler does (#5152: a fast worker
/// could finish between scheduling a bitmap and the frame looking it up again).
static GATE_SHUT: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
/// Signaled when the gate opens.
static GATE_OPENED: std::sync::Condvar = std::sync::Condvar::new();
/// The thread drawing while the gate is shut: it never waits.
static GATE_HOLDER: std::sync::Mutex<Option<std::thread::ThreadId>> = std::sync::Mutex::new(None);

/// The bytes of a file whose loads are counted ([`placed_document::loads`]).
const ONE_READ: &[u8] = b"counted reads";
/// The bytes of a file whose loads are counted and that cannot be read.
const UNREADABLE: &[u8] = b"counted failures";
/// The end of the bytes of the files whose art casts a shadow past the page. Their loads are counted too.
const SHADOWED: &[u8] = b"shadowed";

/// [`blue_page`] once the gate opens, except on the thread that shut it. Every test here
/// registers it: the first registration stays, so all of them must agree (open, it is
/// `blue_page`).
fn gated_blue_page(p: &PlacedDocument, bytes: &std::sync::Arc<Vec<u8>>) -> Option<(Document, Node, Rect)> {
    let bytes = bytes.as_slice();
    if p.key.starts_with("later-outer-") {
        LATER_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((p.key.clone(), std::thread::current().id()));
        LOADER_STARTED.notify_all();
    }
    if bytes == ONE_READ || bytes == UNREADABLE || bytes.ends_with(SHADOWED) {
        placed_document::arrived(&p.key, true);
    }
    wait_for_gate();
    if bytes == UNREADABLE {
        return None;
    }
    if bytes.starts_with(super::widenedcull::FAR_BRUSH) {
        return Some(super::widenedcull::far_brushed_file());
    }
    blue_page(p, bytes)
}

/// Wait until the gate is open, except on the thread that shut it.
fn wait_for_gate() {
    let here = std::thread::current().id();
    let holder = *GATE_HOLDER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if holder != Some(here) {
        let mut shut = GATE_SHUT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while *shut {
            shut = GATE_OPENED.wait(shut).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

/// The gate shut by [`shut_gate`]; dropping it opens the gate, also when the test fails while it
/// is shut.
struct Gate;

impl Drop for Gate {
    fn drop(&mut self) {
        *GATE_SHUT.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        GATE_OPENED.notify_all();
    }
}

/// Shut the gate for the calling thread's frames, until the [`Gate`] is dropped.
fn shut_gate() -> Gate {
    *GATE_HOLDER.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::thread::current().id());
    *GATE_SHUT.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
    Gate
}

/// Held by the tests that draw placed documents from bitmaps, which share the bitmaps, their
/// generation and the jobs being made: one test's bitmaps don't push out another's, and
/// [`settle`] waits for its own. Tests that load a color profile, which also makes the bitmaps
/// again, run in a process of their own ([`super::in_own_process`]).
pub(crate) fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn doc(key: &str) -> Document {
    doc_with(key, format!("{{\"doc\": \"{key}\"}}").as_bytes())
}

fn render(d: &Document, progressive: bool) -> Rendered {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: progressive, ..Default::default() };
    Renderer::new().render(d, 100, 100, Affine::IDENTITY, &opts)
}

/// Wait for background bitmaps and file reads.
fn settle() {
    placed_document::wait_idle();
    assert!(!placed_document::busy(), "placed-file work is still pending");
}

/// A draft ([`RenderOptions::three_d_draft`]) draws a placed document's rendered 3D at Low quality,
/// not from the progressive bitmap made at the effect's own quality.
#[test]
fn a_draft_draws_a_placed_documents_3d_at_low_quality() {
    let _serial = serial();
    let opts = |progressive: bool, three_d_draft: bool| RenderOptions {
        background: Some([255, 255, 255, 255]),
        progressive_placed: progressive,
        three_d_draft,
        ..Default::default()
    };
    let low = Renderer::new().render(&doc_with("draft-3d-low", b"extrude-low"), 100, 100, Affine::IDENTITY, &opts(false, false)).pixels;
    let high_doc = doc_with("draft-3d-high", b"extrude-high");
    let high = Renderer::new().render(&high_doc, 100, 100, Affine::IDENTITY, &opts(false, false)).pixels;
    assert!(low != high, "Low and High draw differently");
    let mut r = Renderer::new();
    r.render(&high_doc, 100, 100, Affine::IDENTITY, &opts(true, false));
    settle();
    assert!(r.render(&high_doc, 100, 100, Affine::IDENTITY, &opts(true, false)).pixels != low, "the bitmap does not draw Low");
    assert!(r.render(&high_doc, 100, 100, Affine::IDENTITY, &opts(true, true)).pixels == low, "a draft draws Low");
}

/// A draft of a document opened with only a placed document's preview draws its rendered 3D at
/// Low quality in the frame whose bitmap job first reads the file, not from that bitmap.
#[test]
fn a_draft_draws_low_quality_when_its_bitmap_first_reads_the_file() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let low = Renderer::new().render(&doc_with("draft-3d-cold-low", b"extrude-low"), 100, 100, Affine::IDENTITY, &draft_opts(false, false)).pixels;
    let d = preview_only_doc("draft-3d-cold");
    placed_document::make_here_for("draft-3d-cold");
    let drawn = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &draft_opts(true, true)).pixels;
    assert_eq!(placed_document::scheduled("draft-3d-cold"), 1, "the frame asks for the bitmap");
    assert!(drawn == low, "the draft draws Low");
}

/// Every frame that shows the bitmap of a placed document counts the contour gradient that was drawn
/// in it at a lower resolution.
#[test]
fn a_placed_documents_bitmap_counts_its_contour_drawn_at_a_lower_resolution() {
    let _serial = serial();
    let opts = RenderOptions { progressive_placed: true, ..Default::default() };
    let reduced = |key: &str| {
        let d = doc_with(key, b"contour");
        placed_document::make_here_for(key);
        let frame = || {
            let mut r = Renderer::new();
            r.render(&d, 100, 100, Affine::IDENTITY, &opts);
            r.stats.contour_reduced > 0
        };
        let first = with_contour_work_limit(1 << 10, frame);
        assert!(first, "{key}: sampling the gradient takes too much work");
        assert!(frame(), "{key}: the kept bitmap");
        assert_eq!(placed_document::scheduled(key), 1, "{key}: the bitmap is made once");
    };
    reduced("contour-reduced");
    placed_document::make_here_for("contour-whole");
    let mut r = Renderer::new();
    r.render(&doc_with("contour-whole", b"contour"), 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(r.stats.contour_reduced, 0, "a gradient at the bitmap's resolution");
}

/// The bitmap of a placed document whose pattern tile holds a contour gradient drawn at a lower
/// resolution counts it as often as the art drawn exactly does, whether or not the tile was kept
/// from before.
#[test]
fn a_placed_documents_bitmap_counts_the_contour_in_a_pattern_tile_as_exact_art_does() {
    let _serial = serial();
    let keys = ["contour-tile-first", "contour-tile-again"];
    let counted = |key: &str, progressive_placed: bool| {
        let mut r = Renderer::new();
        r.render(&doc_with(key, b"contour-tile"), 100, 100, Affine::IDENTITY, &RenderOptions { progressive_placed, ..Default::default() });
        (r.stats.contour_reduced, r.stats.contour_fallbacks)
    };
    // The first bitmap is made before anything else on this thread draws the tile.
    let (bitmaps, exact) = with_contour_work_limit(1 << 10, || {
        let bitmaps = keys.map(|key| {
            placed_document::make_here_for(key);
            let drawn = crate::pattern::tiles_drawn();
            (counted(key, true), crate::pattern::tiles_drawn() > drawn)
        });
        (bitmaps, counted(keys[0], false))
    });
    assert!(exact.0 > 0, "sampling the gradient takes too much work");
    assert_eq!(bitmaps, [(exact, true), (exact, false)], "the bitmap that draws the tile, and one that uses the kept tile");
    assert_eq!(keys.map(placed_document::scheduled), [1, 1], "each frame shows a bitmap");
}

/// A draft of a placed document known to change in drafts, whose file is no longer kept read,
/// shows the preview while a worker reads the file again, and then draws it at Low quality.
#[test]
fn a_draft_reads_a_file_no_longer_kept_again() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let low = Renderer::new().render(&doc_with("draft-3d-evicted-low", b"extrude-low"), 100, 100, Affine::IDENTITY, &draft_opts(false, false)).pixels;
    let d = preview_only_doc("draft-3d-evicted");
    placed_document::mark_draft_sensitive("draft-3d-evicted");
    let from = placed_document::generation();
    let mut r = Renderer::new();
    let gate = shut_gate();
    let first = r.render(&d, 100, 100, Affine::IDENTITY, &draft_opts(true, true)).pixels;
    assert!(first != low, "the frame does not read the file itself");
    assert!(placed_document::busy(), "a worker reads it");
    drop(gate);
    settle();
    let made = placed_document::made_between(from, placed_document::generation()).expect("the files named since");
    assert!(made.contains("draft-3d-evicted"), "the file is named for redraw: {made:?}");
    let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &draft_opts(true, true)).pixels;
    assert!(drawn == low, "the draft draws Low");
}

/// A draft whose file cannot be read again has a worker try it once, draws the preview in the later
/// frames of the same draft without reading the file, and tries again in the next draft.
#[test]
fn a_draft_tries_a_file_it_cannot_read_once() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let d = preview_only_doc("draft-3d-missing");
    placed_document::mark_draft_sensitive("draft-3d-missing");
    let reads = || MISSING_READS.load(std::sync::atomic::Ordering::SeqCst);
    let before = reads();
    let draft = |r: &mut Renderer| {
        let pixels = r.render(&d, 100, 100, Affine::IDENTITY, &draft_opts(true, true)).pixels;
        settle();
        pixels
    };
    let mut r = Renderer::new();
    let first = draft(&mut r);
    assert_eq!(reads(), before + 1, "the first draft frame has the file tried");
    let second = draft(&mut r);
    assert_eq!(reads(), before + 1, "a later frame of the draft does not read it again");
    assert!(first == second, "both frames draw the preview");
    Renderer::new().render(&preview_only_doc("draft-3d-other"), 100, 100, Affine::IDENTITY, &draft_opts(false, false));
    draft(&mut r);
    assert_eq!(reads(), before + 1, "a frame of another document does not end this draft");
    draft(&mut Renderer::new());
    assert_eq!(reads(), before + 1, "another renderer drawing the same draft does not read it again");
    Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &draft_opts(false, false));
    draft(&mut r);
    assert_eq!(reads(), before + 2, "the next draft tries the file again, after another renderer drew the end");
    // This draft ends before a frame of it finds that the file could not be read.
    Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &draft_opts(false, false));
    draft(&mut r);
    assert_eq!(reads(), before + 3, "the draft after it tries the file again");
}

/// How many times the draft tests tried to read `draft-3d-missing` again.
static MISSING_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The tracked placed files and the threads that read or parse them.
static LATER_READS: std::sync::Mutex<Vec<(String, std::thread::ThreadId)>> = std::sync::Mutex::new(Vec::new());
static LOADER_STARTED: std::sync::Condvar = std::sync::Condvar::new();
/// Whether the files whose names start with `later-back-` can be read ([`read_draft_files_again`]).
static LATER_BACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Wait for the worker to enter the loader while the gate is shut.
fn wait_for_loader(key: &str) {
    let reads = LATER_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    drop(LOADER_STARTED.wait_while(reads, |reads| !reads.iter().any(|(read, _)| read == key)).unwrap());
}

/// The threads that read or parse file `key`.
fn later_reads(key: &str) -> Vec<std::thread::ThreadId> {
    let reads = LATER_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    reads.iter().filter(|(read, _)| read == key).map(|(_, thread)| *thread).collect()
}

/// The files the draft tests read again; `draft-3d-missing` cannot be read. Also those whose key
/// starts with `later-`, also when a file placed in another shows them, once the gate is open: each
/// reads as its key, those starting with `later-missing` cannot be read, the first read of `later-restored` fails, those
/// starting with `later-back-` can be read while [`LATER_BACK`] is set, and `later-holds-back`
/// places one of them. `read-drawn-files-links` is read again only at `/art/moved.vectorcraft`.
fn read_draft_files_again(p: &PlacedDocument) -> Option<Vec<u8>> {
    if p.key == "read-drawn-files-links" {
        return (p.link.path == "/art/moved.vectorcraft").then(|| b"nib".to_vec());
    }
    let name = p.key.rsplit('/').next().unwrap_or(&p.key);
    if name.starts_with("later-") {
        LATER_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((name.to_string(), std::thread::current().id()));
        wait_for_gate();
        let missing = name.starts_with("later-missing")
            || (name == "later-restored" && later_reads(name).len() == 1)
            || (name.starts_with("later-back-") && !LATER_BACK.load(std::sync::atomic::Ordering::SeqCst));
        let bytes = match name {
            "later-holds-back" => "places later-back-deep",
            "later-holds-export" => "places later-back-export",
            _ => name,
        };
        return (!missing).then(|| bytes.as_bytes().to_vec());
    }
    if p.key == "draft-3d-missing" {
        MISSING_READS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        return None;
    }
    matches!(p.key.as_str(), "draft-3d-cold" | "draft-3d-evicted").then(|| b"extrude-high".to_vec())
}

/// Options with a white background, progressive placed documents and a 3D draft as given.
fn draft_opts(progressive: bool, three_d_draft: bool) -> RenderOptions {
    RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: progressive, three_d_draft, ..Default::default() }
}

/// A document showing the placed document under `key` with only a white preview of its file.
fn preview_only_doc(key: &str) -> Document {
    let mut d = doc_with(key, b"extrude-high");
    d.images.insert(key.into(), white_preview());
    d
}

/// The image of a placed file of which only a white preview is stored.
pub(crate) fn white_preview() -> ImageBlob {
    white_preview_of(1, 1)
}

/// [`white_preview`] with `w`×`h` pixels.
fn white_preview_of(w: u32, h: u32) -> ImageBlob {
    let raw = vec![255; (w * h * 4) as usize];
    let white = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw)
        .expect("a white image");
    let png = craft_image_codecs::encode(&white, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).expect("a PNG");
    let mut blob = ImageBlob::new("image/png", png.to_vec());
    blob.proxy = Some(blob.bytes.clone());
    blob
}

/// Options for a canvas frame that draws placed files exactly (Overprint Preview), on white.
fn exact_canvas_opts() -> RenderOptions {
    RenderOptions { background: Some([255; 4]), progressive_placed: true, overprint_preview: true, ..Default::default() }
}

/// Parse the placed file without drawing its art.
fn parse_file(d: &Document, node: &Node) {
    let NodeKind::PlacedDocument(p) = &node.kind else { panic!("expected a placed document") };
    assert!(vectorcraft_doc::placed_document::read(p, &d.images[&p.key].bytes).is_some());
}

#[test]
fn overprint_preview_parses_an_outer_placed_file_on_a_worker() {
    let _serial = serial();
    let key = "later-outer-overprint";
    let d = doc(key);
    let opts = exact_canvas_opts();
    let mut r = Renderer::new();
    let from = placed_document::generation();
    let gate = shut_gate();
    let first = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(first.pixel(50, 30), [255; 4], "the art is still pending");
    assert!(placed_document::busy(), "the read is pending");
    wait_for_loader(key);
    let reads = later_reads(key);
    assert_eq!(reads.len(), 1, "the loader runs once");
    assert_ne!(reads[0], std::thread::current().id(), "the loader runs on a worker");
    drop(gate);
    settle();
    let made = placed_document::made_between(from, placed_document::generation()).expect("the files named since");
    assert!(made.contains(key), "the outer file is named for redraw");
    let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 30);
    let exact = RenderOptions { progressive_placed: false, ..opts };
    assert_ne!(drawn, [255; 4], "the parsed art shows");
    assert_eq!(drawn, Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &exact).pixel(50, 30));
}

/// A canvas frame that draws a placed file exactly shows the preview of a file placed in it and reads
/// nothing on its thread. A worker reads the nested file once, the files that show it are named for
/// the next frame, and that frame draws the nested file.
#[test]
fn a_canvas_frame_shows_the_preview_of_a_nested_file_until_a_worker_has_read_it() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let mut d = doc_with("nested-later-1", b"places later-shared");
    d.images.insert("nested-later-2".into(), ImageBlob::new("application/json", b"places later-shared".to_vec()));
    let l = d.layers[0].id;
    let below = placed_node(51, "nested-later-2", 40.0, 20.0, Affine::translate((10.0, 60.0)));
    parse_file(&d, d.node(NodeId(50)).unwrap());
    parse_file(&d, &below);
    d.insert(Some(l), 0, below).unwrap();
    let (opts, from) = (exact_canvas_opts(), placed_document::generation());
    let mut r = Renderer::new();
    let gate = shut_gate();
    let first = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!((first.pixel(50, 30), first.pixel(30, 70)), ([255; 4], [255; 4]), "the previews");
    assert!(placed_document::busy(), "the nested file is being read");
    drop(gate);
    settle();
    let reads = later_reads("later-shared");
    assert_eq!(reads.len(), 1, "one read for both placements");
    assert_ne!(reads[0], std::thread::current().id(), "read by a worker");
    let made = placed_document::made_between(from, placed_document::generation()).expect("the files named since");
    assert!(made.contains("nested-later-1") && made.contains("nested-later-2"), "both files that show it: {made:?}");
    let second = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_ne!(second.pixel(50, 30), [255; 4], "the nested file's art");
    assert_eq!(second.pixel(50, 30), second.pixel(30, 70), "in both placements");
    assert_eq!(later_reads("later-shared").len(), 1, "no other read");
}

/// An export reads a file placed in a placed file at once and draws it.
#[test]
fn an_export_reads_a_nested_file_at_once() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let d = doc_with("nested-later-export", b"places later-export");
    assert_eq!(render(&d, false).pixel(50, 30), [0, 0, 255, 255], "the nested file's art");
    assert_eq!(later_reads("later-export"), [std::thread::current().id()]);
}

/// A failed nested read is not retried by canvas frames during the pause.
#[test]
fn a_nested_file_that_cannot_be_read_is_tried_once() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let d = doc_with("nested-later-missing", b"places later-missing");
    parse_file(&d, d.node(NodeId(50)).unwrap());
    let mut r = Renderer::new();
    for frame in 0..3 {
        let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &exact_canvas_opts());
        assert_eq!(drawn.pixel(50, 30), [255; 4], "the preview in frame {frame}");
        settle();
    }
    let reads = later_reads("later-missing");
    assert_eq!(reads.len(), 1);
    assert_ne!(reads[0], std::thread::current().id(), "tried by a worker");
}

/// A 100×100 document whose rectangle is filled with a pattern of the placed file `key` (`bytes`),
/// which is read already.
fn tiled_placed(key: &str, bytes: &str) -> Document {
    let d = tiled_blob(key, ImageBlob::new("application/json", bytes.as_bytes().to_vec()), false);
    parse_file(&d, &placed_node(50, key, 40.0, 20.0, Affine::IDENTITY));
    d
}

/// A 100×100 document whose rectangle is filled with a pattern of the placed file `key`, stored as
/// `blob`, with an effect on it when `moved`.
fn tiled_blob(key: &str, blob: ImageBlob, moved: bool) -> Document {
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut d = Document::new(100.0, 100.0);
    d.images.insert(key.into(), blob);
    let art = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::IDENTITY);
    let art = if moved { reshaped(Arc::new(art), "effect") } else { art };
    let mut def = vectorcraft_doc::pattern::PatternDef::new("Cards", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 40.0, 20.0);
    d.patterns.push(def);
    let fill = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Cards"), Paint::None, 0.0);
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), fill);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// A canvas frame that draws a linked file exactly, in a pattern tile or in Overprint Preview, shows
/// the saved preview while a worker reads the file, and the next frame draws the file.
#[test]
fn a_linked_file_drawn_exactly_on_the_canvas_is_read_by_a_worker() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let normal = RenderOptions { overprint_preview: false, ..exact_canvas_opts() };
    // Another document that stores the whole file has it read already.
    let known = "later-linked-tile-known";
    parse_file(&doc_with(known, known.as_bytes()), &placed_node(50, known, 40.0, 20.0, Affine::IDENTITY));
    let known_moved = "later-linked-tile-known-moved";
    parse_file(&doc_with(known_moved, known_moved.as_bytes()), &placed_node(50, known_moved, 40.0, 20.0, Affine::IDENTITY));
    for (key, d, opts) in [
        ("later-linked-tile", tiled_blob("later-linked-tile", white_preview(), false), &normal),
        ("later-linked-tile-moved", tiled_blob("later-linked-tile-moved", white_preview(), true), &normal),
        (known, tiled_blob(known, white_preview(), false), &normal),
        (known_moved, tiled_blob(known_moved, white_preview(), true), &normal),
        ("later-linked-overprint", preview_only_doc("later-linked-overprint"), &exact_canvas_opts()),
    ] {
        let mut r = Renderer::new();
        let from = placed_document::generation();
        let gate = shut_gate();
        let first = r.render(&d, 100, 100, Affine::IDENTITY, opts);
        assert_eq!(first.pixel(60, 30), [255; 4], "{key}: the preview");
        assert!(placed_document::busy(), "{key}: a worker reads it");
        drop(gate);
        settle();
        let reads = later_reads(key);
        assert_eq!(reads.len(), 1, "{key}: read once");
        assert_ne!(reads[0], std::thread::current().id(), "{key}: read by a worker");
        let made = placed_document::made_between(from, placed_document::generation()).expect("the files named since");
        assert!(made.contains(key), "{key}: named for redraw: {made:?}");
        assert_ne!(r.render(&d, 100, 100, Affine::IDENTITY, opts).pixel(60, 30), [255; 4], "{key}: the file's art");
        assert_eq!(later_reads(key).len(), 1, "{key}: no other read");
    }
}

/// The caller of a render that is not for the canvas has the document's linked files read before rendering.
#[test]
fn a_render_that_is_not_for_the_canvas_does_not_read_a_linked_file() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let d = tiled_blob("later-linked-export", white_preview(), false);
    assert_eq!(render(&d, false).pixel(60, 30), [255; 4]);
    settle();
    assert!(later_reads("later-linked-export").is_empty());
}

/// Pattern tiles and effect rasters kept with the preview of a file that could not be read, linked in
/// the tile or nested in a placed file, are used during the pause and made again after it. That asks
/// for the file again, and then its art shows, also when it is placed in a file that an envelope
/// shows.
#[test]
fn kept_tiles_and_rasters_show_a_file_that_can_be_read_after_the_pause() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    // Another document that stores the whole file has it read already.
    let known = "later-back-known-moved";
    parse_file(&doc_with(known, known.as_bytes()), &placed_node(50, known, 40.0, 20.0, Affine::IDENTITY));
    for (d, inner) in [
        (tiled_placed("nested-back-tile", "places later-back-tile"), "later-back-tile"),
        (tiled_placed("nested-back-moved", "places-moved later-back-moved"), "later-back-moved"),
        (blurred_placed("nested-back-blur", b"places later-back-blur"), "later-back-blur"),
        (doc_with("nested-back-deep", b"places-bent later-holds-back"), "later-back-deep"),
        (tiled_blob("later-back-linked", white_preview(), false), "later-back-linked"),
        (tiled_blob(known, white_preview(), true), known),
    ] {
        can_read(false);
        let mut r = Renderer::new();
        let mut frame = || {
            let pixel = r.render(&d, 100, 100, Affine::IDENTITY, &exact_canvas_opts()).pixel(50, 30);
            settle();
            pixel
        };
        for _ in 0..4 {
            assert_eq!(frame(), [255; 4], "{inner}: the preview");
        }
        let (tried, tiles) = (later_reads(inner).len(), crate::pattern::tiles_drawn());
        assert_ne!(tried, 0, "{inner}: a worker tried it");
        can_read(true);
        assert_eq!(frame(), [255; 4], "{inner}: the preview during the pause");
        assert_eq!(later_reads(inner).len(), tried, "{inner}: not tried again during the pause");
        assert_eq!(crate::pattern::tiles_drawn(), tiles, "{inner}: the kept tile is used");
        placed_document::end_pauses();
        frame();
        assert!(later_reads(inner).len() > tried, "{inner}: tried again after the pause");
        assert_ne!(frame(), [255; 4], "{inner}: the file's art");
    }
}

#[test]
fn an_exact_render_reads_a_nested_file_during_the_canvas_pause() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    can_read(false);
    let inner = "later-back-exact";
    let d = tiled_placed("nested-back-exact", "places later-back-exact");
    let opts = exact_canvas_opts();
    let mut r = Renderer::new();
    let mut frame = || r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 30);
    assert_eq!(frame(), [255; 4], "the preview while the worker tries the file");
    settle();
    assert_eq!(frame(), [255; 4], "the preview during the pause");
    let reads = later_reads(inner);
    let here = std::thread::current().id();
    assert_eq!(reads.len(), 1);
    assert_ne!(reads[0], here, "a worker tried the file");
    let tiles = crate::pattern::tiles_drawn();
    can_read(true);
    assert_eq!(frame(), [255; 4], "the canvas still shows the preview");
    assert_eq!(crate::pattern::tiles_drawn(), tiles, "the canvas reuses the tile");

    let exact = RenderOptions { progressive_placed: false, ..opts };
    assert_ne!(r.render(&d, 100, 100, Affine::IDENTITY, &exact).pixel(50, 30), [255; 4], "the exact render shows the file's art");
    assert_eq!(later_reads(inner), [reads[0], here], "the exact render reads the file on this thread");
}

/// An export draws a pattern tile again that an earlier one drew without a file that an effect in it
/// shows.
#[test]
fn an_export_draws_a_tile_again_once_a_file_in_it_can_be_read() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    can_read(false);
    let d = tiled_placed("nested-tile-export", "places-moved later-back-tile-export");
    assert_eq!(render(&d, false).pixel(50, 30), [255; 4], "the preview");
    can_read(true);
    assert_ne!(render(&d, false).pixel(50, 30), [255; 4], "the file's art");
}

/// The renders of one export try a nested file that can't be read once, and share the pattern tile that
/// shows its preview. The next export does both again.
#[test]
fn the_renders_of_one_export_try_a_missing_nested_file_once() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    LATER_BACK.store(false, std::sync::atomic::Ordering::SeqCst);
    let inner = "later-back-one-export";
    let d = tiled_placed("nested-one-export", "places-moved later-back-one-export");
    for export in 1..=2 {
        let _output = vectorcraft_doc::placed_document::OutputReads::begin();
        let before = crate::pattern::tiles_drawn();
        assert_eq!(render(&d, false).pixel(50, 30), [255; 4], "export {export}: the preview");
        let drawn = crate::pattern::tiles_drawn();
        assert!(drawn > before, "export {export}: its first render draws the tile");
        for _ in 0..2 {
            assert_eq!(render(&d, false).pixel(50, 30), [255; 4], "export {export}: the preview again");
        }
        assert_eq!(crate::pattern::tiles_drawn(), drawn, "export {export}: its other renders use that tile");
        assert_eq!(later_reads(inner).len(), export, "export {export}: one try");
    }
}

/// When the pause after a failed read of a nested file ends, the generation changes for the file of the
/// document that shows it, so that a canvas at rest draws it again. That is so for art drawn in the
/// frame, for an effect, for a pattern tile and for a bitmap.
#[test]
fn a_canvas_at_rest_is_told_when_the_pause_of_a_file_it_shows_ends() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    LATER_BACK.store(false, std::sync::atomic::Ordering::SeqCst);
    for (key, d, bitmap) in [
        ("waits-drawn", doc_with("waits-drawn", b"places later-back-waits-drawn"), false),
        ("waits-moved", doc_with("waits-moved", b"places-moved later-back-waits-moved"), false),
        ("waits-tile", tiled_placed("waits-tile", "places later-back-waits-tile"), false),
        ("waits-bitmap", doc_with("waits-bitmap", b"places-bent later-back-waits-bitmap"), true),
    ] {
        // The pauses of the files of earlier tests.
        placed_document::end_pauses();
        placed_document::end_due_pauses();
        assert_eq!(placed_document::next_pause_end(), None, "{key}");
        for _ in 0..3 {
            if bitmap {
                render(&d, true);
            } else {
                Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &exact_canvas_opts());
            }
            settle();
        }
        let left = placed_document::next_pause_end().expect("a pause");
        assert!(left <= std::time::Duration::from_secs(60), "{key}: {left:?}");

        let from = placed_document::generation();
        let told = || placed_document::made_between(from, placed_document::generation()).expect("what was made");
        placed_document::end_due_pauses();
        assert!(told().is_empty(), "{key}: during the pause");
        placed_document::end_pauses();
        placed_document::end_due_pauses();
        assert!(told().contains(key), "{key}: after the pause");
        assert_eq!(placed_document::next_pause_end(), None, "{key}: told once");
    }
}

/// A bitmap that shows a file whose read is paused is made again after a pause, also when no pause that
/// began before is left, as when the bitmap stays because its own file can't be parsed.
#[test]
fn a_bitmap_with_a_paused_file_waits_for_a_pause_of_its_own_when_none_is_left() {
    let _serial = serial();
    placed_document::end_pauses();
    placed_document::end_due_pauses();
    assert_eq!(placed_document::next_pause_end(), None);

    placed_document::wait_with_bitmap("waits-kept-bitmap");
    assert!(placed_document::next_pause_end().is_some(), "a pause begins");
    let from = placed_document::generation();
    placed_document::end_pauses();
    placed_document::end_due_pauses();
    let told = placed_document::made_between(from, placed_document::generation()).expect("what was made");
    assert!(told.contains("waits-kept-bitmap"), "the canvas is told to redraw");
    assert_eq!(placed_document::next_pause_end(), None, "told once");
}

/// A bitmap keeps showing the preview during a failed read's pause and shows the file's art
/// after a successful retry at the same zoom.
#[test]
fn a_bitmap_retries_its_own_file_and_an_ordinary_nested_file_after_the_pause() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let own = "later-back-waits-own-bitmap";
    for (key, file, d) in [
        ("waits-ordinary-bitmap", "later-back-waits-ordinary-bitmap", doc_with("waits-ordinary-bitmap", b"places later-back-waits-ordinary-bitmap")),
        (own, own, preview_only_doc(own)),
    ] {
        let can_read = |on| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
        let frame = || {
            let pixel = render(&d, true).pixel(50, 30);
            settle();
            pixel
        };
        let end_pause = || {
            let from = placed_document::generation();
            placed_document::end_pauses();
            placed_document::end_due_pauses();
            let told = placed_document::made_between(from, placed_document::generation()).expect("what was made");
            assert!(told.contains(key), "{key}: the canvas is told to redraw");
            assert_eq!(placed_document::next_pause_end(), None, "{key}: told once");
        };
        placed_document::end_pauses();
        placed_document::end_due_pauses();
        can_read(false);
        frame();
        assert_eq!(frame(), [255; 4], "{key}: the preview");
        assert_eq!(later_reads(file).len(), 1, "{key}: one read");
        assert_eq!(placed_document::scheduled(key), 1, "{key}: one bitmap");
        assert!(placed_document::next_pause_end().is_some(), "{key}: a pause");

        end_pause();
        assert_eq!(frame(), [255; 4], "{key}: the preview stays during the retry");
        assert_eq!(later_reads(file).len(), 2, "{key}: one retry while still missing");
        assert!(placed_document::next_pause_end().is_some(), "{key}: a new pause");
        can_read(true);
        assert_eq!(frame(), [255; 4], "{key}: the preview stays during the new pause");
        assert_eq!(later_reads(file).len(), 2, "{key}: no read during the pause");
        assert_eq!(placed_document::scheduled(key), 2, "{key}: no new bitmap during the pause");

        end_pause();
        frame();
        assert_ne!(frame(), [255; 4], "{key}: the file's art");
        assert_eq!(later_reads(file).len(), 3, "{key}: one retry after the new pause");
        assert_eq!(placed_document::scheduled(key), 3, "{key}: one new bitmap");
    }
}

/// Canvas frames that read files at once, as in the browser, share a pattern tile that shows the
/// preview of a file that can't be read. An export draws the tile for itself.
#[test]
fn canvas_frames_that_read_at_once_keep_a_tile_with_an_unread_file() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    LATER_BACK.store(false, std::sync::atomic::Ordering::SeqCst);
    let d = tiled_placed("nested-tile-at-once", "places-moved later-back-tile-at-once");
    let frame = || {
        let _reads = placed_document::CanvasReads::frame(true, false);
        render(&d, false).pixel(50, 30)
    };
    let before = crate::pattern::tiles_drawn();
    assert_eq!(frame(), [255; 4], "the preview");
    let drawn = crate::pattern::tiles_drawn();
    assert!(drawn > before, "the first frame draws the tile");
    assert_eq!(frame(), [255; 4], "the preview again");
    assert_eq!(crate::pattern::tiles_drawn(), drawn, "the next frame uses the tile that was kept");
    assert_eq!(render(&d, false).pixel(50, 30), [255; 4], "the preview in an export");
    assert!(crate::pattern::tiles_drawn() > drawn, "the export draws the tile again");
}

#[test]
fn kept_halftone_dots_show_a_nested_file_that_can_be_read_after_the_pause() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    can_read(false);
    let inner = "later-back-dots";
    let mut d = tiled_placed("nested-back-dots", "places later-back-dots");
    let filled = d.layers[0].children().and_then(|c| c.first()).expect("the rectangle").id;
    d.node_mut(filled).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
        id: vectorcraft_effects::addons::halftone::HALFTONE.into(),
        params: serde_json::json!({"frequency": 18, "fromArt": true}),
        visible: true,
    });
    let opts = exact_canvas_opts();
    let mut r = Renderer::new();
    let mut frame = || {
        let picture = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        settle();
        picture.pixels
    };
    frame();
    let before = frame();
    let tried = later_reads(inner).len();
    assert_ne!(tried, 0, "a worker tried the file");
    can_read(true);
    assert!(frame() == before, "the dots still show the preview during the pause");
    assert_eq!(later_reads(inner).len(), tried, "the file is not tried again during the pause");

    placed_document::end_pauses();
    frame();
    assert!(later_reads(inner).len() > tried, "a worker tries the file again after the pause");
    let after = frame();
    assert!(after != before, "the dots show the nested file's art");
    let exact = RenderOptions { progressive_placed: false, ..opts };
    assert!(after == Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &exact).pixels, "the dots match an exact render");
}

/// Pattern tiles and effect rasters made with the preview of a nested file are made again once the
/// file has been read.
#[test]
fn a_pattern_tile_and_an_effect_show_a_nested_file_once_it_is_read() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    for blurred in [false, true] {
        let (key, inner) = if blurred { ("nested-later-blur", "later-blur") } else { ("nested-later-tile", "later-tile") };
        let mut d = tiled_placed(key, &format!("places {inner}"));
        if blurred {
            let filled = d.layers[0].children().and_then(|c| c.first()).expect("the rectangle").id;
            d.node_mut(filled).unwrap().appearance.effects =
                vec![vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true }];
        }
        let opts = exact_canvas_opts();
        let mut r = Renderer::new();
        let gate = shut_gate();
        assert_eq!(r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 50), [255; 4], "{inner}: the preview");
        drop(gate);
        settle();
        let reads = later_reads(inner);
        assert_eq!(reads.len(), 1, "{inner}");
        assert_ne!(reads[0], std::thread::current().id(), "{inner}: read by a worker");
        let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert_ne!(drawn.pixel(50, 50), [255; 4], "{inner}: the nested file's art");
        assert!(drawn.pixels == Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels, "{inner}: as a new renderer draws it");
    }
}

/// In Separations Preview, a canvas frame reads no nested file for its inks: the plate of an ink that
/// only a nested file has shows it once a worker has read the file.
#[test]
fn the_ink_of_a_nested_file_shows_on_its_plate_once_a_worker_has_read_it() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut outer = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    outer.layers.clear();
    outer.images.insert("later-ink".into(), white_preview());
    let inner = placed_node(2, "later-ink", 40.0, 20.0, Affine::IDENTITY);
    let d = cmyk_host("nested-later-ink", (outer, inner, Rect::new(0.0, 0.0, 40.0, 20.0)));
    let _reads = d.use_prepared_placed_reads();
    let proof = proof::ProofSetup { separations: Some(vec!["Later Ink".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), smooth_images: false, ..exact_canvas_opts() };
    let mut r = Renderer::new();
    let gate = shut_gate();
    assert_eq!(r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(30, 30), [255; 4], "nothing on the plate yet");
    drop(gate);
    settle();
    let reads = later_reads("later-ink");
    assert_eq!(reads.len(), 1);
    assert_ne!(reads[0], std::thread::current().id(), "read by a worker");
    let [red, green, blue, _] = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(30, 30);
    assert!(red < 20 && green < 20 && blue < 20, "solid ink on its plate: {red}, {green}, {blue}");
}

/// A complete list of plates that looked in a file placed in another is out of date once such a file
/// cannot be read again.
#[test]
fn a_list_of_plates_is_out_of_date_once_a_nested_file_cannot_be_read() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let d = doc_with("nested-later-plates", b"places later-plates");
    let plates = proof::placed_plates(&d, proof::PlacedFiles::Every);
    assert_eq!(later_reads("later-plates").len(), 1, "the nested file is read");
    assert!(plates.complete && plates.is_current());

    LATER_BACK.store(false, std::sync::atomic::Ordering::SeqCst);
    let gone = placed_node(51, "later-back-plates", 40.0, 20.0, Affine::IDENTITY);
    let NodeKind::PlacedDocument(gone) = &gone.kind else { panic!("expected a placed document") };
    assert!(vectorcraft_doc::placed_document::full_bytes(gone, &white_preview()).is_none());
    assert!(!plates.is_current());
}

#[test]
fn a_placed_document_draws_exactly_with_its_own_art() {
    let d = doc("exact-1");
    let r = render(&d, false);
    assert_eq!(&r.pixel(50, 30)[..3], &[0, 0, 255], "blue inside the box");
    assert_eq!(&r.pixel(95, 95)[..3], &[255, 255, 255], "nothing outside");
}

#[test]
fn separations_preview_uses_the_placed_documents_separated_art() {
    let linked = doc_with("separations-black-plate", b"black-plate");
    // A document prepared for output holds the art of its placed files itself.
    let mut prepared = linked.with_placed_art().into_owned();
    prepared.change_placed_art(prepared.used_placed_art(), |_, _| {});
    assert_eq!(prepared.replaced_placed_art().len(), 1);
    for (d, how) in [(linked, "linked"), (prepared, "prepared")] {
        let mut renderer = Renderer::new();
        let cyan = proof::ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
        let mut opts = RenderOptions { background: Some([255; 4]), proof: Some(cyan), color_single_plate: true, ..Default::default() };
        assert_eq!(renderer.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 30), [255; 4], "{how}");
        opts.proof.as_mut().unwrap().separations = Some(vec!["Black".into()]);
        let [r, g, b, _] = renderer.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 30);
        assert!(r < 100 && g < 100 && b < 100, "{how}: the art marks the Black plate: {r}, {g}, {b}");
    }
}

/// Art given in place of that of a file placed in another placed file is drawn and measured there.
#[test]
fn replaced_art_of_a_nested_file_draws_in_the_file_around_it() {
    let _serial = serial();
    let d = doc_with("nested-replaced", b"nested-extent");
    let mut prepared = d.with_placed_art().into_owned();
    let nested = format!("{}nested-replaced/inner-extent", vectorcraft_doc::placed_document::RESOURCE_PREFIX);
    assert!(prepared.prepared_placement(&nested));
    // The nested file's own art reaches 40 pt down, and this 45 pt: 100 pt down the document.
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 45.0)), red);
    let before = prepared.clone();
    prepared.set_placed_art(&nested, Arc::new(Node::group(NodeId(0), vec![Arc::new(square)])));

    let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let mut renderer = Renderer::new();
    let drawn = renderer.render(&prepared, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(drawn.pixel(80, 80), [255, 0, 0, 255], "the art given");
    assert_eq!(renderer.changed(&before, &prepared, &opts), Changed::Everything);
    assert_eq!(renderer.changed(&prepared, &prepared.clone(), &opts), Changed::Nothing);
    let top = &prepared.layers[0].children().unwrap()[0];
    let symbols = prepared.symbol_boxes();
    for budget in [0, 3] {
        let bounds = crate::fx::effect_cull_bounds_with_budget(&symbols, top, budget).unwrap();
        assert!(bounds.y1 > 99.0, "budget {budget}: {bounds:?}");
    }
}

/// The four process plates.
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// A swatch `name` of `color`, a spot ink or a process color.
fn ink_swatch(name: &str, color: Color, spot: bool) -> vectorcraft_color::Swatch {
    vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot }
}

/// What a file with the spot ink `ink`, a red, reads as: a 40×20 CMYK page filled with the ink.
fn spot_page(ink: &str) -> (Document, Node, Rect) {
    let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    let mut d = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    d.layers.clear();
    d.swatches.push(ink_swatch(ink, red, true));
    let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
    let fill = Paint::Solid { color: red, swatch: Some(ink.into()), tint: 1.0 };
    let page = Node::path(NodeId(1), shapes::rectangle(frame), Appearance::basic(fill, Paint::None, 0.0));
    (d, Node::group(NodeId(0), vec![Arc::new(page)]), frame)
}

/// `d` keeps `read` as the file `key`, which `node` shows.
fn keep_file(d: &mut Document, key: &str, node: &Node, read: (Document, Node, Rect)) {
    let NodeKind::PlacedDocument(p) = &node.kind else { panic!("a placed file") };
    let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
    d.keep_placed_read(p, blob.bytes.clone(), read);
    d.images.insert(key.into(), blob);
}

/// A 100×100 CMYK document showing the file `key`, read as `read`, in the box (10, 10)–(90, 50).
fn cmyk_host(key: &str, read: (Document, Node, Rect)) -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, vectorcraft_doc::ColorMode::Cmyk);
    let node = placed_node(50, key, 40.0, 20.0, Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
    keep_file(&mut d, key, &node, read);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, node).unwrap();
    d
}

/// The red, green and blue in the left half of [`cmyk_host`]'s box with only `plates` visible.
fn on_plates(renderer: &mut Renderer, d: &Document, plates: &[&str]) -> [u8; 3] {
    let _reads = d.use_prepared_placed_reads();
    let proof = proof::ProofSetup { separations: Some(plates.iter().map(|p| p.to_string()).collect()), ..Default::default() };
    let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), overprint_preview: true, smooth_images: false, ..Default::default() };
    let [r, g, b, _] = renderer.render(d, 100, 100, Affine::IDENTITY, &opts).pixel(30, 30);
    [r, g, b]
}

/// The names of the plates of `d`, its placed files' included.
fn plate_names(d: &Document) -> Vec<String> {
    proof::placed_plates(d, proof::PlacedFiles::Read).plates.into_iter().map(|p| p.name).collect()
}

/// A spot ink that only a placed file has gets a plate of its own and marks no process plate.
#[test]
fn a_spot_ink_only_a_placed_file_has_shows_on_its_own_plate() {
    let _serial = serial();
    let d = cmyk_host("own-spot-ink", spot_page("Placed Ink"));
    assert_eq!(plate_names(&d), ["Cyan", "Magenta", "Yellow", "Black", "Placed Ink"]);
    let mut renderer = Renderer::new();
    for plate in PROCESS {
        assert_eq!(on_plates(&mut renderer, &d, &[plate]), [255; 3], "{plate}");
    }
    assert_eq!(on_plates(&mut renderer, &d, &PROCESS), [255; 3], "the four process plates together");
    let [r, g, b] = on_plates(&mut renderer, &d, &["Placed Ink"]);
    assert!(r < 20 && g < 20 && b < 20, "solid ink on its own plate: {r}, {g}, {b}");
    let [r, g, b] = on_plates(&mut renderer, &d, &["Cyan", "Magenta", "Yellow", "Black", "Placed Ink"]);
    assert!(r > 150 && g < 100 && b < 100, "the red ink with every plate visible: {r}, {g}, {b}");
}

/// Duotone with Skip Spot Colors preserves a placed file's spot ink on the faces built from its art.
#[test]
fn duotone_preserves_a_placed_files_spot_color_in_a_solid() {
    let _serial = serial();
    let fills = |key: &str, skip_spot| {
        let (file, mut art, frame) = spot_page("Placed Ink");
        if let Some(skip_spot) = skip_spot {
            let page = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
            page.appearance
                .effects
                .push(effects::new_effect(effects::addons::duotone::DUOTONE, &serde_json::json!({"skipSpot": skip_spot})).unwrap());
        }
        let mut doc = Document::new_with_mode(100.0, 100.0, vectorcraft_doc::ColorMode::Cmyk);
        let mut placed = placed_node(50, key, 40.0, 20.0, Affine::IDENTITY);
        let NodeKind::PlacedDocument(p) = &placed.kind else { panic!("a placed file") };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        vectorcraft_doc::placed_document::prime(p, blob.bytes.clone(), (file, art, frame));
        doc.images.insert(key.into(), blob);
        placed.appearance.effects.push(effects::new_effect(effects::EXTRUDE, &serde_json::json!({"depth": 10})).unwrap());
        let solid = effects::solid_art_in(Some(&doc), &placed).unwrap();
        let mut colors = Vec::new();
        solid.walk(&mut |node| {
            if let Some(Paint::Solid { color, .. }) = node.appearance.fill().map(|fill| &fill.paint) {
                colors.push(*color);
            }
        });
        colors
    };
    let plain = fills("solid-spot-plain", None);
    assert!(!plain.is_empty());
    assert_eq!(fills("solid-spot-skip", Some(true)), plain);
    assert_ne!(fills("solid-spot-map", Some(false)), plain);
}

/// Invert Colors on a placed document gives its exported Rendered solid the image of the file in the inverse colors.
#[test]
fn invert_colors_recolors_the_exported_rendered_solid_of_a_placed_file() {
    let _serial = serial();
    let images = |key: &str, color, invert| {
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let page = Node::path(NodeId(1), shapes::rectangle(frame), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let art = Node::group(NodeId(0), vec![Arc::new(page)]);
        let mut d = Document::new(100.0, 100.0);
        let mut placed = placed_node(50, key, 40.0, 20.0, Affine::IDENTITY);
        // The 3D effect takes the art from the read kept for the file, as an export does.
        let NodeKind::PlacedDocument(p) = &placed.kind else { panic!("a placed file") };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        vectorcraft_doc::placed_document::prime(p, blob.bytes.clone(), (Document::new(40.0, 20.0), art, frame));
        d.images.insert(key.into(), blob);
        let params = serde_json::json!({"depth": 10, "render": {"mode": "rendered", "quality": "low"}});
        placed.appearance.effects.push(effects::new_effect(effects::EXTRUDE, &params).unwrap());
        if invert {
            placed.appearance.effects.push(effects::new_effect(effects::addons::color::INVERT, &serde_json::json!({})).unwrap());
        }
        d.insert(Some(d.layers[0].id), 0, placed).unwrap();
        let baked = effects::bake_document(&d).unwrap();
        let mut images = vec![];
        baked.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                let blob = im.pixels.as_deref().unwrap_or_else(|| &baked.images[&im.key]);
                images.push(blob.bytes.clone());
            }
        });
        images
    };
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let inverse = images("rendered-placed-yellow", Color::rgb(1.0, 1.0, 0.0), false);
    assert_eq!(inverse.len(), 1);
    assert_ne!(images("rendered-placed-blue", blue, false), inverse);
    assert_eq!(images("rendered-placed-inverted", blue, true), inverse);
}

/// The ink of a file placed in a placed file has a plate too.
#[test]
fn a_spot_ink_of_a_file_placed_in_a_placed_file_shows_on_its_own_plate() {
    let _serial = serial();
    let mut outer = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    outer.layers.clear();
    let inner = placed_node(2, "own-spot-inner", 40.0, 20.0, Affine::IDENTITY);
    keep_file(&mut outer, "own-spot-inner", &inner, spot_page("Inner Ink"));
    let d = cmyk_host("own-spot-outer", (outer, Node::group(NodeId(3), vec![Arc::new(inner)]), Rect::new(0.0, 0.0, 40.0, 20.0)));
    assert_eq!(plate_names(&d), ["Cyan", "Magenta", "Yellow", "Black", "Inner Ink"]);
    let mut renderer = Renderer::new();
    assert_eq!(on_plates(&mut renderer, &d, &PROCESS), [255; 3], "nothing on the process plates");
    let [r, g, b] = on_plates(&mut renderer, &d, &["Inner Ink"]);
    assert!(r < 20 && g < 20 && b < 20, "solid ink on its own plate: {r}, {g}, {b}");
}

/// An ink that the document and a placed file both name is one ink. The document's spot swatch of
/// that name gives it its color; with a process swatch of that name the art separates the color it
/// holds. A picture of the file kept for one document is not shown in another that defines the ink
/// otherwise.
#[test]
fn a_placed_files_ink_follows_the_documents_swatch_of_its_name() {
    let _serial = serial();
    let without = cmyk_host("own-spot-shared", spot_page("Shared Ink"));
    let mut spot = without.clone();
    spot.swatches.push(ink_swatch("Shared Ink", Color::cmyk(1.0, 0.0, 0.0, 0.0), true));
    let mut process = without.clone();
    process.swatches.push(ink_swatch("Shared Ink", Color::cmyk(1.0, 0.0, 0.0, 0.0), false));
    assert_eq!(plate_names(&spot), ["Cyan", "Magenta", "Yellow", "Black", "Shared Ink"], "one plate for both");
    assert_eq!(plate_names(&process), PROCESS, "the document's process swatch has no plate");

    let mut renderer = Renderer::new();
    let all = ["Cyan", "Magenta", "Yellow", "Black", "Shared Ink"];
    for pass in 0..2 {
        assert_eq!(on_plates(&mut renderer, &without, &["Magenta"]), [255; 3], "pass {pass}: the file's own spot ink");
        let [r, g, b] = on_plates(&mut renderer, &process, &["Magenta"]);
        assert!(r < 20 && g < 20 && b < 20, "pass {pass}: the red the art holds prints magenta: {r}, {g}, {b}");
        assert_eq!(on_plates(&mut renderer, &process, &["Cyan"]), [255; 3], "pass {pass}: the art holds no cyan");
        let [r, _, b] = on_plates(&mut renderer, &spot, &all);
        assert!(r < 100 && b > 150, "pass {pass}: the document's cyan ink: {r}, {b}");
        let [r, _, b] = on_plates(&mut renderer, &without, &all);
        assert!(r > 150 && b < 100, "pass {pass}: the file's red ink: {r}, {b}");
    }
}

/// One renderer shows the ink of the read that each document keeps, also when two documents share
/// their art, swatches and image and only the kept read of the file differs.
#[test]
fn a_placed_files_ink_follows_the_read_that_the_document_keeps() {
    let _serial = serial();
    let first = cmyk_host("own-spot-kept", spot_page("First Ink"));
    let mut second = first.clone();
    let mut placed = None;
    first.visit_placed(|_, p| placed = Some(p.clone()));
    second.keep_placed_read(&placed.expect("the placed file"), first.images["own-spot-kept"].bytes.clone(), spot_page("Second Ink"));
    let mut renderer = Renderer::new();
    for pass in 0..2 {
        for (d, ink) in [(&first, "First Ink"), (&second, "Second Ink")] {
            let [r, g, b] = on_plates(&mut renderer, d, &[ink]);
            assert!(r < 20 && g < 20 && b < 20, "pass {pass}: solid {ink} on its own plate: {r}, {g}, {b}");
        }
    }
}

/// A file on a regular layer defines the shared ink for listing and sampling plates.
/// A file on a template layer, or on one with Print turned off, still contributes a swatch when it
/// alone defines the name. Print leaves out template layers in groups too, but prints a layer in a
/// group whose Print is off.
#[test]
fn a_file_on_a_layer_that_does_not_print_does_not_define_an_ink_that_prints() {
    let _serial = serial();
    let mut doc = cmyk_host("sample-plate-regular-ink", spot_page("Template Ink"));
    let process = ink_swatch("Template Ink", Color::cmyk(0.0, 1.0, 0.0, 0.0), false);
    let mut read = spot_page("Template Ink");
    *read.0.swatch_mut("Template Ink").unwrap() = process.clone();
    let key = "sample-plate-template-ink";
    let placed = placed_node(51, key, 40.0, 20.0, Affine::translate((10.0, 70.0)));
    keep_file(&mut doc, key, &placed, read);

    let layer = |is_template: bool| {
        let mut layer = Node::layer(NodeId(52), "Left Out", vectorcraft_doc::LayerColor::Preset(1));
        if let NodeKind::Layer { template, printable, children, .. } = &mut layer.kind {
            (*template, *printable) = (is_template, is_template);
            children.push(Arc::new(placed.clone()));
        }
        layer
    };
    let in_group = |is_template: bool| Node::group(NodeId(53), vec![Arc::new(layer(is_template))]);
    let above = |child: Node| {
        let mut doc = doc.clone();
        let parent = doc.layers[0].id;
        doc.insert(Some(parent), 1, child).unwrap();
        doc
    };

    let printed = above(in_group(false));
    assert_eq!(printed.placed_swatches(proof::PlacedFiles::Drawn).swatches, std::slice::from_ref(&process), "the layer in the group prints");
    assert_eq!(plate_names(&printed), ["Cyan", "Magenta", "Yellow", "Black"]);

    for (case, child) in [("template", layer(true)), ("template in a group", in_group(true)), ("Print off", layer(false))] {
        let mut doc = above(child);
        let found = doc.placed_swatches(proof::PlacedFiles::Drawn);
        assert_eq!(found.swatches, [ink_swatch("Template Ink", Color::cmyk(0.0, 1.0, 1.0, 0.0), true)], "{case}");
        assert_eq!(plate_names(&doc), ["Cyan", "Magenta", "Yellow", "Black", "Template Ink"], "{case}");

        let _reads = doc.use_prepared_placed_reads();
        let mut renderer = Renderer::new();
        let setup = proof::ProofSetup::default();
        let at = craft_geom::Point::new(30.0, 30.0);
        assert!(proof::sample_plate(&mut renderer, &doc, &setup, "Template Ink", at).unwrap() > 90.0);
        assert!(proof::sample_plate(&mut renderer, &doc, &setup, "Magenta", at).unwrap() < 1.0);

        doc.remove(NodeId(50)).unwrap();
        assert_eq!(doc.placed_swatches(proof::PlacedFiles::Drawn).swatches, std::slice::from_ref(&process));
    }
}

/// A file on a template layer in a symbol defines a shared ink exactly when print keeps that layer: it leaves
/// out one whose art the symbol's own appearance reads.
#[test]
fn a_file_on_a_template_layer_in_a_symbol_defines_an_ink_as_in_print() {
    let _serial = serial();
    let mut host = cmyk_host("symbol-layer-ink", spot_page("Symbol Ink"));
    let process = ink_swatch("Symbol Ink", Color::cmyk(0.0, 1.0, 0.0, 0.0), false);
    let mut read = spot_page("Symbol Ink");
    *read.0.swatch_mut("Symbol Ink").unwrap() = process.clone();
    let key = "symbol-template-ink";
    let placed = placed_node(51, key, 40.0, 20.0, Affine::IDENTITY);
    keep_file(&mut host, key, &placed, read);
    let mut sublayer = Node::layer(NodeId(52), "Notes", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { template, children, .. } = &mut sublayer.kind {
        *template = true;
        children.push(Arc::new(placed));
    }
    let spot = ink_swatch("Symbol Ink", Color::cmyk(0.0, 1.0, 1.0, 0.0), true);
    for (filled, ink) in [(true, &spot), (false, &process)] {
        let mut art = Node::layer(NodeId(53), "Art", vectorcraft_doc::LayerColor::Preset(0));
        if filled {
            art.appearance.set_fill(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        }
        art.children_mut().unwrap().push(Arc::new(sublayer.clone()));
        let mut doc = host.clone();
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
        assert_eq!(doc.placed_swatches(proof::PlacedFiles::Drawn).swatches, std::slice::from_ref(ink), "filled: {filled}");

        let _reads = doc.use_prepared_placed_reads();
        let selected = doc.without_template_sublayers();
        assert_eq!(selected.with_placed_art().swatch("Symbol Ink"), Some(ink), "print, filled: {filled}");
    }
}

/// Overprinting white in a placed file knocks out what is below the file while Discard White Overprint is
/// on in the document that shows it, and leaves it while the setting is off there, whatever the file's own
/// setting. So does the white in a file placed in the placed one. A renderer that drew it one way draws it
/// the other way after a change.
#[test]
fn a_placed_files_white_overprint_follows_the_document_that_shows_it() {
    let _serial = serial();
    let mut renderer = Renderer::new();
    for (in_file, nested) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut read = spot_page("Unused Ink");
        read.0.setup.discard_white_overprint = in_file;
        let mut look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), Paint::None, 0.0);
        look.fill_mut().unwrap().overprint = true;
        let page = Node::path(NodeId(1), shapes::rectangle(read.2), look);
        read.1 = Node::group(NodeId(0), vec![Arc::new(page)]);
        if nested {
            let mut outer = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
            outer.layers.clear();
            outer.setup.discard_white_overprint = in_file;
            let key = format!("white-overprint-inner-{in_file}");
            let inner = placed_node(2, &key, 40.0, 20.0, Affine::IDENTITY);
            keep_file(&mut outer, &key, &inner, read);
            read = (outer, Node::group(NodeId(3), vec![Arc::new(inner)]), Rect::new(0.0, 0.0, 40.0, 20.0));
        }
        let mut d = cmyk_host(&format!("white-overprint-{in_file}-{nested}"), read);
        let cyan = Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0);
        let below = Node::path(NodeId(60), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), cyan);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, below).unwrap();
        let preview = RenderOptions { background: Some([255; 4]), overprint_preview: true, smooth_images: false, ..Default::default() };
        for discards in [true, false, true] {
            d.setup.discard_white_overprint = discards;
            let shown = {
                let _reads = d.use_prepared_placed_reads();
                renderer.render(&d, 100, 100, Affine::IDENTITY, &preview).pixel(30, 30)
            };
            assert_eq!(shown[0] > 250, discards, "Overprint Preview, file {in_file}, nested {nested}, document {discards}: {shown:?}");
            let plate = on_plates(&mut renderer, &d, &["Cyan"]);
            assert_eq!(plate[0] > 250, discards, "the Cyan plate, file {in_file}, nested {nested}, document {discards}: {plate:?}");
        }
    }
}

/// The picture kept for a blurred group with a placed file in it is made again when Discard White
/// Overprint of the document changes.
#[test]
fn a_blurred_group_with_a_placed_white_overprint_follows_discard_white_overprint() {
    let _serial = serial();
    let mut read = spot_page("Unused Ink");
    let mut look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), Paint::None, 0.0);
    look.fill_mut().unwrap().overprint = true;
    let page = Node::path(NodeId(1), shapes::rectangle(read.2), look);
    read.1 = Node::group(NodeId(0), vec![Arc::new(page)]);
    let mut d = Document::new_with_mode(100.0, 100.0, vectorcraft_doc::ColorMode::Cmyk);
    let key = "white-overprint-blurred";
    let placed = placed_node(50, key, 40.0, 20.0, Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
    keep_file(&mut d, key, &placed, read);
    let cyan = Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0);
    let below = Node::path(NodeId(60), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), cyan);
    let mut group = Node::group(NodeId(61), vec![Arc::new(below), Arc::new(placed)]);
    let blur = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true };
    group.appearance.effects = vec![blur];
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let mut renderer = Renderer::new();
    let preview = RenderOptions { background: Some([255; 4]), overprint_preview: true, smooth_images: false, ..Default::default() };
    for discards in [true, false, true] {
        d.setup.discard_white_overprint = discards;
        let _reads = d.use_prepared_placed_reads();
        let shown = renderer.render(&d, 100, 100, Affine::IDENTITY, &preview).pixel(30, 30);
        assert_eq!(shown[0] > 250, discards, "document {discards}: {shown:?}");
    }
}

/// Removing the placed file that defines an ink draws the whole preview again, since the other file
/// that uses the ink takes its color from its own swatch now; removing the other one does not.
#[test]
fn removing_the_placed_file_that_defines_an_ink_redraws_everything() {
    let _serial = serial();
    let mut both = cmyk_host("own-spot-first", spot_page("Common Ink"));
    let mut read = spot_page("Common Ink");
    read.0.swatch_mut("Common Ink").unwrap().paint = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let last = placed_node(51, "own-spot-last", 40.0, 20.0, Affine::translate((10.0, 70.0)));
    keep_file(&mut both, "own-spot-last", &last, read);
    let layer = both.layers[0].id;
    both.insert(Some(layer), 1, last).unwrap();
    let found = both.placed_swatches(proof::PlacedFiles::Read);
    assert_eq!(found.swatches, [ink_swatch("Common Ink", Color::cmyk(1.0, 0.0, 0.0, 0.0), true)], "the file placed last defines the ink");

    let proof = proof::ProofSetup { separations: Some(vec!["Common Ink".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), overprint_preview: true, ..Default::default() };
    let without = |id: u64| {
        let mut d = both.clone();
        d.remove(NodeId(id)).unwrap();
        Renderer::new().changed(&both, &d, &opts)
    };
    assert_eq!(without(51), Changed::Everything);
    let other = without(50);
    assert!(matches!(other, Changed::Area(_)), "the ink stays the same: {other:?}");
}

#[test]
fn removing_an_unread_placed_file_changes_placed_inks_without_swatches() {
    let _serial = serial();
    let first = "unread-placed-inks-first";
    let second = "unread-placed-inks-second";
    let one = preview_only_doc(first);
    let mut both = one.clone();
    both.images.insert(second.into(), one.images[first].clone());
    let layer = both.layers[0].id;
    both.insert(Some(layer), 1, placed_node(51, second, 40.0, 20.0, Affine::translate((10.0, 70.0)))).unwrap();

    for (doc, count) in [(&both, 2), (&one, 1)] {
        let found = doc.placed_swatches(proof::PlacedFiles::Held);
        assert_eq!(found.unread.len(), count);
        assert!(found.swatches.is_empty());
    }

    let proof = proof::ProofSetup { separations: Some(vec![]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), ..Default::default() };
    assert!(proof::placed_inks_changed(&both, &one, &opts, &mut None));
    assert!(!proof::placed_inks_changed(&both, &both, &opts, &mut None));
}

/// In Separations Preview, the canvas looks through the document once for the inks of its placed files
/// after each edit: the comparison with the version before the edit and the next frame share the answer.
#[test]
fn an_edit_in_separations_preview_scans_for_placed_inks_once() {
    let _serial = serial();
    let first = cmyk_host("ink-scans", spot_page("Scanned Ink"));
    let _reads = first.use_prepared_placed_reads();
    assert!(first.placed_swatches(proof::PlacedFiles::Held).complete);
    let faded = |opacity: f32| {
        let mut d = first.clone();
        d.node_mut(NodeId(50)).unwrap().opacity = opacity;
        d
    };
    let proof = proof::ProofSetup { separations: Some(vec!["Scanned Ink".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), smooth_images: false, ..exact_canvas_opts() };
    let mut r = Renderer::new();
    let start = proof::PLACED_INK_SCANS.get();
    r.render(&first, 100, 100, Affine::IDENTITY, &opts);
    let versions = [first.clone(), faded(0.5), faded(0.25)];
    let mut reds = Vec::new();
    for pair in versions.windows(2) {
        let changed = r.changed(&pair[0], &pair[1], &opts);
        assert!(matches!(changed, Changed::Area(_)), "{changed:?}");
        reds.push(r.render(&pair[1], 100, 100, Affine::IDENTITY, &opts).pixel(30, 30)[0]);
    }
    assert_eq!(proof::PLACED_INK_SCANS.get() - start, 3, "one for the first frame and one for each edit");
    assert!(reds[0] > 20 && reds[1] > reds[0] + 20, "the ink of the file fades on its plate: {reds:?}");

    // A version with another placed file still counts as a change of inks.
    let mut more = versions[2].clone();
    let last = placed_node(51, "ink-scans-more", 40.0, 20.0, Affine::translate((10.0, 70.0)));
    keep_file(&mut more, "ink-scans-more", &last, spot_page("Another Ink"));
    let layer = more.layers[0].id;
    more.insert(Some(layer), 1, last).unwrap();
    let mut kept = None;
    assert!(proof::placed_inks_changed(&versions[2], &more, &opts, &mut kept));
    assert!(proof::placed_inks_changed(&more, &versions[2], &opts, &mut kept));
    assert!(!proof::placed_inks_changed(&versions[2], &versions[1], &opts, &mut kept));
}

/// The spot plate of an image in a placed file marks no process plate, also when an effect on the
/// placed file draws the image. With a process swatch of its name in the document it prints that
/// swatch's color on the process plates.
#[test]
fn an_images_spot_plate_in_a_placed_file_shows_on_its_own_plate() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let _serial = serial();
    let red = [0.0, 1.0, 1.0, 0.0];
    // Two pixels: the ink solid on the left, nothing on the right.
    let s = Separated::new(2, 1, vec![InkPlate { name: "Image Ink".into(), cmyk: red, data: vec![255, 0] }]).unwrap();
    let mut file = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    file.layers.clear();
    file.swatches.push(ink_swatch("Image Ink", Color::cmyk(0.0, 1.0, 1.0, 0.0), true));
    file.images.insert("own-spot-pixels".into(), ImageBlob::separated_tiff(&s, None, &[]).unwrap());
    let im = vectorcraft_doc::ImageObject {
        key: "own-spot-pixels".into(),
        width: 2,
        height: 1,
        xf: Affine::scale(20.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let art = Node::group(NodeId(0), vec![Arc::new(Node::new(NodeId(1), NodeKind::Image(Box::new(im))))]);
    let plain = cmyk_host("own-spot-image", (file, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
    let mut moved = plain.clone();
    let params = serde_json::json!({"moveV": 1});
    moved.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    for (what, d) in [("plain", &plain), ("with an effect", &moved)] {
        let mut renderer = Renderer::new();
        assert_eq!(on_plates(&mut renderer, d, &PROCESS), [255; 3], "{what}: nothing on the process plates");
        let [r, g, b] = on_plates(&mut renderer, d, &["Image Ink"]);
        assert!(r < 20 && g < 20 && b < 20, "{what}: solid ink on its own plate: {r}, {g}, {b}");
        let mut process = d.clone();
        process.swatches.push(ink_swatch("Image Ink", Color::cmyk(1.0, 0.0, 0.0, 0.0), false));
        let [r, g, b] = on_plates(&mut renderer, &process, &["Cyan"]);
        assert!(r < 20 && g < 20 && b < 20, "{what}: the document's cyan: {r}, {g}, {b}");
        assert_eq!(on_plates(&mut renderer, &process, &["Magenta"]), [255; 3], "{what}: not the red the image gives");
    }
}

/// Separations Preview keeps the inputs read while drawing a placed file's 3D art and clears
/// their document addresses.
#[test]
fn separations_preview_clears_placed_document_input_addresses() {
    let key = "separations-placed-input-addresses";
    let d = doc_with(key, b"extrude-low placed input addresses");
    let proof = proof::ProofSetup { separations: Some(vec!["Cyan".into(), "Magenta".into()]), ..Default::default() };
    let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), progressive_placed: false, ..Default::default() };
    let mut renderer = Renderer::new();
    let drawn = renderer.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(renderer.placed_proof_art.contains_key(key), "the placed file is read and prepared for exact drawing");
    assert!(drawn.pixels.as_chunks::<4>().0.iter().any(|pixel| *pixel != [255; 4]), "the placed file's art draws");

    // Only the placed file's Extrude reads document inputs.
    let mut inputs = renderer.doc_inputs.iter().flatten().peekable();
    assert!(inputs.peek().is_some(), "the placed file's inputs are kept");
    assert!(inputs.all(|((_, address), _)| *address == 0), "the placed file's input addresses are cleared");
}

/// Separations Preview separates the 3D art of a placed document that the art of a colorized brush
/// shows.
#[test]
fn separations_preview_separates_the_3d_art_of_a_placed_document_in_brush_art() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};

    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let key = "separations-brush-extrude";
    let mut d = Document::new(100.0, 100.0);
    let paint = Paint::solid(Color::cmyk(0.0, 0.9, 0.8, 0.0));
    d.swatches.push(vectorcraft_color::Swatch { name: "Red Ink".into(), paint, global: true, spot: true });
    d.images.insert(key.into(), ImageBlob::new("application/json", b"extrude-low separations brush".to_vec()));
    let art = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::translate((-20.0, -10.0)));
    let kind = BrushKind::Scatter(Scatter { art, colorization: Colorization::Tints, ..Default::default() });
    vectorcraft_brush::store(&mut d, &[Brush { name: "Cards".into(), kind }]);
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Cards".into());
    let n = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), appearance);
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let inked = |plates: &[&str]| {
        let separations = Some(plates.iter().map(|p| p.to_string()).collect());
        let proof = proof::ProofSetup { separations, ..Default::default() };
        let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), progressive_placed: false, ..Default::default() };
        let img = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        (0..100 * 100).filter(|i| img.pixel(i % 100, i / 100)[0] < 250).count()
    };
    assert!(inked(&["Cyan", "Magenta"]) > 100, "the file's art is drawn");
    assert_eq!(inked(&["Red Ink"]), 0, "the unused ink is blank");
}

/// Two vector placements of one document filter its effect at their own device pixel phases.
#[test]
fn placed_vector_art_filters_kept_rasters_at_each_placements_pixel_phase() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let key = "torn-vector-placements";
    let mut d = Document::new(400.0, 300.0);
    d.images.insert(key.into(), ImageBlob::new("application/json", b"torn vector placements".to_vec()));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, placed_node(50, key, 400.0, 300.0, Affine::IDENTITY)).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, progressive_placed: false, ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let first = r.render(&d, 1280, 800, view, &opts);
    assert!(first.pixels.as_chunks::<4>().0.iter().any(|pixel| *pixel != first.pixel(0, 0)), "the view shows the torn edge");
    assert_eq!(r.pixel_fx.len(), 1);
    let image = r.pixel_fx.values().next().unwrap().image.clone();
    assert!(
        image.width() > 1280 && image.height() > 800 && f64::from(image.width()) < 200.0 * 64.0,
        "the placed object keeps a lower-resolution whole-object raster"
    );
    let shifted = Affine::translate((0.5 / 64.0, 0.0));
    d.insert(Some(layer), 1, placed_node(51, key, 400.0, 300.0, shifted)).unwrap();
    let pixels = r.render(&d, 1280, 800, view, &opts).pixels;
    assert!(
        !r.pixel_fx.values().any(|e| Arc::ptr_eq(&image, &e.image)),
        "the second placement filters at its own phase instead of resampling the first placement's raster"
    );
    assert!(pixels == Renderer::new().render(&d, 1280, 800, view, &opts).pixels, "the placements match a fresh renderer");
}

#[test]
fn outline_mode_draws_a_placed_document_as_its_box_crossed_unless_the_setup_shows_images() {
    let outline = |d: &Document| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
        Renderer::new().render(d, 100, 100, Affine::IDENTITY, &opts)
    };
    let inked = |r: &Rendered, x: u32, y: u32| r.pixel(x, y)[0] < 200;
    // The box is (10, 10)–(90, 50): (20, 15) is on its diagonal from the top left. The file places
    // itself again in the box (30, 20)–(70, 40), whose top edge passes (50, 20) and whose diagonal
    // from the top left passes (35, 22).
    let mut d = doc_with("outline-cross-1", b"loop");
    let r = outline(&d);
    assert!(inked(&r, 20, 15), "the box is crossed from corner to corner");
    assert!(!inked(&r, 50, 20), "none of the file's art is drawn");
    // The file's own setup has Show Images in Outline Mode off; this document's setting applies
    // to the art inside it.
    d.setup.outline_images = true;
    let r = outline(&d);
    assert!(!inked(&r, 20, 15), "with Show Images in Outline Mode it is not crossed");
    assert!(inked(&r, 50, 20), "and its art is drawn in outline");
    assert!(!inked(&r, 35, 22), "nor is the file it places");
    // A drop shadow does not change what Outline mode shows.
    let mut d = doc_with("outline-cross-2", b"loop");
    let params = serde_json::json!({"x": 4, "y": 4, "blur": 1, "opacity": 100});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
    let r = outline(&d);
    assert!(inked(&r, 20, 15), "a placed document with a drop shadow is crossed");
    assert!(!inked(&r, 50, 20), "and none of the file's art is drawn");
    // The same in a clip group, whose members Outline mode draws one by one.
    let placed = d.remove(NodeId(50)).unwrap();
    let mut clip = Node::path(NodeId(71), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let group = Node::new(NodeId(70), NodeKind::Group { children: vec![Arc::new(clip), placed], clip: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let r = outline(&d);
    assert!(inked(&r, 20, 15), "a clipped placed document with a drop shadow is crossed");
    assert!(!inked(&r, 50, 20), "and none of its file's art is drawn");
    // A color adjustment changes no geometry either.
    let mut d = doc_with("outline-cross-3", b"loop");
    let params = serde_json::json!({"brightness": 50});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
        id: "adjust.brightnessContrast".into(),
        params,
        visible: true,
    });
    let r = outline(&d);
    assert!(inked(&r, 20, 15), "a placed document with a color adjustment is crossed");
    assert!(!inked(&r, 50, 20), "and none of its file's art is drawn");
    // Outline mode draws no effects, so a Transform effect that would move the box 40 points down
    // to (10, 50)–(90, 90) leaves it where it is: crossed at (10, 10)–(90, 50), with nothing on
    // the moved box's diagonal ((20, 55)) or bottom edge (y = 90).
    let mut d = doc_with("outline-cross-4", b"loop");
    assert!(inked(&outline(&d), 20, 15), "first drawn crossed");
    let params = serde_json::json!({"moveV": 40});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let r = outline(&d);
    assert!(inked(&r, 20, 15), "the box is drawn crossed where it is");
    assert!(!inked(&r, 50, 20), "without the file's art");
    assert!(!inked(&r, 20, 55) && !inked(&r, 50, 89) && !inked(&r, 50, 90), "and nothing is drawn where the effect moves it");
    // The same with a drop shadow before the Transform effect.
    let mut d = doc_with("outline-cross-5", b"loop");
    let shadow = serde_json::json!({"x": 4, "y": 4, "blur": 1, "opacity": 100});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: shadow,
        visible: true,
    });
    assert!(inked(&outline(&d), 20, 15), "first drawn crossed with a drop shadow");
    let params = serde_json::json!({"moveV": 40});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let r = outline(&d);
    assert!(inked(&r, 20, 15), "the box is drawn crossed where it is after a drop shadow");
    assert!(!inked(&r, 20, 55), "and not moved");
}

#[test]
fn outline_mode_leaves_a_placed_document_where_it_is_whatever_its_groups_effects() {
    let outline = |r: &mut Renderer, d: &Document| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
        r.render(d, 100, 100, Affine::IDENTITY, &opts)
    };
    let inked = |r: &Rendered, x: u32, y: u32| r.pixel(x, y)[0] < 200;
    // The box (10, 10)–(90, 50) in a group whose Transform effect would move it 40 points down, to
    // (10, 50)–(90, 90), whose diagonal from the top left passes (20, 55). Outline mode draws no
    // effects: the box is crossed where it is, its diagonal passing (20, 15). The file places
    // itself in its middle: the top edge of that box passes (50, 20).
    let mut d = doc_with("outline-group-1", b"loop");
    let placed = d.remove(NodeId(50)).unwrap();
    let mut group = Node::group(NodeId(80), vec![placed]);
    let params = serde_json::json!({"moveV": 40});
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    // Exporting the document as PDF, SVG or EPS reads the file.
    d.with_placed_art();
    let mut r = Renderer::new();
    let crossed = outline(&mut r, &d);
    assert!(inked(&crossed, 20, 15), "the box is crossed where it is");
    assert!(!inked(&crossed, 50, 20), "without the file's art");
    assert!(!inked(&crossed, 20, 55), "and nothing is drawn where the effect moves it");
    // With Show Images in Outline Mode the same renderer draws the file's art where it is, and
    // the crossed box again without it.
    d.setup.outline_images = true;
    let shown = outline(&mut r, &d);
    assert!(!inked(&shown, 20, 15), "with Show Images in Outline Mode the box is not crossed");
    assert!(inked(&shown, 50, 20), "and the file's art is drawn where it is");
    assert!(!inked(&shown, 50, 60), "not moved");
    assert!(shown.pixels == outline(&mut Renderer::new(), &d).pixels, "as a new renderer draws it");
    d.setup.outline_images = false;
    assert!(outline(&mut r, &d).pixels == crossed.pixels, "crossed again as at first");
}

#[test]
fn a_template_layer_in_outline_mode_draws_a_placed_documents_art_its_effects_reshape() {
    // A template layer stays in Preview in Outline mode: the file's blue art moved 40 points down
    // by a Transform effect fills (10, 50)–(90, 90), and is not crossed.
    let mut d = doc_with("outline-template-1", b"blue");
    let params = serde_json::json!({"moveV": 40});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    if let NodeKind::Layer { template, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
        *template = true;
    }
    // Exporting the document as PDF, SVG or EPS reads the file.
    d.with_placed_art();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
    let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    let [red, _, blue, _] = r.pixel(50, 80);
    assert!(blue > red, "the file's art fills the moved box: {:?}", r.pixel(50, 80));
    // The same with the Transform effect on the template layer itself.
    let effect = d.node_mut(NodeId(50)).unwrap().appearance.effects.pop().unwrap();
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(effect);
    let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    let [red, _, blue, _] = r.pixel(50, 80);
    assert!(blue > red, "the layer's effect moves the file's art: {:?}", r.pixel(50, 80));
}

#[test]
fn outline_mode_draws_the_crossed_box_where_it_is_after_a_preview_frame() {
    // A file that can't be read, in the box (10, 10)–(90, 50), which a Transform effect moves 40
    // points down in Preview, to (10, 50)–(90, 90). Outline mode draws no effects: the box is
    // crossed where it is. The view shows the document from y = 5 to y = 45, above the moved box;
    // the box's diagonal from the top left passes (20, 15), the pixel (20, 10).
    let mut d = doc_with("outline-cull-1", b"bad");
    let params = serde_json::json!({"moveV": 40});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let view = Affine::translate((0.0, -5.0));
    let preview = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let outline = RenderOptions { outline: true, ..preview.clone() };
    let mut r = Renderer::new();
    r.render(&d, 100, 40, view, &preview);
    let crossed = r.render(&d, 100, 40, view, &outline);
    assert!(crossed.pixel(20, 10)[0] < 200, "the box is drawn crossed where it is after a frame in Preview");
    assert!(crossed.pixels == Renderer::new().render(&d, 100, 40, view, &outline).pixels, "as a new renderer draws it");
    // In Preview, a layer whose Preview is off draws in outline: the same.
    if let NodeKind::Layer { preview, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
        *preview = false;
    }
    let r = Renderer::new().render(&d, 100, 40, view, &preview);
    assert!(r.pixel(20, 10)[0] < 200, "the box is drawn crossed where it is in a layer whose Preview is off");
    // And in a sublayer whose Preview is off, in a layer whose Preview is on.
    if let NodeKind::Layer { preview, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
        *preview = true;
    }
    let placed = d.remove(NodeId(50)).unwrap();
    let mut sub = Node::layer(NodeId(90), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, preview, .. } = &mut sub.kind {
        children.push(placed);
        *preview = false;
    }
    let l = d.layers[0].id;
    d.insert(Some(l), 0, sub).unwrap();
    let mut r = Renderer::new();
    r.render(&d, 100, 40, view, &outline);
    let r = r.render(&d, 100, 40, view, &preview);
    assert!(r.pixel(20, 10)[0] < 200, "the box is drawn crossed where it is in a sublayer whose Preview is off");
}

#[test]
fn a_group_is_measured_again_when_show_images_in_outline_mode_changes_for_a_sublayer_in_it() {
    // As above, in a sublayer whose Preview is off, held in a group. With Show Images in Outline
    // Mode the file that can't be read draws nothing; turned off, the sublayer draws the box
    // crossed where it is, and the same renderer measures the group again.
    let mut d = doc_with("outline-cull-2", b"bad");
    let params = serde_json::json!({"moveV": 40});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let placed = d.remove(NodeId(50)).unwrap();
    let mut sub = Node::layer(NodeId(90), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, preview, .. } = &mut sub.kind {
        children.push(placed);
        *preview = false;
    }
    let l = d.layers[0].id;
    d.insert(Some(l), 0, Node::group(NodeId(91), vec![Arc::new(sub)])).unwrap();
    let view = Affine::translate((0.0, -5.0));
    let preview = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    d.setup.outline_images = true;
    r.render(&d, 100, 40, view, &preview);
    d.setup.outline_images = false;
    let crossed = r.render(&d, 100, 40, view, &preview);
    assert!(crossed.pixel(20, 10)[0] < 200, "the box is drawn crossed where it is");
    assert!(crossed.pixels == Renderer::new().render(&d, 100, 40, view, &preview).pixels, "as a new renderer draws it");
}

#[test]
fn a_group_with_a_drop_shadow_measures_a_sublayer_in_it_in_the_sublayers_own_mode() {
    // As above, in a sublayer whose Preview is off, held in a group with a Drop Shadow effect: the
    // sublayer draws the box crossed where it is, and the group's cull bounds reach it.
    let mut d = doc_with("outline-cull-3", b"bad");
    let params = serde_json::json!({"moveV": 40});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let placed = d.remove(NodeId(50)).unwrap();
    let mut sub = Node::layer(NodeId(90), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, preview, .. } = &mut sub.kind {
        children.push(placed);
        *preview = false;
    }
    let shadow = serde_json::json!({"x": 0, "y": 0, "blur": 0, "opacity": 0});
    let mut g = Node::group(NodeId(91), vec![Arc::new(sub)]);
    g.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    let view = Affine::translate((0.0, -5.0));
    let preview = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let r = Renderer::new().render(&d, 100, 40, view, &preview);
    assert!(r.pixel(20, 10)[0] < 200, "the box is drawn crossed where it is in a group with a drop shadow");
}

#[test]
fn an_edit_in_outline_mode_redraws_the_box_where_it_is_not_where_its_effects_move_it() {
    // A file that can't be read, in the box (10, 10)–(90, 50). With a Transform effect that moves it
    // 40 points down in Preview, to (10, 50)–(90, 90), moving the object 20 points right redraws,
    // in Outline mode, the box before and after the move, both where Outline mode draws them.
    let mut old = doc_with("outline-changed-1", b"bad");
    let params = serde_json::json!({"moveV": 40});
    old.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let mut new = old.clone();
    new.node_mut(NodeId(50)).unwrap().transform(Affine::translate((20.0, 0.0)), false);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
    let mut r = Renderer::new();
    r.render(&old, 100, 100, Affine::IDENTITY, &opts);
    match r.changed(&old, &new, &opts) {
        crate::changed::Changed::Area(a) => {
            assert!(a.x0 <= 10.0 && a.y0 <= 10.0 && a.x1 >= 110.0 && a.y1 >= 50.0, "the area holds the box before and after the move: {a:?}");
            assert!(a.y1 < 89.0, "and not where the effect moves it: {a:?}");
        }
        other => panic!("an area, not {other:?}"),
    }
}

#[test]
fn outline_mode_shows_a_linked_image_in_a_placed_document_by_this_documents_setup() {
    // The file's red image is (10, 10)–(50, 50) here; (35, 30) is inside it, off its diagonals and
    // off the placed box's.
    let mut d = doc_with("outline-pict-1", b"pict");
    d.setup.outline_images = true;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
    let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    let [red, green, blue, _] = r.pixel(35, 30);
    assert!(red == green && green == blue && (50..=58).contains(&red), "the image's gray pixels, not crossed: {:?}", r.pixel(35, 30));
}

#[test]
fn an_enveloped_placed_document_shows_its_file_once_read() {
    let mut d = doc("enveloped-1");
    let placed = d.remove(NodeId(50)).unwrap();
    let NodeKind::PlacedDocument(p) = &placed.kind else { panic!("a placed document") };
    let p = (**p).clone();
    let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let envelope = NodeKind::Envelope {
        content: vec![placed],
        kind: Box::new(kind),
        fidelity: 50.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(Affine::IDENTITY),
    };
    let l = d.layers[0].id;
    d.insert(Some(l), 0, Node::new(NodeId(60), envelope)).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let before = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
    // Exporting the document as PDF, SVG or EPS reads the file.
    d.with_placed_art();
    assert!(vectorcraft_doc::placed_document::read_cached(&p).is_some(), "the file is read");
    let after = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
    assert!(after != before, "the file's art shows");
    assert!(after == Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels, "as a new renderer draws it");
}

#[test]
fn outline_mode_warps_an_enveloped_placed_documents_crossed_box() {
    let outline = |r: &mut Renderer, d: &Document| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
        r.render(d, 100, 100, Affine::IDENTITY, &opts).pixels
    };
    // An Arc warp of the box (10, 10)–(90, 50), once holding the placed document and once holding
    // its crossed box as a plain path.
    let envelope = |content: Arc<Node>| {
        let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        Node::new(
            NodeId(60),
            NodeKind::Envelope {
                content: vec![content],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            },
        )
    };
    let mut d = doc_with("outline-envelope-1", b"loop");
    let placed = d.remove(NodeId(50)).unwrap();
    let NodeKind::PlacedDocument(p) = &placed.kind else { panic!("a placed document") };
    let crossed = p.crossed_art(&placed);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, envelope(placed)).unwrap();
    // Exporting the document as PDF, SVG or EPS reads the file.
    d.with_placed_art();
    let mut boxed = d.clone();
    boxed.remove(NodeId(60)).unwrap();
    boxed.insert(Some(l), 0, envelope(Arc::new(crossed))).unwrap();
    let mut r = Renderer::new();
    let warped = outline(&mut r, &d);
    assert!(warped == outline(&mut Renderer::new(), &boxed), "the envelope warps the crossed box");
    // With Show Images in Outline Mode the same renderer warps the file's art, and the crossed box
    // again without it.
    d.setup.outline_images = true;
    let shown = outline(&mut r, &d);
    assert!(shown != warped, "the file's art is warped");
    assert!(shown == outline(&mut Renderer::new(), &d), "as a new renderer draws it");
    d.setup.outline_images = false;
    assert!(outline(&mut r, &d) == warped, "the crossed box again");
}

#[test]
fn outline_mode_draws_each_step_of_a_blend_of_placed_documents_crossed() {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
    let inked = |r: &Rendered, x: u32, y: u32| r.pixel(x, y)[0] < 200;
    // A blend of the 40×20 file placed at (5, 5) and at (55, 75), with one step between them: its box
    // is (30, 40)–(70, 60), and its diagonal from the top left passes (60, 55). The file's art is a
    // rectangle the size of the box.
    let mut d = Document::new(100.0, 100.0);
    d.images.insert("outline-blend-1".into(), ImageBlob::new("application/json", b"blue".to_vec()));
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let ends = vec![
        Arc::new(placed_node(51, "outline-blend-1", 40.0, 20.0, Affine::translate((5.0, 5.0)))),
        Arc::new(placed_node(52, "outline-blend-1", 40.0, 20.0, Affine::translate((55.0, 75.0)))),
    ];
    let spec = vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(1), ..Default::default() };
    let l = d.layers[0].id;
    d.insert(Some(l), 0, Node::new(NodeId(60), NodeKind::Blend { children: ends, spec: Box::new(spec) })).unwrap();
    // Exporting the document as PDF, SVG or EPS reads the file.
    d.with_placed_art();
    let mut r = Renderer::new();
    let crossed = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(inked(&crossed, 60, 55), "the step between the ends is crossed");
    assert!(inked(&crossed, 15, 10) && inked(&crossed, 65, 80), "and so are the ends");
    assert!(crossed.pixels == Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels, "as a new renderer draws it");
    d.setup.outline_images = true;
    let shown = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(!inked(&shown, 60, 55), "with Show Images in Outline Mode the step is not crossed");
    assert!(inked(&shown, 50, 40), "and its file's art is drawn in outline");
}

#[test]
fn a_placed_document_with_a_drop_shadow_shows_its_file_once_read() {
    let mut d = doc("shadowed-1");
    let n = d.node_mut(NodeId(50)).unwrap();
    let params = serde_json::json!({"x": 4, "y": 4, "blur": 1, "opacity": 100});
    n.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
    let NodeKind::PlacedDocument(p) = &n.kind else { panic!("a placed document") };
    let p = (**p).clone();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let before = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
    // Exporting the document as PDF, SVG or EPS reads the file.
    d.with_placed_art();
    assert!(vectorcraft_doc::placed_document::read_cached(&p).is_some(), "the file is read");
    let after = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
    assert!(after != before, "the file's art shows");
    assert!(after == Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels, "as a new renderer draws it");
}

/// `placed` in the object that `made` names: with a geometry effect of its own, in a group with
/// that effect, or in an envelope that leaves its shape alone, a `new envelope` with the options new
/// envelopes get.
fn reshaped(mut placed: Arc<Node>, made: &str) -> Node {
    let params = serde_json::json!({"moveH": 4});
    let moved = vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
    match made {
        "effect" => {
            Arc::make_mut(&mut placed).appearance.effects.push(moved);
            Arc::unwrap_or_clone(placed)
        }
        "group effect" => {
            let mut group = Node::group(NodeId(60), vec![placed]);
            group.appearance.effects.push(moved);
            group
        }
        _ => {
            use vectorcraft_doc::live::EnvelopeOptions;
            let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            let envelope = NodeKind::Envelope {
                content: vec![placed],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: if made == "new envelope" { EnvelopeOptions::NEW } else { EnvelopeOptions::default() },
                frame: Box::new(Affine::IDENTITY),
            };
            Node::new(NodeId(60), envelope)
        }
    }
}

/// `d`, which shows one placed document, with that object given to `make` and what it makes in its
/// place.
fn remade(mut d: Document, make: impl FnOnce(&mut Document, Arc<Node>) -> Node) -> Document {
    let placed = d.remove(NodeId(50)).unwrap();
    let made = make(&mut d, placed);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, made).unwrap();
    d
}

/// On screen, a file not read yet whose placed document only an effect or a live object draws is
/// read once in the background, not by the frame, and shows in the next frame.
#[test]
fn on_screen_a_file_that_only_an_effect_shows_is_read_in_the_background() {
    let _serial = serial();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: true, ..Default::default() };
    let with = |mut n: Node, id: &str, params: serde_json::Value| {
        n.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        n
    };
    let shadow = || serde_json::json!({"x": 4, "y": 4, "blur": 1, "opacity": 100});
    for what in ["effect", "group effect", "envelope", "new envelope", "shadow", "pathfinder", "symbol", "extrude"] {
        let key = format!("unread-{what}");
        let d = remade(doc(&key), |d, placed| match what {
            "shadow" => with(Arc::unwrap_or_clone(placed), "stylize.dropShadow", shadow()),
            "pathfinder" => with(Node::group(NodeId(60), vec![placed]), "pathfinder.add", serde_json::json!({})),
            "symbol" => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: placed });
                let instance = Node::new(NodeId(60), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
                with(instance, "distort.transform", serde_json::json!({"moveH": 4}))
            }
            "extrude" => {
                let params = serde_json::json!({"render": {"mode": "rendered", "quality": "low"}});
                with(Arc::unwrap_or_clone(placed), vectorcraft_effects::EXTRUDE, params)
            }
            made => reshaped(placed, made),
        });
        let mut r = Renderer::new();
        let generation = placed_document::generation();
        let gate = shut_gate();
        let before = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
        let mut read = 0;
        d.visit_placed(|_, p| read += usize::from(vectorcraft_doc::placed_document::read_cached(p).is_some()));
        assert_eq!(read, 0, "{what}: the frame does not read the file");
        r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert!(placed_document::pending_for(&key), "{what}: the file is being read");
        drop(gate);
        settle();
        let made = placed_document::made_between(generation, placed_document::generation()).expect("known");
        assert_eq!(made, std::iter::once(key.clone()).collect(), "{what}: the screen is told which file to draw again");
        assert_ne!(placed_area(&d, &made), Changed::Nothing, "{what}: and it shows somewhere");
        let after = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
        settle();
        assert!(after != before, "{what}: the file's art shows");
        assert_eq!(placed_document::scheduled(&key), 1, "{what}: the file is read once");
        let _read = d.with_placed_art();
        assert!(after == Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels, "{what}: as once an export read it");
    }
}

/// A document that stores only the preview of a linked file with a 3D effect has the file read by a
/// worker, once, and the solid shows then. So does one with a Transform effect, whose art is made of the
/// file's too. Without an effect the preview is enough. A file that is gone is tried once.
#[test]
fn on_screen_a_3d_effect_on_a_stored_preview_has_the_file_read() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let extruded = |placed: Arc<Node>| {
        let mut n = Arc::unwrap_or_clone(placed);
        let params = serde_json::json!({"render": {"mode": "rendered", "quality": "low"}});
        n.appearance.effects.push(vectorcraft_doc::Effect { id: vectorcraft_effects::EXTRUDE.into(), params, visible: true });
        n
    };
    for (key, what, reads) in [
        ("later-solid-preview", "extrude", 1),
        ("later-missing-solid", "extrude", 1),
        ("later-moved-preview", "effect", 1),
        ("later-plain-preview", "none", 0),
    ] {
        let mut d = doc(key);
        // As many pixels as the 40 by 20 pt file takes at twice its size.
        d.images.insert(key.into(), white_preview_of(80, 40));
        let d = remade(d, |_, placed| match what {
            "extrude" => extruded(placed),
            "none" => Arc::unwrap_or_clone(placed),
            made => reshaped(placed, made),
        });
        let opts = RenderOptions { background: Some([255; 4]), progressive_placed: true, ..Default::default() };
        let mut r = Renderer::new();
        for _ in 0..4 {
            r.render(&d, 100, 100, Affine::IDENTITY, &opts);
            settle();
        }
        let threads = later_reads(key);
        assert_eq!(threads.len(), reads, "{key}: how often the file is read");
        assert!(!threads.contains(&std::thread::current().id()), "{key}: a worker reads it");
        let shown = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
        let white = shown.iter().all(|&c| c == 255);
        let read = ["later-solid-preview", "later-moved-preview"].contains(&key);
        assert_eq!(white, !read, "{key}: the preview is white and the file's art is not");
        if !white {
            assert!(
                shown == Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { progressive_placed: false, ..opts }).pixels,
                "{key}: as in output"
            );
        }
    }
}

/// A file that an effect shows and that can't be read is tried once, not in every frame.
#[test]
fn on_screen_a_file_that_an_effect_shows_and_that_cannot_be_read_is_tried_once() {
    let _serial = serial();
    let key = "unread-bad";
    let d = remade(doc_with(key, b"bad effect source"), |_, placed| reshaped(placed, "effect"));
    for _ in 0..3 {
        render(&d, true);
        settle();
    }
    assert_eq!(placed_document::scheduled(key), 1);
}

/// An effect shows the saved preview of a file that can't be read, which is read again once it is let
/// go.
#[test]
fn on_screen_an_effect_shows_the_saved_preview_of_a_file_that_cannot_be_read() {
    let _serial = serial();
    let key = "unread-preview";
    let mut d = remade(doc_with(key, b"bad effect source"), |_, placed| reshaped(placed, "effect"));
    let preview = |px: [u8; 4]| {
        let red = craft_image_codecs::Image::from_raw(1, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, px.to_vec())
            .expect("a 1×1 image");
        let png = craft_image_codecs::encode(&red, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).expect("a PNG");
        Arc::new(png.to_vec())
    };
    let mut blob = d.images.get(key).unwrap().clone();
    blob.proxy = Some(preview([255, 0, 0, 255]));
    d.images.insert(key.into(), blob.clone());
    render(&d, true);
    settle();
    assert_eq!(render(&d, true).pixel(50, 30), [255, 0, 0, 255], "the preview shows");
    settle();
    assert_eq!(placed_document::scheduled(key), 1);
    // A file keeps the previews read last, of at most eight images: others take the place of this one,
    // which is let go. Each has its own color: previews of the same content share one read.
    for blue in 0..8 {
        let other = ImageBlob { proxy: Some(preview([0, 255, blue, 255])), ..blob.clone() };
        d.visit_placed(|_, p| assert!(vectorcraft_doc::placed_document::read_saved_preview(p, &other).is_some()));
    }
    render(&d, true);
    settle();
    assert_eq!(placed_document::scheduled(key), 2, "it is asked for again");
    assert_eq!(render(&d, true).pixel(50, 30), [255, 0, 0, 255], "and shows again");
}

/// On screen, a file that an effect or a live object shows and that can't be read is not asked for in
/// every frame when another document has it read, and is tried again after the pause, also when that
/// other document was drawn in between. The screen is told once the file can be shown.
#[test]
fn on_screen_a_file_kept_read_for_another_document_is_tried_again_only_after_the_pause() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    for made in ["effect", "envelope"] {
        can_read(false);
        let key = format!("later-back-asked-{made}");
        // The other document stores the whole file, this one only its preview.
        let stored = remade(doc_with(&key, key.as_bytes()), |_, placed| reshaped(placed, made));
        parse_file(&stored, &placed_node(50, &key, 40.0, 20.0, Affine::IDENTITY));
        let d = remade(preview_only_doc(&key), |_, placed| reshaped(placed, made));
        let frame = || {
            let pixel = render(&d, true).pixel(50, 30);
            settle();
            pixel
        };
        assert_eq!(frame(), [255; 4], "{made}: the preview");
        let tried = later_reads(&key).len();
        assert_ne!(tried, 0, "{made}: a worker tried it");
        for _ in 0..3 {
            assert_eq!(frame(), [255; 4], "{made}: the preview");
        }
        assert_eq!(later_reads(&key).len(), tried, "{made}: not asked for in every frame");
        for progressive in [true, false] {
            let shown = render(&stored, progressive).pixel(50, 30);
            settle();
            assert_ne!(shown, [255; 4], "{made}: the other document shows the file");
        }
        can_read(true);
        assert_eq!(frame(), [255; 4], "{made}: the preview during the pause");
        assert_eq!(later_reads(&key).len(), tried, "{made}: not tried again during the pause");
        placed_document::end_pauses();
        let from = placed_document::generation();
        frame();
        assert_eq!(later_reads(&key).len(), tried + 1, "{made}: tried again once after the pause");
        let told = placed_document::made_between(from, placed_document::generation()).expect("the files named since");
        assert!(told.contains(&key), "{made}: named for redraw: {told:?}");
        assert_ne!(frame(), [255; 4], "{made}: the file's art");
        assert_eq!(later_reads(&key).len(), tried + 1, "{made}: no other read");
    }
}

#[test]
fn nested_preview_bytes_change_the_canvas_read_state_even_with_a_kept_read() {
    use vectorcraft_doc::placed_document::{full_bytes, full_bytes_cached, read, read_cached};

    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    let inner_key = "later-back-nested-kept";
    let outer_key = "outer-nested-kept";
    let d = doc_with(outer_key, format!("places {inner_key}").as_bytes());
    let NodeKind::PlacedDocument(outer) = &d.node(NodeId(50)).unwrap().kind else { panic!("expected a placed document") };
    let inner = placed_node(2, inner_key, 40.0, 20.0, Affine::IDENTITY);
    let NodeKind::PlacedDocument(inner) = inner.kind else { panic!("expected a placed document") };
    let inner = inner.within(outer, None);
    let kept = read(&inner, &Arc::new(inner_key.as_bytes().to_vec())).unwrap();
    let preview = white_preview();

    can_read(false);
    placed_document::read_for_effect(outer, &d.images[outer_key]);
    assert_eq!(later_reads(inner_key).len(), 1);
    assert!(full_bytes_cached(&inner, &preview).is_none());
    let before = placed_document::reads_state(outer);

    can_read(true);
    assert!(full_bytes(&inner, &preview).is_some());
    assert!(Arc::ptr_eq(&read_cached(&inner).unwrap(), &kept));
    assert_ne!(placed_document::reads_state(outer), before, "the canvas must redraw even though the read stayed the same");
    assert_eq!(later_reads(inner_key).len(), 2, "checking the canvas state does not read files");
}

/// On screen, a file whose art can place images, shown in an image that a Transform effect places, is read
/// again once its read is let go, since its bitmap is made without the image around it. While the read is
/// kept, the file is drawn exactly and nothing is asked for.
#[test]
fn on_screen_a_file_in_a_placed_image_is_read_again_once_it_is_let_go() {
    let _serial = serial();
    let key = "images-around-let-go";
    let d = remade(doc_with(key, b"nested-extent"), |d, placed| {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: placed });
        let mut n = Node::new(NodeId(60), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
        let effects = [("rasterize", serde_json::json!({})), ("distort.transform", serde_json::json!({"moveH": 1}))];
        n.appearance.effects = effects.map(|(id, params)| vectorcraft_doc::Effect { id: id.into(), params, visible: true }).to_vec();
        n
    });
    let asked = || {
        render(&d, true);
        settle();
        placed_document::scheduled(key)
    };
    assert_eq!([asked(), asked()], [1, 1], "the bitmap, then the file drawn exactly");
    // An export that reads no files lets go of the read.
    vectorcraft_doc::placed_document::with_previews(|| drop(d.with_placed_art()));
    assert_eq!([asked(), asked()], [2, 2], "the file, read again once");
}

/// On screen, art with a blend mode in a placed file blends with the art below the placed document, as in
/// output, once the file is read, and again after its read is let go. A placed document that isolates
/// blending, and a file with more objects than a frame draws exactly, show the bitmap.
#[test]
fn on_screen_art_in_a_placed_file_blends_with_the_art_below() {
    let _serial = serial();
    let below = |mut d: Document, isolate: bool| {
        let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let page = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), red);
        let mut placed = Arc::unwrap_or_clone(d.remove(NodeId(50)).unwrap());
        placed.isolate = isolate;
        let l = d.layers[0].id;
        d.insert(Some(l), 0, page).unwrap();
        d.insert(Some(l), 1, placed).unwrap();
        d
    };
    let (black, blue) = ([0, 0, 0, 255], [0, 0, 255, 255]);
    for (bytes, isolate, in_output, on_screen) in
        [("multiply", false, black, black), ("multiply alone", true, blue, blue), ("multiply many", false, black, blue)]
    {
        let key = format!("blends-below {bytes}");
        let d = below(doc_with(&key, bytes.as_bytes()), isolate);
        let shown = || {
            render(&d, true);
            settle();
            render(&d, true)
        };
        let output = render(&d, false);
        assert_eq!(output.pixel(50, 30), in_output, "{bytes}: output");
        assert_eq!(shown().pixel(50, 30), on_screen, "{bytes}: the canvas");
        if on_screen == in_output {
            assert!(shown().pixels == output.pixels, "{bytes}: the whole canvas");
        }
        vectorcraft_doc::placed_document::with_previews(|| drop(d.with_placed_art()));
        assert_eq!(shown().pixel(50, 30), on_screen, "{bytes}: after the read was let go");
    }
}

/// On screen, the drop shadow of a layer of a file placed at its art's bounds draws past the box of the
/// placed document, as in output, and the area to draw again once the file is read holds it, also after
/// the read is let go. A file with more objects than a frame draws exactly is cut to its box.
#[test]
fn on_screen_the_shadow_of_a_layer_draws_past_a_file_cropped_to_its_art() {
    let _serial = serial();
    // Below the box, which ends at y 50, and beside the objects, whose shadow is 20 pt lower.
    let (x, y) = (60, 60);
    let dark = |r: &Rendered| r.pixel(x, y)[0] < 64;
    for (bytes, on_screen) in [("shadowed", true), ("shadowed many", false)] {
        let key = format!("past-crop {bytes}");
        let d = remade(doc_with(&key, bytes.as_bytes()), |_, placed| {
            let mut n = Arc::unwrap_or_clone(placed);
            let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("expected a placed document") };
            p.bounding = true;
            n
        });
        let shown = || {
            render(&d, true);
            settle();
            render(&d, true)
        };
        let area = || {
            let Changed::Area(area) = placed_area(&d, &std::iter::once(key.clone()).collect()) else { panic!("an area") };
            area.contains(craft_geom::Point::new(f64::from(x), f64::from(y)))
        };
        let output = render(&d, false);
        assert!(dark(&output), "{bytes}: output draws the shadow");
        let canvas = shown();
        assert_eq!((dark(&canvas), area()), (on_screen, on_screen), "{bytes}: the canvas");
        assert_eq!(canvas.pixels == output.pixels, on_screen, "{bytes}: the whole canvas");
        vectorcraft_doc::placed_document::with_previews(|| drop(d.with_placed_art()));
        assert_eq!(area(), on_screen, "{bytes}: the area after the read was let go");
        assert_eq!(dark(&shown()), on_screen, "{bytes}: the canvas after the read was let go");
    }
}

/// What a placed document paints past the bounds of its file's art counts in a symbol instance that shows
/// it, and when a file placed in the file paints it.
#[test]
fn art_past_the_crop_counts_in_symbols_and_nested_files() {
    let _serial = serial();
    for (key, bytes, in_symbol) in [
        ("past-crop-symbol", "shadowed", true),
        ("past-crop-nested", "nested-extent shadowed", false),
        ("past-crop-nested-symbol", "nested-extent shadowed", true),
    ] {
        let d = remade(doc_with(key, bytes.as_bytes()), |d, placed| {
            let mut n = Arc::unwrap_or_clone(placed);
            let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("expected a placed document") };
            p.bounding = true;
            if !in_symbol {
                return n;
            }
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: Arc::new(n) });
            Node::new(NodeId(60), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY })
        });
        // Output reads the files.
        assert!(render(&d, false).pixel(60, 60)[0] < 64, "{key}: output draws the shadow");
        let shown = d.node(NodeId(if in_symbol { 60 } else { 50 })).unwrap();
        let bounds = painted_bounds(&d, shown).unwrap();
        assert!(bounds.contains_rect(Rect::new(10.0, 10.0, 118.0, 70.0)), "{key}: {bounds:?}");
    }
}

/// What a placed document in a symbol paints past the bounds of its file's art counts at the size that the
/// 9-slice guides of the symbol give it, and when an effect of the instance moves it.
#[test]
fn art_past_the_crop_counts_as_guides_and_effects_place_it() {
    let _serial = serial();
    let instance_bounds = |key: &str, guides: bool, instance: Node| {
        let d = remade(doc_with(key, b"shadowed"), |d, placed| {
            let mut n = Arc::unwrap_or_clone(placed);
            let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("expected a placed document") };
            p.bounding = true;
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: Arc::new(n) });
            if guides {
                d.set_symbol_nine_slice("Card", Some(vectorcraft_doc::SymbolNineSlice::default()));
            }
            instance
        });
        // Drawing does not read a file that only an effect shows. Output reads it before it draws.
        d.with_placed_art();
        painted_bounds(&d, d.node(NodeId(60)).unwrap()).unwrap()
    };
    let instance = |xf| Node::new(NodeId(60), NodeKind::SymbolInstance { symbol: "Card".into(), xf });

    // The file is 80 by 40 pt at (10, 10), and its center is in the middle cell. The instance is three times
    // as large and the outer cells keep their sizes, so the middle one is five times as large. The file covers
    // -50 to 350 and -10 to 190, and its shadow is 14 pt right and 10 pt down at ten times the file's size.
    let bounds = instance_bounds("past-crop-guides", true, instance(Affine::scale(3.0)));
    assert!(bounds.contains_rect(Rect::new(-50.0, -10.0, 490.0, 290.0)), "{bounds:?}");

    let mut moved = instance(Affine::IDENTITY);
    let params = serde_json::json!({"moveH": 5});
    moved.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let bounds = instance_bounds("past-crop-moved", false, moved);
    assert!(bounds.contains_rect(Rect::new(15.0, 10.0, 123.0, 70.0)), "moved: {bounds:?}");
}

/// A file that places itself and draws past its bounds is measured to an end.
#[test]
fn a_file_that_places_itself_is_measured_past_its_crop() {
    let _serial = serial();
    let key = "past-crop-loop";
    let d = remade(doc_with(key, b"loop shadowed"), |_, placed| {
        let mut n = Arc::unwrap_or_clone(placed);
        let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("expected a placed document") };
        p.bounding = true;
        n
    });
    parse_file(&d, d.node(NodeId(50)).unwrap());
    let bounds = painted_bounds(&d, d.node(NodeId(50)).unwrap()).unwrap();
    // The shadow is 14 pt to the right and 10 pt down in the file, which shows at twice its size.
    assert!(bounds.contains_rect(Rect::new(10.0, 10.0, 118.0, 70.0)), "{bounds:?}");
}

/// On screen, a file placed in the document and in another file placed there has a buffer in each. Both
/// placements draw past their boxes as in output, and later frames read neither file again.
#[test]
fn on_screen_a_file_placed_directly_and_in_another_file_is_drawn_as_output_in_both() {
    let _serial = serial();
    let (outer, inner) = ("both-outer", "inner-shadowed");
    let crop = |mut n: Node| {
        let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("expected a placed document") };
        p.bounding = true;
        n
    };
    let mut d = remade(doc_with(outer, b"nested-extent shadowed"), |_, placed| crop(Arc::unwrap_or_clone(placed)));
    d.images.insert(inner.into(), ImageBlob::new("application/json", b"shadowed".to_vec()));
    let l = d.layers[0].id;
    d.insert(Some(l), 1, crop(placed_node(51, inner, 40.0, 20.0, Affine::translate((50.0, 70.0))))).unwrap();
    // Each point is below the box of a placement, in the shadow.
    let dark = |r: &Rendered| [(60, 60), (75, 95)].map(|(x, y)| r.pixel(x, y)[0] < 64);
    assert_eq!(dark(&render(&d, false)), [true, true], "output");
    render(&d, true);
    settle();
    let loads = || [outer, inner].map(placed_document::loads);
    let before = loads();
    assert!(before[0] > 0 && before[1] > 0, "both files were loaded: {before:?}");
    for frame in 0..4 {
        assert_eq!(dark(&render(&d, true)), [true, true], "frame {frame}");
        settle();
    }
    assert_eq!(loads(), before, "neither file is loaded again");
}

/// A file placed in a file that an effect shows is read in the background as well, also when the
/// outer file was read when it was placed, and its read tells the screen to draw the outer file.
#[test]
fn on_screen_a_file_placed_in_a_file_that_an_effect_shows_is_read() {
    let _serial = serial();
    let key = "unread-outer";
    let d = remade(doc_with(key, b"nested-extent"), |_, placed| reshaped(placed, "envelope"));
    let bytes = d.images.get(key).unwrap().bytes.clone();
    d.visit_placed(|_, p| assert!(vectorcraft_doc::placed_document::read(p, &bytes).is_some(), "the outer file is read"));
    let generation = placed_document::generation();
    let gate = shut_gate();
    assert_eq!(render(&d, true).pixel(50, 30), [255; 4], "the inner file is not read yet");
    drop(gate);
    settle();
    let made = placed_document::made_between(generation, placed_document::generation()).expect("known");
    assert_eq!(made, std::iter::once(key.to_string()).collect());
    assert_eq!(render(&d, true).pixel(50, 30), [0, 0, 255, 255], "the inner file's art shows");
    settle();
    assert_eq!(placed_document::scheduled(key), 1, "the files are read once");
    // Another read of the inner file takes the place of the one kept, which is let go.
    let mut inner = vec![];
    d.visit_placed(|_, p| inner.push(PlacedDocument { key: "inner-extent".into(), ..p.clone() }.within(p, None)));
    let page = blue_page(&inner[0], b"tall").expect("the inner file");
    vectorcraft_doc::placed_document::prime(&inner[0], Arc::new(b"tall".to_vec()), page);
    render(&d, true);
    settle();
    assert_eq!(placed_document::scheduled(key), 2, "the inner file is asked for again once its read is let go");
}

/// The bitmap of a file, and the file drawn exactly, show the art that an effect in the file makes
/// of a file placed there that was not read before.
#[test]
fn a_placed_file_shows_the_file_placed_in_it_with_an_effect() {
    let _serial = serial();
    for progressive in [true, false] {
        let d = doc_with(&format!("moved-outer-{progressive}"), b"nested-extent moved");
        render(&d, progressive);
        settle();
        assert_eq!(render(&d, progressive).pixel(50, 30), [0, 0, 255, 255], "progressive: {progressive}");
    }
}

/// A canvas frame that draws a placed file exactly leaves the files that effects in it show to a
/// worker too, and shows their art once they are read.
#[test]
fn a_canvas_frame_shows_an_effects_art_of_a_nested_file_once_a_worker_has_read_it() {
    let _serial = serial();
    let d = doc_with("moved-outer-exact", b"nested-extent moved");
    parse_file(&d, d.node(NodeId(50)).unwrap());
    let opts = exact_canvas_opts();
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    settle();
    let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 30);
    let exact = RenderOptions { progressive_placed: false, ..opts };
    assert_ne!(drawn, [255; 4], "the effect's art");
    assert_eq!(drawn, Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &exact).pixel(50, 30));
}

/// A nested file that an effect shows and that could not be read is tried again after the pause, and
/// then its art shows in place of the preview.
#[test]
fn an_effect_shows_a_nested_file_that_can_be_read_after_the_pause() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let d = doc_with("nested-later-restored", b"places-moved later-restored");
    parse_file(&d, d.node(NodeId(50)).unwrap());
    let mut r = Renderer::new();
    let mut frame = || {
        let pixel = r.render(&d, 100, 100, Affine::IDENTITY, &exact_canvas_opts()).pixel(50, 30);
        settle();
        pixel
    };
    for _ in 0..3 {
        assert_eq!(frame(), [255; 4], "the preview");
    }
    assert_eq!(later_reads("later-restored").len(), 1, "not tried again before the pause ends");
    placed_document::end_pauses();
    frame();
    assert_eq!(later_reads("later-restored").len(), 2);
    assert_ne!(frame(), [255; 4], "the file's art");
}

/// An envelope of the document drawn shows the preview of a file placed in the file it holds that
/// could not be read, has it tried again only once the pause is over, and then shows its art.
#[test]
fn an_envelope_shows_a_nested_file_that_can_be_read_after_the_pause() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    let key = "bent-holds-later";
    let d = remade(doc_with(key, b"places later-back-bent"), |_, placed| reshaped(placed, "envelope"));
    let frame = || {
        let pixel = render(&d, true).pixel(50, 30);
        settle();
        pixel
    };
    can_read(false);
    for _ in 0..3 {
        assert_eq!(frame(), [255; 4], "the preview");
    }
    assert_eq!(placed_document::scheduled(key), 1, "tried once");
    can_read(true);
    assert_eq!(frame(), [255; 4], "the preview during the pause");
    assert_eq!(placed_document::scheduled(key), 1, "not tried again during the pause");
    placed_document::end_pauses();
    frame();
    assert_eq!(placed_document::scheduled(key), 2, "tried again after the pause");
    assert_ne!(frame(), [255; 4], "the nested file's art");
    assert_eq!(placed_document::scheduled(key), 2, "and not again");
}

/// A canvas bitmap shows the preview of a nested file in an envelope during the read pause and
/// the file's art afterward at the same zoom.
#[test]
fn a_bitmap_shows_a_nested_envelope_file_after_the_pause() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    let inner = "later-back-bitmap-envelope";
    let d = doc_with("bitmap-holds-envelope", b"places-bent later-back-bitmap-envelope");
    let frame = || {
        let pixel = render(&d, true).pixel(50, 30);
        settle();
        pixel
    };
    can_read(false);
    frame();
    assert_eq!(frame(), [255; 4], "the preview");
    let tried = later_reads(inner).len();
    assert!(tried > 0, "the bitmap tried the file");
    can_read(true);
    assert_eq!(frame(), [255; 4], "the preview during the pause");
    assert_eq!(later_reads(inner).len(), tried, "no read during the pause");
    placed_document::end_pauses();
    frame();
    assert_ne!(frame(), [255; 4], "the nested file's art");
    assert!(later_reads(inner).len() > tried, "tried again after the pause");
}

/// A bitmap that reuses a pattern tile with an unread file refreshes when the read pause ends.
#[test]
fn a_bitmap_that_reuses_an_unread_pattern_tile_refreshes_after_the_pause() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    let inner = "later-back-bitmap-tile";
    let key = "bitmap-holds-unread-tile";
    let d = doc_with(key, b"places-bent later-back-bitmap-tile");
    let NodeKind::PlacedDocument(p) = &d.node(NodeId(50)).unwrap().kind else { panic!("expected a placed document") };
    let bytes = &d.images[key].bytes;
    let (mut source, nested, frame) = blue_page(p, bytes).unwrap();
    let mut pattern = vectorcraft_doc::pattern::PatternDef::new("Cards", vec![Arc::new(nested)]);
    pattern.tile = frame;
    source.patterns.push(pattern);
    // Both bitmap zooms reach the tile's raster size limit.
    let fill = Paint::Pattern { pattern: "Cards".into(), xf: Affine::scale(64.0) };
    let art = Node::path(source.alloc_id(), shapes::rectangle(frame), Appearance::basic(fill, Paint::None, 0.0));
    vectorcraft_doc::placed_document::prime(p, bytes.clone(), (source, art, frame));
    placed_document::make_here_for(key);
    let draw = |zoom| Renderer::new().render(&d, 200, 200, Affine::scale(zoom), &draft_opts(true, false));

    can_read(false);
    draw(1.0);
    let (tried, tiles) = (later_reads(inner).len(), crate::pattern::tiles_drawn());
    assert!(tried > 0, "the first bitmap tries the file");
    draw(2.0);
    assert_eq!(placed_document::scheduled(key), 2, "each zoom makes a bitmap");
    assert_eq!(crate::pattern::tiles_drawn(), tiles, "the second bitmap reuses the tile");
    assert_eq!(later_reads(inner).len(), tried, "no read during the pause");

    can_read(true);
    placed_document::end_pauses();
    draw(2.0);
    assert_eq!(placed_document::scheduled(key), 3, "the second bitmap refreshes");
    assert!(later_reads(inner).len() > tried, "the refreshed bitmap tries the file again");
}

/// An export shows the art of a file that an earlier one could not read, placed in a file that an
/// envelope in a placed file holds.
#[test]
fn an_export_shows_a_file_in_an_envelope_that_could_not_be_read_before() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let can_read = |on: bool| LATER_BACK.store(on, std::sync::atomic::Ordering::SeqCst);
    let nested = "later-back-export";
    let d = doc_with("export-holds-back", b"places-bent later-holds-export");
    can_read(false);
    assert_eq!(render(&d, false).pixel(50, 30), [255; 4], "the preview");
    let tried = later_reads(nested).len();
    assert!(tried > 0, "the export tried the file");
    can_read(true);
    assert_ne!(render(&d, false).pixel(50, 30), [255; 4], "the file's art");
    assert!(later_reads(nested).len() > tried, "the next export tried it again");
}

/// A worker reads the files nested in a file that an effect shows only as deep as the frame that
/// asked for it can show them.
#[test]
fn a_worker_reads_nested_files_up_to_the_depth_the_frame_shows() {
    let _serial = serial();
    let deepest = vectorcraft_doc::placed_document::MAX_DEPTH - 1;
    let read = |key: &str, depth: usize| {
        let d = doc_with(key, b"loop");
        let NodeKind::PlacedDocument(p) = &d.node(NodeId(50)).unwrap().kind else { panic!("expected a placed document") };
        placed_document::files_read_from_depth(p, &d.images[&p.key], depth)
    };
    assert_ne!(read("loop-from-the-top", 0), 0);
    assert_eq!(read("loop-from-the-deepest", deepest), 0);
}

/// A pattern tile shows the art that an effect in it makes of a placed file not read before.
#[test]
fn a_pattern_tile_shows_a_placed_file_with_an_effect() {
    let _serial = serial();
    let d = remade(doc("tile-moved"), |d, _| {
        let card = reshaped(Arc::new(placed_node(51, "tile-moved", 40.0, 20.0, Affine::IDENTITY)), "effect");
        let mut def = vectorcraft_doc::pattern::PatternDef::new("Cards", vec![Arc::new(card)]);
        def.tile = Rect::new(0.0, 0.0, 40.0, 20.0);
        d.patterns.push(def);
        let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Cards"), Paint::None, 0.0);
        Node::path(NodeId(60), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 50.0)), look)
    });
    render(&d, true);
    settle();
    assert_eq!(render(&d, true).pixel(60, 30), [0, 0, 255, 255]);
}

/// A pattern tile that showed the saved preview of a file is drawn again once the file is read, with
/// an effect or without, also where the tile of another pattern shows that tile or the object filled
/// with it is blurred.
#[test]
fn a_pattern_tile_that_showed_a_preview_shows_the_file_once_it_is_read() {
    let _serial = serial();
    let (layout, bytes) = (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8);
    let red = craft_image_codecs::Image::from_raw(1, 1, layout, bytes, vec![255, 0, 0, 255]).expect("a 1×1 image");
    let png = craft_image_codecs::encode(&red, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).expect("a PNG");
    for (effect, nested, blurred) in
        [(true, false, false), (false, false, false), (true, true, false), (false, true, false), (true, false, true), (false, false, true)]
    {
        let what = format!("effect {effect}, in another tile {nested}, blurred {blurred}");
        let key = format!("tile-preview-{effect}-{nested}-{blurred}");
        let mut placed = None;
        let mut d = remade(doc_with(&key, b"bad tile source"), |d, _| {
            let node = placed_node(51, &key, 40.0, 20.0, Affine::IDENTITY);
            if let NodeKind::PlacedDocument(p) = &node.kind {
                placed = Some(p.clone());
            }
            let card = if effect { reshaped(Arc::new(node), "effect") } else { node };
            let mut tile = |name: &str, art: Node| {
                let mut def = vectorcraft_doc::pattern::PatternDef::new(name, vec![Arc::new(art)]);
                def.tile = Rect::new(0.0, 0.0, 40.0, 20.0);
                d.patterns.push(def);
            };
            let filled = |id: u64, pattern: &str, area: Rect| {
                let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint(pattern), Paint::None, 0.0);
                Node::path(NodeId(id), shapes::rectangle(area), look)
            };
            tile("Cards", card);
            if nested {
                tile("Outer", filled(61, "Cards", Rect::new(0.0, 0.0, 40.0, 20.0)));
            }
            let mut shown = filled(60, if nested { "Outer" } else { "Cards" }, Rect::new(10.0, 10.0, 90.0, 50.0));
            if blurred {
                let params = serde_json::json!({"radius": 0.1});
                shown.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params, visible: true });
            }
            shown
        });
        let mut blob = d.images.get(key.as_str()).unwrap().clone();
        blob.proxy = Some(Arc::new(png.to_vec()));
        d.images.insert(key.as_str().into(), blob.clone());
        // One renderer, which keeps the blurred raster.
        let mut r = Renderer::new();
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: true, ..Default::default() };
        for _ in 0..2 {
            assert_eq!(r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(60, 30), [255, 0, 0, 255], "{what}: the preview shows");
        }
        let placed = placed.expect("the placed document");
        vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), blue_page(&placed, b"blue").expect("the file"));
        assert_eq!(r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(60, 30), [0, 0, 255, 255], "{what}: the file's art shows");
    }
}

/// The screen is told to draw a file again when the file was read after an effect asked for it and
/// before a worker began on it.
#[test]
fn a_file_read_before_its_job_begins_is_drawn_again() {
    let _serial = serial();
    let key = "read-meanwhile";
    let d = remade(doc(key), |_, placed| reshaped(placed, "effect"));
    let bytes = d.images.get(key).unwrap().bytes.clone();
    let gate = shut_gate();
    // There are at most four workers, which take jobs in order: the gate holds each at one of these.
    for i in 0..4 {
        render(&doc(&format!("read-meanwhile-first-{i}")), true);
    }
    let generation = placed_document::generation();
    render(&d, true);
    assert!(placed_document::pending_for(key), "the effect asks for the file");
    d.visit_placed(|_, p| assert!(vectorcraft_doc::placed_document::read(p, &bytes).is_some(), "something else reads it"));
    drop(gate);
    settle();
    let made = placed_document::made_between(generation, placed_document::generation()).expect("known");
    assert!(made.contains(key), "{made:?}");
}

/// A bitmap and an effect that ask for one file at the same time have it loaded once.
#[test]
fn a_bitmap_and_an_effect_load_a_file_once() {
    let _serial = serial();
    let key = "loaded-once";
    let d = doc_with(key, ONE_READ);
    let blob = d.images.get(key).unwrap().clone();
    let mut placed = None;
    d.visit_placed(|_, p| placed = Some(p.clone()));
    let placed = placed.expect("the placed document");
    std::thread::scope(|threads| {
        let gate = shut_gate();
        threads.spawn(|| assert!(placed_document::bitmap(&placed, &blob, 1.0, false).is_some(), "the bitmap is made"));
        threads.spawn(|| placed_document::read_for_effect(&placed, &blob));
        // Each is loading the file, or waits for the other to.
        placed_document::wait_arrived(key, 2);
        drop(gate);
    });
    assert_eq!(placed_document::loads(key), 1);
    assert!(vectorcraft_doc::placed_document::read_cached(&placed).is_some());
}

/// Jobs that wait while a file is tried do not try it again when it cannot be read. A job that
/// starts later does.
#[test]
fn waiting_jobs_do_not_load_an_unreadable_file_again() {
    let _serial = serial();
    let key = "tried-once";
    let d = doc_with(key, UNREADABLE);
    let blob = d.images.get(key).unwrap().clone();
    let mut placed = None;
    d.visit_placed(|_, p| placed = Some(p.clone()));
    let placed = placed.expect("the placed document");
    let load = || assert!(placed_document::bitmap(&placed, &blob, 1.0, false).is_none(), "nothing can be drawn");
    std::thread::scope(|threads| {
        let gate = shut_gate();
        threads.spawn(load);
        threads.spawn(load);
        threads.spawn(|| placed_document::read_for_effect(&placed, &blob));
        // One is loading the file, and the others wait for it.
        placed_document::wait_arrived(key, 3);
        drop(gate);
    });
    assert_eq!(placed_document::loads(key), 1);
    load();
    assert_eq!(placed_document::loads(key), 2);
}

/// The placed file's line, in its art or in a symbol of the file (`-symbol`), runs along y 30 and its
/// 8 pt brush paints it at least 4 points to each side. The document's own 2 pt brush, or a stroke
/// without its brush, reaches y 32 at most.
#[test]
fn a_reshaped_placed_document_draws_with_the_brushes_of_its_file() {
    let _serial = serial();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: false, ..Default::default() };
    let dark = |img: &Rendered, x, y| img.pixel(x, y)[0] < 64;
    let made = ["effect", "group effect", "envelope", "new envelope"];
    for (made, holder) in made.map(|made| [(made, ""), (made, "-symbol")]).into_iter().flatten() {
        for own in [false, true] {
            let case = format!("{made}{holder}, a brush of that name in the document: {own}");
            let key = format!("reshaped-brush-{made}{holder}-{own}");
            let mut d = doc_with(&key, format!("brushed-wide{holder} {case}").as_bytes());
            let placed = d.remove(NodeId(50)).unwrap();
            let l = d.layers[0].id;
            d.insert(Some(l), 0, reshaped(placed, made)).unwrap();
            if own {
                vectorcraft_brush::store(&mut d, &[nib(2.0)]);
                d.insert(Some(l), 0, nib_line(NodeId(70), 10.0, 90.0, 80.0)).unwrap();
            }
            d.with_placed_art();
            let mut r = Renderer::new();
            let img = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
            assert!(dark(&img, 50, 30) && dark(&img, 50, 32), "{case}: the file's brush: {:?}", img.pixel(50, 32));
            assert!(!dark(&img, 50, 45), "{case}: {:?}", img.pixel(50, 45));
            if own {
                assert!(dark(&img, 50, 79) || dark(&img, 50, 80), "{case}: the document's own stroke");
                assert!(!dark(&img, 50, 82), "{case}: the document's own brush draws its own stroke");
            }
            let made_once = r.brushes.made;
            let again = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
            assert!(again.pixels == img.pixels, "{case}: the next frame draws the same");
            assert_eq!(r.brushes.made, made_once, "{case}: the next frame keeps the brush art");

            // The file is read again with a thinner brush of the same name.
            d.images.insert(key.clone(), ImageBlob::new("application/json", format!("brushed-thin{holder} {case}").into_bytes()));
            d.with_placed_art();
            let thin = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
            assert!(!dark(&thin, 50, 33), "{case}: the brush as read again: {:?}", thin.pixel(50, 33));
            assert!(thin.pixels == Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels, "{case}: as a new renderer draws it");
        }
    }
}

/// The art of the placed file's brush shows a symbol of the file, a square that the brush paints 16
/// points wide along the line at y 30, first around x 44. A document that does not hold the file's
/// symbols takes its own brush of that name, or none.
#[test]
fn a_reshaped_placed_document_draws_with_a_brush_that_shows_a_symbol_of_its_file() {
    use vectorcraft_brush::{BrushKind, BrushLookup};
    let _serial = serial();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: false, ..Default::default() };
    for own in [false, true] {
        let key = format!("reshaped-stamp-{own}");
        let mut d = doc_with(&key, format!("brushed-stamp {own}").as_bytes());
        let placed = d.remove(NodeId(50)).unwrap();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, reshaped(placed, "group effect")).unwrap();
        if own {
            vectorcraft_brush::store(&mut d, &[nib(48.0)]);
        }
        d.with_placed_art();
        let mut r = Renderer::new();
        let img = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert!(img.pixel(44, 36)[0] < 64, "own brush {own}: the file's symbol: {:?}", img.pixel(44, 36));
        // The document's nib would paint 48 points to each side of the line.
        assert!(img.pixel(44, 60)[0] > 192, "own brush {own}: the document's brush: {:?}", img.pixel(44, 60));
        let bounds = crate::drawn_bounds(&d, d.node(NodeId(60)).unwrap()).unwrap();
        assert!(bounds.y1 < 53.0, "own brush {own}: measured as drawn: {bounds:?}");
        let (boxes, art) = (d.symbol_boxes(), d.node(NodeId(60)).unwrap());
        let shared = crate::drawn_bounds_with_brush_art_each(&boxes, |measure| measure(art)).unwrap();
        let apart = crate::drawn_bounds_with_brush_art_apart(|measure| measure(&boxes, art)).unwrap();
        assert!(shared.y1 < 53.0 && apart.y1 < 53.0, "own brush {own}: with the file's brush art: {shared:?}, {apart:?}");
        let made_once = r.brushes.made;
        assert!(r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels == img.pixels, "own brush {own}: the next frame draws the same");
        assert_eq!(r.brushes.made, made_once, "own brush {own}: the next frame keeps the brush art");

        let mut line = nib_line(NodeId(70), 0.0, 10.0, 0.0);
        let stroke = line.appearance.stroke_mut().unwrap();
        stroke.brush_placement = Some(Arc::from(key.as_str()));
        let brush = |d: &Document| BrushLookup::default().stroke(d, stroke);
        match brush(&d).as_deref().map(|b| &b.kind) {
            Some(BrushKind::Calligraphic(c)) => assert!(own && c.size == 48.0, "{}", c.size),
            None => assert!(!own, "the document's own brush"),
            Some(other) => panic!("a document without the file's symbols: {other:?}"),
        }
        let resources = d.symbol_boxes().placed_resources().unwrap();
        assert!(matches!(brush(&resources).unwrap().kind, BrushKind::Scatter(_)), "own brush {own}: a document that holds them");
    }
}

/// The placed file's line runs along the bottom edge of its box, y 50, and its brush reaches past it.
#[test]
fn the_drawn_bounds_of_a_reshaped_placed_document_hold_the_brush_art_of_its_file() {
    let _serial = serial();
    let mut d = doc_with("reshaped-brush-bounds", b"brushed-wide edge");
    let placed = d.remove(NodeId(50)).unwrap();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, reshaped(placed, "group effect")).unwrap();
    d.with_placed_art();
    let bounds = crate::drawn_bounds(&d, d.node(NodeId(60)).unwrap()).unwrap();
    assert!(bounds.y1 > 53.0, "{bounds:?}");
}

fn envelope(content: Arc<Node>, options: vectorcraft_doc::live::EnvelopeOptions) -> Node {
    let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 10.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let envelope = NodeKind::Envelope {
        content: vec![content],
        kind: Box::new(kind),
        fidelity: 50.0,
        editing: false,
        options,
        frame: Box::new(Affine::IDENTITY),
    };
    Node::new(NodeId(60), envelope)
}

/// The options of an envelope with Distort Pattern Fills.
fn bent_tiles() -> vectorcraft_doc::live::EnvelopeOptions {
    vectorcraft_doc::live::EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() }
}

/// A rectangle over the box of the placed document of [`doc_with`], filled with one tile of the new
/// pattern `name`, which holds `art`.
fn tiled(d: &mut Document, name: &str, art: Arc<Node>) -> Arc<Node> {
    let area = Rect::new(10.0, 10.0, 90.0, 50.0);
    let mut def = vectorcraft_doc::pattern::PatternDef::new(name, vec![art]);
    def.tile = area;
    d.patterns.push(def);
    let fill = Paint::Pattern { pattern: name.into(), xf: Affine::translate((10.0, 10.0)) };
    Arc::new(Node::path(NodeId(61), shapes::rectangle(area), Appearance::basic(fill, Paint::None, 0.0)))
}

/// Pattern tiles that hold a placed document need its resources only where an envelope with Distort
/// Pattern Fills makes them part of its art: not in a fill beside the envelope, and in a fill of the
/// tiles it bends only when another such envelope bends those.
#[test]
fn only_the_tiles_an_envelope_bends_need_the_resources_of_placed_files() {
    let _serial = serial();
    let mut d = doc_with("bent-tiles", b"bent tiles");
    d.with_placed_art();
    let placed = Arc::new(d.node(NodeId(50)).unwrap().clone());
    let shape = tiled(&mut d, "Placed", placed);
    let nested = tiled(&mut d, "Nested", shape.clone());
    let plain = Arc::new(Node::path(NodeId(62), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 50.0)), Appearance::default_art()));
    let symbols = d.symbol_boxes();
    let shows = |art: &Node| crate::placed_document::shown_resources(&symbols, art).is_some();
    assert!(shows(&envelope(shape.clone(), bent_tiles())), "the tiles the envelope bends");
    for linked in [true, false] {
        let mut masked = (*plain).clone();
        let mut mask = vectorcraft_doc::OpacityMask::new((*shape).clone(), true);
        mask.linked = linked;
        masked.extras_mut().mask = Some(Box::new(mask));
        assert_eq!(shows(&envelope(Arc::new(masked), bent_tiles())), linked, "a fill of a mask the envelope bends when it is linked");
    }
    let beside = Node::group(NodeId(63), vec![Arc::new(envelope(plain, bent_tiles())), shape]);
    assert!(!shows(&beside), "a fill beside the envelope");
    let once = envelope(nested, bent_tiles());
    assert!(!shows(&once), "a fill of the tiles the envelope bends");
    assert!(shows(&envelope(Arc::new(once), bent_tiles())), "a fill of the tiles, bent by the envelope around it");
}

/// Envelopes in a symbol and around its instance bend more tiles in one another than one symbol's
/// art can nest envelopes.
#[test]
fn envelopes_in_and_around_a_symbol_bend_tiles_past_the_depth_of_its_art() {
    use vectorcraft_doc::depth::{DrawnHeights, MAX_DEPTH, MAX_DRAWN_DEPTH};
    let _serial = serial();
    let mut d = doc_with("bent-chain", b"bent chain");
    d.with_placed_art();
    // A chain of patterns, each painted with the one before it, whose first tile holds the file.
    let patterns = MAX_DEPTH + 1;
    let placed = Arc::new(d.node(NodeId(50)).unwrap().clone());
    let shape = (0..patterns).fold(placed, |art, i| tiled(&mut d, &format!("Tile {i}"), art));
    let bent = |art: Arc<Node>, times: usize| (0..times).fold(art, |art, _| Arc::new(envelope(art, bent_tiles())));
    let inner = MAX_DEPTH / 2;
    d.symbols.push(vectorcraft_doc::Symbol { name: "Bent".into(), art: bent(shape, inner), dynamic: false });
    let instance = Arc::new(Node::new(NodeId(64), NodeKind::SymbolInstance { symbol: "Bent".into(), xf: Affine::IDENTITY }));
    let art = bent(instance.clone(), patterns - inner);
    let drawn = DrawnHeights::of(&d).deepest(&art, 2);
    assert!((2 * patterns..=MAX_DRAWN_DEPTH).contains(&drawn), "a document can hold the art, which draws {drawn} objects deep");
    let symbols = d.symbol_boxes();
    let shows = |art: &Node| crate::placed_document::shown_resources(&symbols, art).is_some();
    assert!(shows(&art), "one envelope for each pattern");
    assert!(!shows(&bent(instance.clone(), patterns - inner - 1)), "one envelope too few");
    // The instance alone is walked last, then first.
    for members in [[instance.clone(), art.clone()], [art, instance]] {
        assert!(shows(&Node::group(NodeId(65), members.to_vec())), "the instance with fewer envelopes around it does not hide the other");
    }
}

/// The images, the pattern fills and the symbols of a placed file show in the art that a geometry
/// effect on the placed document or on a group around it, a raster effect or an envelope makes of
/// it, or an envelope with Distort Pattern Fills of a pattern whose tile holds it, the same in each
/// frame.
#[test]
fn a_placed_files_images_patterns_and_symbols_show_in_the_art_made_of_it() {
    let _serial = serial();
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let moved = || effect("distort.transform", serde_json::json!({"moveV": 4}));
    let around = |d: &mut Document, wrap: &dyn Fn(Arc<Node>) -> Node| {
        let placed = d.remove(NodeId(50)).unwrap();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, wrap(placed)).unwrap();
    };
    let own = |d: &mut Document, e| d.node_mut(NodeId(50)).unwrap().appearance.effects.push(e);
    type Make<'a> = &'a dyn Fn(&mut Document);
    let cases: [(&str, Make); 5] = [
        ("own-effect", &|d| own(d, moved())),
        ("group-effect", &|d| {
            around(d, &|placed| {
                let mut group = Node::group(NodeId(60), vec![placed]);
                group.appearance.effects.push(moved());
                group
            })
        }),
        ("raster-effect", &|d| own(d, effect("stylize.dropShadow", serde_json::json!({"x": 4, "y": 4, "blur": 1, "opacity": 100})))),
        ("envelope", &|d| around(d, &|placed| envelope(placed, Default::default()))),
        ("envelope-pattern", &|d| {
            let placed = d.remove(NodeId(50)).unwrap();
            let shape = tiled(d, "Placed", placed);
            let l = d.layers[0].id;
            d.insert(Some(l), 0, envelope(shape, bent_tiles())).unwrap();
        }),
    ];
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    for (name, make) in cases {
        let mut d = doc_with(&format!("made-art-{name}"), format!("tiles {name}").as_bytes());
        make(&mut d);
        // Exporting the document as PDF, SVG or EPS reads the file.
        d.with_placed_art();
        let mut r = Renderer::new();
        let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        // Away from the edges of the 20-point tiles, which start at (10, 10), and from those of the
        // triangles that the envelope cuts the image into.
        for (x, shown, [red, green]) in [(32, "image", [true, false]), (60, "pattern fill", [false, true]), (80, "symbol", [false, true])] {
            let [r, g, b, _] = drawn.pixel(x, 20);
            assert!((r > 200, g > 200) == (red, green) && r.min(g) < 60 && b < 60, "{name}: the {shown}: {:?}", [r, g, b]);
        }
        assert!(r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels == drawn.pixels, "{name}: the next frame");
        assert!(Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels == drawn.pixels, "{name}: a new renderer");
    }
}

/// Halftone dots made of a live object that holds a placed document and a white stroke take the
/// colors of the file's image, pattern fill and symbol, though taking the stroke out replaces the
/// placed document with its file's art.
#[test]
fn halftone_dots_of_a_live_object_with_a_white_stroke_show_a_placed_files_resources() {
    use vectorcraft_effects::addons::halftone::Halftone;
    let _serial = serial();
    let mut d = doc_with("halftone-tiles", b"tiles halftone");
    d.with_placed_art();
    let placed = d.remove(NodeId(50)).unwrap();
    let white = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 1.0);
    let stroked = Arc::new(Node::path(NodeId(51), shapes::rectangle(Rect::new(14.0, 14.0, 20.0, 20.0)), white));
    let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![placed, stroked], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
        (*rows, *cols) = (1, 1);
    }
    let repeat = Node::new(NodeId(60), NodeKind::Repeat(spec));
    let ht = Halftone::from_params(&serde_json::json!({"frequency": 18, "angle": 0, "fromArt": true, "clip": false}));
    let bounds = Rect::new(10.0, 10.0, 90.0, 50.0);
    let (region, scale) = ht.plan(bounds).unwrap();
    let read = crate::addons::halftone::read(&d, vec![repeat], &ht, region, scale, false).unwrap();
    assert_eq!((read.below.len() + read.above.len(), read.uncut), (1, false), "the white stroke is taken out");
    let (layers, _) = read.layers(&ht, bounds);
    let across = |red: bool| {
        let shown = layers.iter().filter(|(_, color)| {
            let [r, g, b] = color.to_rgb();
            (r > 0.8, g > 0.8) == (red, !red) && r.min(g) < 0.2 && b < 0.2
        });
        shown.filter_map(|(path, _)| path.bounds()).reduce(|a, b| a.union(b))
    };
    assert!(across(true).is_some_and(|b| b.x0 < 20.0 && b.x1 > 40.0), "the image: {:?}", across(true));
    assert!(across(false).is_some_and(|b| b.x0 < 60.0 && b.x1 > 80.0), "the pattern fill and the symbol: {:?}", across(false));
}

/// In Separations Preview, the pattern fills of a placed file, those in its symbols included, show
/// the same plates in the art that a geometry effect makes of it as in the placed document alone.
#[test]
fn separations_preview_proofs_the_pattern_fills_of_placed_art_made_by_an_effect() {
    let _serial = serial();
    let original = doc_with("tiles-effect-proof", b"tiles effect proof");
    original.with_placed_art();
    let mut d = original.clone();
    let params = serde_json::json!({"moveV": 4});
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let mut r = Renderer::new();
    let mut reference = Renderer::new();
    let mut previous: Option<[[u8; 4]; 2]> = None;
    for plate in ["Cyan", "Magenta"] {
        let proof = proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() };
        let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), progressive_placed: false, ..Default::default() };
        let expected = reference.render(&original, 100, 100, Affine::IDENTITY, &opts);
        let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        let pixels = [60, 80].map(|x| drawn.pixel(x, 22));
        for (pixel, x, shown) in [(pixels[0], 60, "pattern fill"), (pixels[1], 80, "pattern fill of a symbol")] {
            assert_eq!(pixel, expected.pixel(x, 18), "{shown} on the {plate} plate");
        }
        if let Some(previous) = previous {
            assert_ne!(pixels[0], previous[0], "the pattern follows the selected plate");
            assert_ne!(pixels[1], previous[1], "the pattern in the symbol follows the selected plate");
        }
        previous = Some(pixels);
    }
}

/// A Warp on a placed document separates the geometry it draws in the same inks as the original.
#[test]
fn separations_preview_proofs_the_inks_in_warped_placed_art() {
    let _serial = serial();
    let mut file = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    file.layers.clear();
    let path = |id, rect, color| Arc::new(Node::path(NodeId(id), shapes::rectangle(rect), Appearance::basic(Paint::solid(color), Paint::None, 0.0)));
    let art = vec![
        path(1, Rect::new(0.0, 0.0, 18.0, 20.0), Color::cmyk(1.0, 0.0, 0.0, 0.0)),
        path(2, Rect::new(22.0, 0.0, 40.0, 20.0), Color::cmyk(0.0, 1.0, 0.0, 0.0)),
    ];
    let process = cmyk_host("warped-process-inks", (file, Node::group(NodeId(0), art), Rect::new(0.0, 0.0, 40.0, 20.0)));
    let spot = cmyk_host("warped-spot-ink", spot_page("Brand Ink"));
    for (original, plates) in [(&process, &["Cyan", "Magenta", "Black"][..]), (&spot, &["Brand Ink", "Black"][..])] {
        let mut d = original.clone();
        d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
            id: "warp.arc".into(),
            params: serde_json::json!({"bend": 10}),
            visible: true,
        });
        let (mut warped, mut plain) = (Renderer::new(), Renderer::new());
        for &plate in plates {
            let _reads = original.use_prepared_placed_reads();
            let proof = proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() };
            let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), progressive_placed: false, ..Default::default() };
            let expected = plain.render(original, 100, 100, Affine::IDENTITY, &opts);
            let drawn = warped.render(&d, 100, 100, Affine::IDENTITY, &opts);
            for x in [30, 70] {
                assert_eq!(drawn.pixel(x, 30), expected.pixel(x, 30), "sample {x} on the {plate} plate");
            }
        }
    }
}

#[test]
fn a_pathfinder_groups_bounds_contain_the_placed_box_before_its_file_is_read() {
    let _serial = serial();
    let mut d = doc_with("unread-add-bounds-1", b"unread add bounds");
    let placed = d.remove(NodeId(50)).unwrap();
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let path = Node::path(NodeId(81), shapes::rectangle(Rect::new(60.0, 20.0, 80.0, 40.0)), black);
    let mut group = Node::group(NodeId(80), vec![placed, Arc::new(path)]);
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    let placed_box = Rect::new(10.0, 10.0, 90.0, 50.0);
    let effect = crate::effect_bounds(&d.symbol_boxes(), &group);
    assert!(effect.is_some_and(|b| b.union(placed_box) == b), "the effect bounds contain the unread placed box: {effect:?}");
    let painted = crate::painted_bounds(&d, &group);
    assert!(painted.is_some_and(|b| b.union(placed_box) == b), "the painted bounds contain the unread placed box: {painted:?}");
}

/// The bounds an export crops to hold the brush art of a placed document, made with the file's own
/// brush, also in a symbol instance; brush art that the file's art is clipped to its artboard
/// without does not count.
#[test]
fn output_bounds_hold_the_brush_art_of_a_placed_document() {
    let _serial = serial();
    // The box is (10, 10)–(90, 50) at twice the file's size: the nib paints 20 pt left of x 10.
    let d = doc_with("nib-output", b"nib output");
    d.with_placed_art();
    let left = |d: &Document| encode::output_bounds(d).unwrap().x0;
    assert!((left(&d) + 10.0).abs() < 0.5, "{}", left(&d));
    assert!(encode::art_bounds(&d).unwrap().x0 > 8.0, "the plain 1 pt stroke");

    let mut held = d.clone();
    let placed = held.remove(NodeId(50)).unwrap();
    held.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: placed });
    let l = held.layers[0].id;
    let instance = Node::new(NodeId(82), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::translate((5.0, 0.0)) });
    held.insert(Some(l), 0, instance).unwrap();
    assert!((left(&held) + 5.0).abs() < 0.5, "{}", left(&held));

    let clipped = doc_with("nib-output-clipped", b"nib output clipped");
    clipped.with_placed_art();
    assert_eq!(encode::output_bounds(&clipped), encode::art_bounds(&clipped));
}

/// The Rasterize image of a symbol instance showing a placed file with another file placed in it
/// takes in the inner file's brush art once that file is read, in a renderer that measured the
/// image before then.
#[test]
fn a_rasterize_image_grows_once_a_file_placed_in_a_placed_file_is_read() {
    let _serial = serial();
    let mut d = doc_with("rasterize-outer", b"nested-extent nib");
    let bytes = d.images.get("rasterize-outer").unwrap().bytes.clone();
    let card = d.remove(NodeId(50)).unwrap();
    let NodeKind::PlacedDocument(p) = &card.kind else { panic!("a placed file") };
    let outer = vectorcraft_doc::placed_document::read(p, &bytes).expect("the outer file is read");
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: card.clone() });
    let mut instance = Node::new(NodeId(82), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::translate((20.0, 0.0)) });
    instance.appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params: serde_json::json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, instance).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: false, ..Default::default() };
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    let (inner, inner_bytes) = (&outer.art, outer.doc.images.get("inner-nib").unwrap().bytes.clone());
    let NodeKind::PlacedDocument(p) = &inner.kind else { panic!("a file placed in the file") };
    assert!(vectorcraft_doc::placed_document::read(p, &inner_bytes).is_some(), "the inner file is read");
    // The box starts at x 30, and the inner file's nib paints 20 pt left of it.
    assert_eq!(r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(20, 30), [0, 0, 0, 255]);
}

/// The brush art of a placed file's own symbols counts in the art that an effect or an envelope
/// makes of the placed document, with a brush that both documents have.
#[test]
fn output_bounds_hold_the_brush_art_of_a_placed_files_symbols_in_the_art_made_of_it() {
    let _serial = serial();
    for name in ["effect", "envelope"] {
        let mut d = doc_with(&format!("nib-symbol-{name}"), format!("nib-symbol {name}").as_bytes());
        let mut lib = vectorcraft_brush::library(&d);
        let brush = lib.iter_mut().find(|b| b.name == "3 pt. Round").unwrap();
        let vectorcraft_brush::BrushKind::Calligraphic(nib) = &mut brush.kind else { panic!("the 3 pt. Round brush") };
        nib.size = 20.0;
        vectorcraft_brush::store(&mut d, &lib);
        if name == "effect" {
            let moved = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 4}), visible: true };
            d.node_mut(NodeId(50)).unwrap().appearance.effects.push(moved);
        } else {
            let (placed, l) = (d.remove(NodeId(50)).unwrap(), d.layers[0].id);
            d.insert(Some(l), 0, envelope(placed, Default::default())).unwrap();
        }
        d.with_placed_art();
        // The box starts at x 10, and the nib paints at least 10 points left of it.
        let left = encode::output_bounds(&d).unwrap().x0;
        assert!(left < 1.0, "{name}: {left}");
    }
}

/// Two placed files that each hold a file under the same key, placed after the first 4,096
/// placements, are each measured by their own: the plain one, on the left, adds nothing.
#[test]
fn exhausted_brush_budget_distinguishes_nested_files_with_the_same_key() {
    let _serial = serial();
    let mut d = Document::new(200.0, 100.0);
    let rect = Node::path(NodeId(1), shapes::rectangle(Rect::new(100.0, 0.0, 110.0, 10.0)), Appearance::default());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Rectangle".into(), art: Arc::new(rect) });
    let inner = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Rectangle".into(), xf: Affine::IDENTITY });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nested".into(), art: Arc::new(inner) });
    // The nested instances consume the placement budget without drawing brush art.
    let instance = Arc::new(Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Nested".into(), xf: Affine::IDENTITY }));
    let mut children = vec![instance; 4096];
    let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
    for (key, bytes, x) in [("brushed-parent", b"nib".as_slice(), 100.0), ("plain-parent", b"plain".as_slice(), 0.0)] {
        let mut parent = Document::new(40.0, 20.0);
        let child = placed_node(4, "shared-child", 40.0, 20.0, Affine::IDENTITY);
        let NodeKind::PlacedDocument(p) = &child.kind else { panic!("a placed file") };
        parent.keep_placed_read(p, Arc::new(bytes.to_vec()), blue_page(p, bytes).unwrap());
        let outer = placed_node(5, key, 40.0, 20.0, Affine::translate((x, 0.0)));
        let NodeKind::PlacedDocument(p) = &outer.kind else { panic!("a placed file") };
        d.keep_placed_read(p, Arc::new(bytes.to_vec()), (parent, child, frame));
        children.push(Arc::new(outer));
    }
    let group = Node::group(NodeId(6), children);
    let _reads = d.use_prepared_placed_reads();
    let bounds = crate::fx::brush_art_bounds(&d.symbol_boxes(), &group).unwrap();
    assert!(bounds.x0 > 10.0 && bounds.x0 < 90.5, "only the file with brush art, 10 points left of x 100, counts: {bounds:?}");
}

/// A group whose Add effect unites a placed document whose file's art is clipped to its artboard,
/// as files are read: Add takes the art the clip hides, which draws below the box, also in a view
/// that shows only that art.
#[test]
fn a_group_uniting_a_placed_document_draws_the_art_its_file_clips_below_the_box_in_view() {
    let _serial = serial();
    // The box is (10, 10)–(90, 50), and the file's black art reaches down to (10, 50)–(30, 90).
    let mut d = doc_with("below-add-1", b"tall add clipped");
    let placed = d.remove(NodeId(50)).unwrap();
    let mut group = Node::group(NodeId(80), vec![placed]);
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    // Exporting the document as PDF, SVG or EPS reads the file.
    d.with_placed_art();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: false, ..Default::default() };
    // A view 55 points lower shows only the art below the box.
    let lower = Affine::translate((0.0, -55.0));
    let mut r = Renderer::new();
    let whole = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(whole.pixel(20, 70), [0, 0, 0, 255], "Add draws the file's art below the box");
    let fresh = Renderer::new().render(&d, 100, 100, lower, &opts);
    assert_eq!(fresh.pixel(20, 15), [0, 0, 0, 255], "a new renderer draws it in a view that shows only that art");
    assert!(r.render(&d, 100, 100, lower, &opts).pixels == fresh.pixels, "after a pan it draws as a new renderer draws it");
}

/// A renderer that drew a placed document before its file was read measures the art again once
/// it is read: a view that shows only the file's art below the box draws it as a new renderer
/// does, for a group whose Add effect unites the placed document or a symbol instance of it with
/// another object, and for a placed document with an Offset Path effect.
#[test]
fn a_renderer_measures_a_placed_documents_art_again_once_its_file_is_read() {
    let _serial = serial();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: false, ..Default::default() };
    // A view 55 points lower shows only the art below the box (10, 10)–(90, 50).
    let lower = Affine::translate((0.0, -55.0));
    for (i, (effect, symbol)) in [("pathfinder.add", false), ("pathfinder.add", true), ("path.offsetPath", false)].into_iter().enumerate() {
        let mut d = doc_with(&format!("read-later-{i}"), b"tall later clipped");
        if effect == "pathfinder.add" {
            let placed = d.remove(NodeId(50)).unwrap();
            let placed = if symbol {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: placed });
                Arc::new(Node::new(NodeId(82), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY }))
            } else {
                placed
            };
            let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            let other = Node::path(NodeId(81), shapes::rectangle(Rect::new(60.0, 20.0, 80.0, 40.0)), red);
            let mut group = Node::group(NodeId(80), vec![placed, Arc::new(other)]);
            group.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
            let l = d.layers[0].id;
            d.insert(Some(l), 0, group).unwrap();
        } else {
            let params = serde_json::json!({"offset": 30.0});
            d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
        }
        // The first frame is drawn before the file is read; exporting the document reads it.
        let mut r = Renderer::new();
        r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        d.with_placed_art();
        let fresh = Renderer::new().render(&d, 100, 100, lower, &opts);
        let what = if symbol { format!("{effect} on a symbol instance") } else { effect.to_string() };
        assert!(fresh.pixels.iter().any(|&p| p != 255), "{what}: a new renderer draws the file's art below the box");
        assert!(r.render(&d, 100, 100, lower, &opts).pixels == fresh.pixels, "{what}: the renderer draws it as a new renderer does");
    }
}

#[test]
fn artboard_bounds_refresh_a_transformed_pathfinder_layer_once_its_placed_file_is_read() {
    let _serial = serial();
    let mut d = doc_with("artboard-read-later-transform", b"tall artboard clipped");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 300}),
        visible: true,
    });
    // The unread box ends at y 350 after the move; the file's united art reaches y 390.
    let board = Rect::new(15.0, 365.0, 25.0, 385.0);
    let mut renderer = Renderer::new();
    assert!(renderer.art_bounds_on(&d, board).is_none(), "the unread placed box does not reach the artboard");
    d.with_placed_art();
    let fresh = crate::encode::art_bounds_on(&d, board);
    assert!(fresh.is_some(), "the file's art reaches the artboard once read");
    assert_eq!(renderer.art_bounds_on(&d, board), fresh, "the same renderer measures the newly read art");
}

/// A renderer that measured a line whose scatter brush shows a placed document measures its brush
/// art again once the file is read: the file's art reaches below the box.
#[test]
fn artboard_bounds_refresh_brush_art_once_its_placed_file_is_read() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let _serial = serial();
    let (key, bytes) = ("artboard-read-later-brush", b"tall artboard brush");
    let read = doc_with(key, bytes);
    let mut d = Document::new(100.0, 100.0);
    d.images.insert(key.into(), ImageBlob::new("application/json", bytes.to_vec()));
    let art = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::translate((-20.0, -10.0)));
    vectorcraft_brush::store(&mut d, &[Brush { name: "Cards".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    look.stroke_mut().unwrap().brush = Some("Cards".into());
    let line = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), look);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, line).unwrap();
    let board = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut renderer = Renderer::new();
    let unread = renderer.art_bounds_on(&d, board).unwrap();
    // Another document that places the same file reads it.
    read.with_placed_art();
    let fresh = crate::encode::art_bounds_on(&d, board).unwrap();
    assert!(fresh.y1 > unread.y1 + 10.0, "the file's art reaches below the box: {unread:?}, {fresh:?}");
    assert_eq!(renderer.art_bounds_on(&d, board), Some(fresh), "the same renderer measures the newly read brush art");
}

/// A renderer that measured a group whose Add effect unites a placed document measures it again
/// when a plug-in used in the file is installed: the plug-in turns the file's square into a
/// triangle that reaches below the box (10, 10)–(90, 50), and a view 60 points lower, which shows
/// only that triangle, draws it as a new renderer does.
#[test]
fn a_group_uniting_a_placed_document_is_measured_again_when_a_plugin_in_its_file_is_installed() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_plugins::wat as tpl;

    let _serial = serial();
    let _fonts = crate::tests_fontchange::fonts_steady();
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    let mut d = doc_with("pathfinder-plugin-reach-1", b"plugin pathfinder reach");
    let placed = d.remove(NodeId(50)).unwrap();
    let mut group = Node::group(NodeId(80), vec![placed]);
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    // Exporting the document as PDF, SVG or EPS reads the file.
    d.with_placed_art();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: false, ..Default::default() };
    let triangle = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(0.0, 150.0)], true));
    let output = serde_json::json!({"objects": [{"path": triangle}]}).to_string();
    let module = wat::parse_str(tpl::returning(&tpl::manifest(PLACED_PLUGIN, "effect", "{}"), &output)).unwrap();
    let lower = Affine::translate((0.0, -60.0));
    for _ in 0..5 {
        let mut r = Renderer::new();
        let before = vectorcraft_text::layout_inputs();
        let reads_before = vectorcraft_doc::placed_document::reads_revision();
        let _ = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        vectorcraft_plugins::registry::install_bytes(&module).unwrap();
        let pixels = r.render(&d, 100, 100, lower, &opts).pixels;
        let fresh = Renderer::new().render(&d, 100, 100, lower, &opts).pixels;
        assert!(vectorcraft_plugins::registry::remove(PLACED_PLUGIN), "the plug-in was installed");
        // A change of fonts or of the placed files read also drops the measurements.
        if before != vectorcraft_text::layout_inputs() || reads_before != vectorcraft_doc::placed_document::reads_revision() {
            continue;
        }
        assert!(fresh.iter().any(|&p| p != 255), "a new renderer draws the triangle below the box");
        assert!(pixels == fresh, "after the plug-in is installed the renderer draws the triangle as a new renderer does");
        return;
    }
    panic!("the fonts or the placed files read changed during all 5 attempts");
}

#[test]
fn placed_pathfinder_art_keeps_cached_effect_bounds_painted_only() {
    let _serial = serial();
    for (transformed, rasterized) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = doc_with(&format!("blank-result-cache-{transformed}-{rasterized}"), b"blank-result");
        if transformed {
            d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"moveV": 5, "copies": 1}),
                visible: true,
            });
        }
        if rasterized {
            d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
                id: "rasterize".into(),
                params: serde_json::json!({"background": "white"}),
                visible: true,
            });
        }
        let top = d.layers[0].children().unwrap()[0].clone();
        let mut renderer = Renderer::new();
        assert!(renderer.effect_bounds(&d.symbol_boxes(), &top).is_some(), "an unread placed file keeps fallback bounds");
        d.with_placed_art();
        let symbols = d.symbol_boxes();
        let expected = crate::effect_bounds(&symbols, &top);
        assert_eq!(expected.is_some_and(|b| b.x1 >= 90.0), rasterized, "only the white image preserves the blank source: {expected:?}");
        assert!(expected.is_some_and(|b| b.x1 >= 30.0), "the painted member remains included");
        renderer.bounds_of(&symbols, &top);
        assert_eq!(renderer.effect_bounds(&symbols, &top), expected, "cached output follows painted-only measurement");
        assert_eq!(renderer.effect_bounds(&symbols, &top), expected, "a repeated measurement stays painted only");
    }
}

/// A renderer's effect bounds of a group with a Drop Shadow holding a placed document with an
/// Offset Path effect, measured before and after the file is read, take in the file's art below
/// the box once it is read, as a new renderer measures it.
#[test]
fn standalone_effect_bounds_measure_a_placed_documents_art_again_once_its_file_is_read() {
    let _serial = serial();
    let mut d = doc_with("standalone-read-later-1", b"tall later clipped");
    let mut placed = Arc::unwrap_or_clone(d.remove(NodeId(50)).unwrap());
    let params = serde_json::json!({"offset": 30.0});
    placed.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
    let mut outer = Node::group(NodeId(81), vec![Arc::new(placed)]);
    outer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
        visible: true,
    });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, outer).unwrap();
    let outer = d.layers[0].children().unwrap()[0].clone();
    let mut r = Renderer::new();
    let before = r.effect_bounds(&d.symbol_boxes(), &outer);
    d.with_placed_art();
    let after = r.effect_bounds(&d.symbol_boxes(), &outer);
    assert_ne!(before, after, "standalone effect bounds change when the placed file is read");
    assert_eq!(after, Renderer::new().effect_bounds(&d.symbol_boxes(), &outer), "the bounds match a fresh measurement after the read");
    assert!(after.is_some_and(|b| b.y1 > 50.0), "the effect bounds reach below the placed box: {after:?}");
}

#[test]
fn on_screen_a_placed_document_shows_a_placeholder_then_its_bitmap() {
    let _serial = serial();
    let d = doc("progressive-1");
    let generation = placed_document::generation();
    let first = render(&d, true);
    let shown = &first.pixel(50, 30)[..3];
    assert!(shown == [0, 0, 255] || shown != [255, 255, 255], "a placeholder or the art: {shown:?}");
    settle();
    assert!(placed_document::generation() > generation || shown == [0, 0, 255], "a bitmap was made");
    let later = render(&d, true);
    let exact = render(&d, false);
    assert_eq!(&later.pixel(50, 30)[..3], &[0, 0, 255]);
    for (x, y) in [(12, 12), (50, 30), (88, 48), (95, 95), (5, 5)] {
        let (a, b) = (later.pixel(x, y), exact.pixel(x, y));
        // test-lint: allow all-unguarded a pixel is always four channels
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 24), "at ({x}, {y}): {a:?} vs {b:?}");
    }
}

/// A group with a whole-object effect drawn while its placed document showed a placeholder
/// filters its content again with the bitmap after a pan by whole pixels.
#[test]
fn a_ready_placed_bitmap_filters_the_whole_object_raster_again_after_a_pan() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut d = Document::new(100.0, 100.0);
    let key = "whole-object-preview-1";
    d.images.insert(key.into(), ImageBlob::new("application/json", b"blue whole-object preview".to_vec()));
    let white = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    let placed = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::translate((280.0, 170.0)) * Affine::scale(0.5));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(white), Arc::new(placed)]);
    group.appearance.effects =
        vec![vectorcraft_doc::Effect { id: "blur.radial".into(), params: serde_json::json!({"amount": 1, "quality": "draft"}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: true, ..Default::default() };
    let view = |dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(64.0) * Affine::translate((-290.0, -175.0));
    let gate = shut_gate();
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view(0.0), &opts);
    let image = &r.pixel_fx.values().next().unwrap().image;
    assert!(
        image.width() > 1280 && image.height() > 800 && f64::from(image.width()) < 200.0 * 64.0,
        "the group keeps a lower-resolution whole-object effect raster"
    );
    let placeholder = Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels;
    drop(gate);
    settle();
    let fresh = Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels;
    assert!(fresh != placeholder, "the ready placed bitmap changes the effect's pixels");
    let pixels = r.render(&d, 1280, 800, view(40.0), &opts).pixels;
    assert!(pixels == fresh, "a ready placed bitmap filters the content again after a whole-pixel pan");
}

/// A group with a whole-object effect that holds a placed document's placeholder filters its
/// content again when Overprint Preview turns on and the view pans by whole pixels before the
/// bitmap is ready.
#[test]
fn overprint_preview_filters_the_whole_object_raster_again_after_a_pan() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut d = Document::new(100.0, 100.0);
    let key = "later-outer-whole-object-overprint";
    d.images.insert(key.into(), ImageBlob::new("application/json", b"blue whole-object overprint preview".to_vec()));
    let white = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    let placed = Arc::new(placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::translate((280.0, 170.0)) * Affine::scale(0.5)));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(white), placed.clone()]);
    group.appearance.effects =
        vec![vectorcraft_doc::Effect { id: "blur.radial".into(), params: serde_json::json!({"amount": 1, "quality": "draft"}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: true, ..Default::default() };
    let view = |dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(64.0) * Affine::translate((-290.0, -175.0));
    let gate = shut_gate();
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view(0.0), &opts);
    let placeholder = Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels;
    assert!(placed_document::pending_for(key), "the bitmap is pending");
    wait_for_loader(key);
    parse_file(&d, &placed);
    let opts = RenderOptions { overprint_preview: true, ..opts };
    let fresh = Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels;
    assert!(fresh != placeholder, "Overprint Preview draws the placed art before its bitmap is ready");
    let pixels = r.render(&d, 1280, 800, view(40.0), &opts).pixels;
    assert!(pixels == fresh, "Overprint Preview filters the content again after a whole-pixel pan");
    drop(gate);
    settle();
}

/// A 100×100 document showing one placed file (`bytes` under `key`) in the box (10, 10)–(90, 50),
/// in a group with a Gaussian blur.
fn blurred_placed(key: &str, bytes: &[u8]) -> Document {
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut d = Document::new(100.0, 100.0);
    d.images.insert(key.into(), ImageBlob::new("application/json", bytes.to_vec()));
    let placed = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(placed)]);
    group.appearance.effects = vec![vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    d
}

/// A group with a whole-object effect whose only type is in a placed document filters its content
/// again when Highlight Substituted Fonts turns off and the view pans by whole pixels.
#[test]
fn turning_off_substitution_highlights_filters_a_placed_documents_raster_again_after_a_pan() {
    let _serial = serial();
    let _fonts = crate::tests_fontchange::fonts_steady();
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    let d = blurred_placed("whole-object-highlights-1", b"missing-type whole-object highlights");
    let on = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: false, highlight_substitutions: true, ..Default::default() };
    let off = RenderOptions { highlight_substituted_fonts: false, ..on.clone() };
    // The first lookup of the missing family catalogs the installed fonts, which changes the font
    // generation: a frame drawn first does that.
    Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &on);
    for _ in 0..5 {
        let mut r = Renderer::new();
        let before = vectorcraft_text::layout_inputs();
        let _ = r.render(&d, 100, 100, Affine::IDENTITY, &on);
        let view = Affine::translate((4.0, 0.0));
        let highlighted = Renderer::new().render(&d, 100, 100, view, &on).pixels;
        let pixels = r.render(&d, 100, 100, view, &off).pixels;
        let fresh = Renderer::new().render(&d, 100, 100, view, &off).pixels;
        if before != vectorcraft_text::layout_inputs() {
            continue;
        }
        assert!(fresh != highlighted, "the highlight shows on the placed type");
        assert!(pixels == fresh, "turning off the highlight filters the content again after a whole-pixel pan");
        return;
    }
    panic!("the fonts changed during all 5 placed document highlight attempts");
}

/// A group with a whole-object effect that holds a placed document filters its content again when
/// a plug-in used only in the placed art is installed and the view pans by whole pixels.
#[test]
fn installing_a_plugin_used_in_a_placed_document_filters_its_raster_again_after_a_pan() {
    let _serial = serial();
    let _fonts = crate::tests_fontchange::fonts_steady();
    let d = blurred_placed("whole-object-plugin-1", b"plugin whole-object");
    installing_the_placed_plugin_filters_again(&d, "a placed document");
}

/// A group with a whole-object effect that shows a symbol whose art holds a placed document filters
/// its content again when a plug-in used only in the placed art is installed and the view pans by
/// whole pixels.
#[test]
fn installing_a_plugin_used_in_a_placed_document_in_symbol_art_filters_its_raster_again_after_a_pan() {
    let _serial = serial();
    let _fonts = crate::tests_fontchange::fonts_steady();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let key = "whole-object-plugin-symbol-1";
    let mut d = Document::new(100.0, 100.0);
    d.images.insert(key.into(), ImageBlob::new("application/json", b"plugin whole-object symbol".to_vec()));
    let placed = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::scale(2.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: Arc::new(placed) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::translate((10.0, 10.0)) });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
    group.appearance.effects = vec![vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    installing_the_placed_plugin_filters_again(&d, "a placed document in symbol art");
}

/// A stroke with a whole-object effect whose scatter brush shows a placed document filters its
/// content again when a plug-in used only in the placed art is installed and the view pans by
/// whole pixels.
#[test]
fn installing_a_plugin_used_in_a_placed_document_in_brush_art_filters_its_raster_again_after_a_pan() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};

    let _serial = serial();
    let _fonts = crate::tests_fontchange::fonts_steady();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let key = "whole-object-plugin-brush-1";
    let mut d = Document::new(100.0, 100.0);
    d.images.insert(key.into(), ImageBlob::new("application/json", b"plugin whole-object brush".to_vec()));
    let art = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::translate((-20.0, -10.0)));
    vectorcraft_brush::store(
        &mut d,
        &[Brush { name: "Cards".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) }],
    );
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    if let Some(s) = appearance.stroke_mut() {
        s.brush = Some("Cards".into());
    }
    let mut n = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), appearance);
    n.appearance.effects = vec![vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    installing_the_placed_plugin_filters_again(&d, "a placed document in brush art");
}

/// The files drawing shows are read, one in the art of a brush included; a hidden object's is not.
#[test]
fn read_drawn_files_reads_the_files_of_brush_art_and_leaves_out_hidden_ones() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let (brushed, hidden) = ("read-drawn-files-brush", "read-drawn-files-hidden");
    let mut d = Document::new(100.0, 100.0);
    for key in [brushed, hidden] {
        d.images.insert(key.into(), ImageBlob::new("application/json", key.as_bytes().to_vec()));
    }
    let art = placed_node(d.alloc_id().0, brushed, 40.0, 20.0, Affine::IDENTITY);
    vectorcraft_brush::store(&mut d, &[Brush { name: "Cards".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    appearance.stroke_mut().unwrap().brush = Some("Cards".into());
    let line = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), appearance);
    let mut unseen = placed_node(d.alloc_id().0, hidden, 40.0, 20.0, Affine::IDENTITY);
    unseen.visible = false;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, line).unwrap();
    d.insert(Some(l), 0, unseen).unwrap();

    let read = |key: &str| {
        let NodeKind::PlacedDocument(p) = placed_node(0, key, 40.0, 20.0, Affine::IDENTITY).kind else { panic!("a placed document") };
        vectorcraft_doc::placed_document::read_cached(&p).is_some()
    };
    assert!(!read(brushed) && !read(hidden), "nothing is read yet");
    placed_document::read_drawn_files(&d);
    assert!(read(brushed), "the brush draws it");
    assert!(!read(hidden), "nothing draws it");
}

/// A document that shows more files than stay read is measured with all of them read: the brush art of the
/// first file and of the last one both count, also when it is measured again.
#[test]
fn output_is_measured_with_every_file_read_past_the_limit() {
    let _serial = serial();
    const SIZE: usize = 4 << 20;
    const FILES: usize = 72;
    let brushed = || {
        let mut bytes = b"nib measured with many".to_vec();
        bytes.resize(SIZE, b' ');
        bytes
    };
    // Its box is (10, 10)–(90, 50), and its nib paints 20 pt left of x 10.
    let mut d = doc_with("nib-many-first", &brushed());
    let l = d.layers[0].id;
    let id = |i: usize| 100 + u64::try_from(i).unwrap();
    for i in 1..FILES {
        let last = i + 1 == FILES;
        let key = format!("nib-many-{i}");
        d.images.insert(key.clone(), ImageBlob::new("application/json", if last { brushed() } else { vec![0; SIZE] }));
        // The last one is mirrored in the same box.
        let xf = if last { Affine::new([-2.0, 0.0, 0.0, 2.0, 90.0, 10.0]) } else { Affine::translate((10.0, 10.0)) * Affine::scale(2.0) };
        d.insert(Some(l), i, placed_node(id(i), &key, 40.0, 20.0, xf)).unwrap();
    }
    for time in ["first", "again"] {
        let b = encode::read_output_bounds(&d).unwrap();
        assert!(b.x0 < -5.0 && b.x1 > 105.0, "measured {time}: {b:?}");
    }
}

/// The brush art of a placed file in a hidden layer paints over the orange on the layer below: with
/// its own blend mode it is a layer of its own in the first PSD, before anything read the file.
#[test]
fn a_psd_splits_out_the_blending_brush_art_of_a_file_in_a_hidden_layer_not_read_yet() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let key = "psd-hidden-nib";
    let mut d = Document::new(100.0, 60.0);
    d.images.insert(key.into(), ImageBlob::new("application/json", b"nib hidden".to_vec()));
    let orange = Appearance::basic(Paint::solid(Color::rgb8(255, 128, 0)), Paint::None, 0.0);
    let below = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 60.0)), orange);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, below).unwrap();
    // The 20 pt nib on the left edge of the file, at x 57, paints to x 47.
    let mut placed = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::translate((57.0, 20.0)));
    placed.blend = vectorcraft_color::BlendMode::Multiply;
    let mut shading = Node::layer(d.alloc_id(), "Shading", vectorcraft_doc::LayerColor::Preset(1));
    shading.visible = false;
    shading.children_mut().unwrap().push(Arc::new(placed));
    d.layers.push(Arc::new(shading));

    let psd = encode::psd::PsdOptions { hidden_layers: true, embed_icc: false, ..Default::default() };
    let opts = encode::RasterExportOptions { psd, ..Default::default() };
    let (file, report) = Renderer::new().export_psd(&d, Rect::new(0.0, 0.0, 100.0, 60.0), &opts).unwrap();
    assert!(file.windows(8).any(|w| w == b"8BIMmul "), "no layer multiplies");
    assert!(report.lost.is_empty(), "{:?}", report.lost);
}

/// A placed file that shows one file twice, first through a link it can't be read by: the second link
/// is tried too.
#[test]
fn read_drawn_files_tries_each_link_to_a_nested_file() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let (outer, nested) = ("read-drawn-files-outer", "read-drawn-files-links");
    let broken = placed_node(2, nested, 40.0, 20.0, Affine::IDENTITY);
    let mut moved = placed_node(3, nested, 40.0, 20.0, Affine::IDENTITY);
    let NodeKind::PlacedDocument(p) = &mut moved.kind else { panic!("a placed document") };
    p.link.path = "/art/moved.vectorcraft".into();
    let p = p.clone();
    let mut file = Document::new(40.0, 20.0);
    file.images.insert(nested.into(), preview_only_doc(nested).images[nested].clone());
    let art = Node::group(NodeId(4), vec![Arc::new(broken), Arc::new(moved)]);

    let mut d = doc_with(outer, b"outer");
    let bytes = d.images[outer].bytes.clone();
    let NodeKind::PlacedDocument(shown) = placed_node(50, outer, 40.0, 20.0, Affine::IDENTITY).kind else { panic!("a placed document") };
    d.keep_placed_read(&shown, bytes, (file, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
    let _reads = d.use_prepared_placed_reads();
    assert!(vectorcraft_doc::placed_document::read_cached(&p).is_none(), "nothing is read yet");
    placed_document::read_drawn_files(&d);
    assert!(vectorcraft_doc::placed_document::read_cached(&p).is_some(), "the link that works is not tried");
}

/// Files in the art of brushes that only a hidden path, a path in a hidden group or one in a template
/// layer draws with are not read, nor is a hidden object's file in the art of a brush that is drawn.
#[test]
fn read_drawn_files_leaves_out_the_brush_art_that_drawing_does_not_show() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let uses = ["shown", "hidden-path", "hidden-group", "template-layer", "hidden-blend-key"];
    let key = |name: &str| format!("read-drawn-files-unseen-{name}");
    let mut d = Document::new(100.0, 100.0);
    for name in uses.iter().chain(&["hidden-in-brush", "in-disabled-mask"]) {
        d.images.insert(key(name), ImageBlob::new("application/json", key(name).into_bytes()));
    }
    let brushes = uses.map(|name| {
        let mut art = placed_node(d.alloc_id().0, &key(name), 40.0, 20.0, Affine::IDENTITY);
        if name == "shown" {
            let mut unseen = placed_node(d.alloc_id().0, &key("hidden-in-brush"), 40.0, 20.0, Affine::IDENTITY);
            unseen.visible = false;
            art = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(unseen)]);
            // A brush draws its art whether or not the art itself is hidden.
            art.visible = false;
        }
        Brush { name: name.into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }
    });
    vectorcraft_brush::store(&mut d, &brushes);
    let [shown, mut hidden, in_group, in_template, mut key_path] = uses.map(|name| {
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        appearance.stroke_mut().unwrap().brush = Some(name.into());
        Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), appearance)
    });
    hidden.visible = false;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(in_group)]);
    group.visible = false;
    let mut sublayer = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(1));
    let NodeKind::Layer { template, children, .. } = &mut sublayer.kind else { panic!("a layer") };
    *template = true;
    children.push(Arc::new(in_template));
    key_path.visible = false;
    let black = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    let mut other_key = Node::path(d.alloc_id(), shapes::line((20.0, 80.0).into(), (80.0, 80.0).into()), black);
    let mask_art = placed_node(d.alloc_id().0, &key("in-disabled-mask"), 40.0, 20.0, Affine::IDENTITY);
    let mask = vectorcraft_doc::OpacityMask { disabled: true, ..vectorcraft_doc::OpacityMask::new(mask_art, true) };
    other_key.extras_mut().mask = Some(Box::new(mask));
    let keys = vec![Arc::new(key_path), Arc::new(other_key)];
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Default::default() });
    let l = d.layers[0].id;
    for n in [shown, hidden, group, sublayer, blend] {
        d.insert(Some(l), 0, n).unwrap();
    }

    placed_document::read_drawn_files(&d);
    let read = |name: &str| {
        let NodeKind::PlacedDocument(p) = placed_node(0, &key(name), 40.0, 20.0, Affine::IDENTITY).kind else { panic!("a placed document") };
        vectorcraft_doc::placed_document::read_cached(&p).is_some()
    };
    assert!(read("shown"), "the brush of a visible path draws it");
    assert!(read("hidden-blend-key"), "the steps of a blend draw the brush of its hidden key");
    for name in ["hidden-path", "hidden-group", "template-layer", "hidden-in-brush", "in-disabled-mask"] {
        assert!(!read(name), "nothing draws {name}");
    }
}

/// A hidden placed file counts for the size of the art in a group with a Transform effect, whose
/// reference box holds all its members, and in the art of a brush drawn with, and not in a plain
/// group or a hidden one. The crop of an export counts them all.
#[test]
fn hidden_placed_files_are_measured_where_a_geometry_effect_counts_them() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let mut d = Document::new(100.0, 100.0);
    let mut unseen_art = placed_node(d.alloc_id().0, "in-brush", 40.0, 20.0, Affine::IDENTITY);
    unseen_art.visible = false;
    let art = Node::group(d.alloc_id(), vec![Arc::new(unseen_art)]);
    vectorcraft_brush::store(&mut d, &[Brush { name: "Nib".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    appearance.stroke_mut().unwrap().brush = Some("Nib".into());
    let brushed = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), appearance);
    let names = ["shown", "in-plain-group", "in-transformed-group", "in-hidden-group"];
    let [shown, plain, mut transformed, mut unseen] = names.map(|name| {
        let mut n = placed_node(d.alloc_id().0, name, 40.0, 20.0, Affine::IDENTITY);
        n.visible = name == "shown";
        Node::group(d.alloc_id(), vec![Arc::new(n)])
    });
    let double = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 200, "scaleV": 200}), visible: true };
    transformed.appearance.effects.push(double.clone());
    unseen.appearance.effects.push(double);
    unseen.visible = false;
    let l = d.layers[0].id;
    for n in [shown, plain, transformed, unseen, brushed] {
        d.insert(Some(l), 0, n).unwrap();
    }
    let sorted = |keys: std::collections::HashSet<String>| {
        let mut keys: Vec<String> = keys.into_iter().collect();
        keys.sort_unstable();
        keys
    };
    assert_eq!(sorted(encode::measured_placed_keys(&d)), ["in-brush", "in-transformed-group", "shown"]);
    assert_eq!(sorted(encode::held_placed_keys(&d)), ["in-brush", "in-hidden-group", "in-plain-group", "in-transformed-group", "shown"]);
}

/// A path with a whole-object effect filled with a pattern whose art is a placed document filters
/// its content again when a plug-in used only in the placed art is installed and the view pans by
/// whole pixels.
#[test]
fn installing_a_plugin_used_in_a_placed_document_in_pattern_art_filters_its_raster_again_after_a_pan() {
    let _serial = serial();
    let _fonts = crate::tests_fontchange::fonts_steady();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let key = "whole-object-plugin-pattern-1";
    let mut d = Document::new(100.0, 100.0);
    d.images.insert(key.into(), ImageBlob::new("application/json", b"plugin whole-object pattern".to_vec()));
    let art = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::IDENTITY);
    let mut def = vectorcraft_doc::pattern::PatternDef::new("Cards", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 50.0, 30.0);
    d.patterns.push(def);
    let fill = vectorcraft_doc::pattern::pattern_paint("Cards");
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), Appearance::basic(fill, Paint::None, 0.0));
    n.appearance.effects = vec![vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    installing_the_placed_plugin_filters_again(&d, "a placed document in pattern art");
}

/// Draws `d` (100×100), whose only plug-in effect is [`PLACED_PLUGIN`] in the art of a placed
/// document it shows somewhere (`what`), installs that plug-in and draws it again after a 4 px pan
/// with the same renderer. Checks that the plug-in changes the pixels and that the renderer draws
/// what a new renderer draws.
fn installing_the_placed_plugin_filters_again(d: &Document, what: &str) {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_plugins::wat as tpl;

    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: false, ..Default::default() };
    let triangle = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(0.0, 20.0)], true));
    let output = serde_json::json!({"objects": [{"path": triangle}]}).to_string();
    let module = wat::parse_str(tpl::returning(&tpl::manifest(PLACED_PLUGIN, "effect", "{}"), &output)).unwrap();
    for _ in 0..5 {
        let mut r = Renderer::new();
        let before = vectorcraft_text::layout_inputs();
        let _ = r.render(d, 100, 100, Affine::IDENTITY, &opts);
        let view = Affine::translate((4.0, 0.0));
        let without = Renderer::new().render(d, 100, 100, view, &opts).pixels;
        vectorcraft_plugins::registry::install_bytes(&module).unwrap();
        let pixels = r.render(d, 100, 100, view, &opts).pixels;
        let fresh = Renderer::new().render(d, 100, 100, view, &opts).pixels;
        assert!(vectorcraft_plugins::registry::remove(PLACED_PLUGIN), "the plug-in was installed");
        if before != vectorcraft_text::layout_inputs() {
            continue;
        }
        assert!(fresh != without, "the plug-in changes {what} through the effect");
        assert!(pixels == fresh, "installing the plug-in used in {what} filters the content again after a whole-pixel pan");
        return;
    }
    panic!("the fonts changed during all 5 attempts with {what}");
}

/// A group with a whole-object effect that holds only an ordinary image keeps its raster after a
/// placed document's bitmap in another document is ready and the view pans by whole pixels.
#[test]
fn an_ordinary_image_keeps_its_whole_object_raster_when_a_placed_bitmap_elsewhere_is_ready() {
    let _serial = serial();
    let elsewhere = doc("ordinary-image-unrelated-preview-1");
    let mut d = Document::new(100.0, 100.0);
    let raw = [0u8, 0, 255, 255].repeat(40 * 20);
    let blue = craft_image_codecs::Image::from_raw(40, 20, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).unwrap();
    let png = craft_image_codecs::encode(&blue, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let key = "whole-object-ordinary-image-1";
    d.images.insert(key.into(), ImageBlob::new("image/png", png.to_vec()));
    let image = vectorcraft_doc::ImageObject {
        key: key.into(),
        width: 40,
        height: 20,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(2.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(image)]);
    group.appearance.effects =
        vec![vectorcraft_doc::Effect { id: "blur.radial".into(), params: serde_json::json!({"amount": 1, "quality": "draft"}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: true, ..Default::default() };
    let gate = shut_gate();
    let mut r = Renderer::new();
    let _ = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    let kept = r.pixel_fx.values().next().unwrap().image.clone();
    let _ = r.render(&d, 100, 100, Affine::translate((8.0, 0.0)), &opts);
    assert!(Arc::ptr_eq(&kept, &r.pixel_fx.values().next().unwrap().image), "a whole-pixel pan keeps the ordinary image's effect raster");
    let generation = placed_document::generation();
    render(&elsewhere, true);
    assert!(placed_document::pending_for("ordinary-image-unrelated-preview-1"), "the unrelated placed bitmap waits for the gate");
    drop(gate);
    settle();
    assert!(placed_document::generation() > generation, "the unrelated placed bitmap becomes ready");
    let _ = r.render(&d, 100, 100, Affine::translate((16.0, 0.0)), &opts);
    assert!(
        Arc::ptr_eq(&kept, &r.pixel_fx.values().next().unwrap().image),
        "an unrelated ready placed bitmap preserves the ordinary image's effect raster after a whole-pixel pan"
    );
}

/// A duplicate request while a bitmap is being made leaves it made once when its inputs stay
/// current, queues no new job, and stops being pending after the make.
#[test]
fn a_duplicate_bitmap_request_with_unchanged_inputs_makes_it_once() {
    let _serial = serial();
    settle();
    let d = doc("inline-retry-1");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let Some(blob) = d.images.get("inline-retry-1") else { panic!("the file's bytes") };
    let during = d.clone();
    let generation = placed_document::generation();
    placed_document::make_here(
        p,
        blob.clone(),
        2.0,
        Box::new(move |make| {
            render(&during, true);
            assert!(placed_document::pending_for("inline-retry-1"), "the first make is still pending");
            make();
        }),
    );
    assert_eq!(placed_document::generation(), generation.wrapping_add(1), "the duplicate request makes the bitmap once");
    assert_eq!(placed_document::scheduled("inline-retry-1"), 0, "the pending request queues no job");
    assert!(!placed_document::pending_for("inline-retry-1"), "the make finishes before the job stops being pending");
}

/// A bitmap made without the memory for the inks of a CMYK image in its file lacks the image and is
/// out of date: the next frame asks for it again, and it shows the image once there is memory. The
/// screen isn't told of one that comes out the same again, so it doesn't draw over and over. A frame
/// that draws it counts the image as left out, so a raster kept with it is drawn again too.
#[test]
fn a_bitmap_without_the_memory_for_an_images_inks_is_made_again() {
    let _serial = serial();
    settle();
    forget_red_inks();
    let d = doc_with("no-inks-1", b"red-inks bitmap");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let make = |scope| placed_document::make_here(p, d.images["no-inks-1"].clone(), 2.0, scope);
    let generation = placed_document::generation();
    let state = || (placed_document::scheduled("no-inks-1"), placed_document::generation().wrapping_sub(generation));
    make(Box::new(|make| vectorcraft_doc::cmyk::with_image_room(1, make)));
    assert_eq!(state(), (0, 1), "a bitmap was made");
    let during = d.clone();
    make(Box::new(move |make| {
        // The bitmap is pending, so this frame only draws the one made before.
        let before = decode_failures();
        assert_eq!(&render(&during, true).pixel(30, 30)[..3], &[0, 0, 255], "the page without the image");
        assert!(DecodeFailures::since(before).no_memory_for_inks(), "the frame lacks the image");
        vectorcraft_doc::cmyk::with_image_room(1, make);
    }));
    assert_eq!(state(), (0, 1), "the same bitmap again");
    placed_document::make_here_for("no-inks-1");
    let [r, g, b, _] = render(&d, true).pixel(30, 30);
    assert!(r > 150 && g < 100 && b < 100, "the image is drawn: {r} {g} {b}");
    assert_eq!(state(), (1, 2), "the frame asked for a new bitmap");
    render(&d, true);
    assert_eq!(state(), (1, 2), "the bitmap is up to date");
}

/// A frame that shows another zoom step's bitmap while its own is made counts an image missing from
/// the one it shows, not from the one it asked for.
#[test]
fn a_stand_in_bitmap_without_an_images_inks_counts_as_lacking_it() {
    let _serial = serial();
    settle();
    forget_red_inks();
    let d = doc_with("no-inks-stand-in-1", b"red-inks stand-in");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let make = |step, scope| placed_document::make_here(p, d.images["no-inks-stand-in-1"].clone(), step, scope);
    make(4.0, Box::new(|make| vectorcraft_doc::cmyk::with_image_room(1, make)));
    let during = d.clone();
    // The frame draws at step 2, whose bitmap is pending.
    make(
        2.0,
        Box::new(move |make| {
            let before = decode_failures();
            assert_eq!(&render(&during, true).pixel(30, 30)[..3], &[0, 0, 255], "step 4's bitmap, without the image");
            assert!(DecodeFailures::since(before).no_memory_for_inks(), "the frame lacks the image");
            make();
        }),
    );
    let before = decode_failures();
    let [r, g, b, _] = render(&d, true).pixel(30, 30);
    assert!(r > 150 && g < 100 && b < 100, "the image is drawn: {r} {g} {b}");
    assert!(!DecodeFailures::since(before).no_memory_for_inks(), "step 4's bitmap isn't shown");
}

/// Where no worker makes the bitmap, the frame that asks for it makes it on its own thread. An image
/// missing from that bitmap isn't counted in the frame, which shows another zoom step's bitmap with
/// the image.
#[test]
fn a_bitmap_made_in_the_frame_without_an_images_inks_is_not_counted_in_the_one_shown() {
    let _serial = serial();
    settle();
    forget_red_inks();
    let key = "no-inks-in-frame-1";
    let d = doc_with(key, b"red-inks in the frame");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    placed_document::make_here(p, d.images[key].clone(), 4.0, Box::new(|make| make()));
    // The decoded image would let the frame's bitmap draw it without reading its inks.
    forget_red_inks();
    placed_document::make_here_for(key);
    let generation = placed_document::generation();
    let before = decode_failures();
    let [r, g, b, _] = vectorcraft_doc::cmyk::with_image_room(1, || render(&d, true)).pixel(30, 30);
    assert!(r > 150 && g < 100 && b < 100, "step 4's bitmap, with the image: {r} {g} {b}");
    assert_eq!(decode_failures(), before, "the bitmap shown lacks no image");
    assert_eq!((placed_document::scheduled(key), placed_document::generation().wrapping_sub(generation)), (1, 1), "the frame made its own");
    render(&d, true);
    assert_eq!(placed_document::scheduled(key), 2, "the one it made lacks the image, so it is made again");
}

/// Another zoom step's bitmap that lacks an image isn't counted once the frame's own can't be made:
/// nothing would make either again, so the screen would draw over and over.
#[test]
fn a_stand_in_bitmap_without_an_images_inks_settles_when_no_other_can_be_made() {
    let _serial = serial();
    settle();
    forget_red_inks();
    let d = doc_with("no-inks-stand-in-2", b"red-inks failed stand-in");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let make = |step, scope| placed_document::make_here(p, d.images["no-inks-stand-in-2"].clone(), step, scope);
    make(4.0, Box::new(|make| vectorcraft_doc::cmyk::with_image_room(1, make)));
    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(2.0, Box::new(|_| panic!("the job fails")))));
    assert!(made.is_err() && placed_document::failed_for("no-inks-stand-in-2"));
    let before = decode_failures();
    assert_eq!(&render(&d, true).pixel(30, 30)[..3], &[0, 0, 255], "step 4's bitmap, without the image");
    assert!(!DecodeFailures::since(before).no_memory_for_inks(), "the frame isn't drawn again for nothing");
}

/// A bitmap asked for again after its drawn inputs become stale is made again before it stops
/// being pending, queues no new job, and keeps the art drawn with the current plug-in.
#[test]
fn a_bitmap_out_of_date_when_made_and_asked_for_meanwhile_is_made_again() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_plugins::wat as tpl;

    let _serial = serial();
    settle();
    // Another test's install or removal would make the bitmap stale once more, or not stale.
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    let d = doc_with("inline-stale-retry-1", b"plugin stale retry");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let Some(blob) = d.images.get("inline-stale-retry-1") else { panic!("the file's bytes") };
    let triangle = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(0.0, 20.0)], true));
    let output = serde_json::json!({"objects": [{"path": triangle}]}).to_string();
    let module = wat::parse_str(tpl::returning(&tpl::manifest(PLACED_PLUGIN, "effect", "{}"), &output)).unwrap();
    let during = d.clone();
    let generation = placed_document::generation();
    placed_document::make_here(
        p,
        blob.clone(),
        2.0,
        Box::new(move |make| {
            placed_document::after_draw(move || {
                vectorcraft_plugins::registry::install_bytes(&module).unwrap();
                render(&during, true);
                assert!(placed_document::pending_for("inline-stale-retry-1"), "the first make is still pending");
            });
            make();
        }),
    );
    let made_generation = placed_document::generation();
    let pending = placed_document::pending_for("inline-stale-retry-1");
    // (40, 40) is inside the original square, past the installed triangle's long side.
    let kept = render(&d, true).pixel(40, 40)[..3].to_vec();
    let scheduled = placed_document::scheduled("inline-stale-retry-1");
    let was_installed = vectorcraft_plugins::registry::remove(PLACED_PLUGIN);
    assert!(was_installed, "the plug-in was installed");
    assert_eq!(made_generation, generation.wrapping_add(2), "the stale bitmap is made again before the job finishes");
    assert_eq!(scheduled, 0, "the pending request and the current bitmap queue no job");
    assert!(!pending, "both makes finish before the job stops being pending");
    let near = |a: u8, b: u8| a.abs_diff(b) <= 24;
    assert!(near(kept[0], 0) && near(kept[1], 0) && near(kept[2], 255), "the kept bitmap draws the installed triangle: {kept:?}");
}

#[test]
fn a_bitmap_that_panics_while_made_on_the_drawing_thread_stops_being_pending() {
    let _serial = serial();
    let d = doc("inline-panic-1");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let Some(blob) = d.images.get("inline-panic-1") else { panic!("the file's bytes") };
    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        placed_document::make_here(p, blob.clone(), 1.0, Box::new(|_| panic!("the job fails")));
    }));
    assert!(made.is_err(), "the panic reaches the caller");
    assert!(!placed_document::pending_for("inline-panic-1"), "nothing waits for the bitmap");
    assert!(placed_document::failed_for("inline-panic-1"), "and it is not asked for again");
    settle();
}

#[test]
fn copies_of_one_placed_document_share_its_bitmap() {
    let _serial = serial();
    let mut d = doc("shared-1");
    let n = d.node(NodeId(50)).unwrap().clone();
    let l = d.layers[0].id;
    let mut copy = n.clone();
    copy.id = NodeId(51);
    copy.transform(Affine::translate((0.0, 45.0)), false);
    d.insert(Some(l), 1, copy).unwrap();
    render(&d, true);
    settle();
    let r = render(&d, true);
    assert!(!placed_document::pending_for("shared-1"), "nothing more to make");
    assert_eq!(&r.pixel(50, 30)[..3], &[0, 0, 255]);
    assert_eq!(&r.pixel(50, 75)[..3], &[0, 0, 255]);
}

/// Nine files on screen, each drawn from a 4096 × 4096 bitmap (576 MiB together, past the 512 MiB
/// the bitmaps keep): once made, the next frames draw all nine and ask for none again.
#[test]
fn nine_large_bitmaps_on_screen_are_not_made_again() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let keys: Vec<String> = (0..9).map(|i| format!("nine-{i}")).collect();
    for (i, key) in keys.iter().enumerate() {
        d.images.insert(key.clone(), ImageBlob::new("application/json", format!("{{\"doc\": \"{key}\"}}").into_bytes()));
        // A 1 × 1 point box at 4096 pixels a point: a 4096-pixel bitmap.
        d.insert(Some(l), i, placed_node(100 + i as u64, key, 1.0, 1.0, Affine::translate((i as f64 * 0.001, 0.0)))).unwrap();
    }
    let (view, opts) = (Affine::scale(4096.0), RenderOptions { progressive_placed: true, ..Default::default() });
    let mut r = Renderer::new();
    r.render(&d, 32, 32, view, &opts);
    settle();
    let asked = || keys.iter().map(|k| placed_document::scheduled(k)).collect::<Vec<_>>();
    assert_eq!(asked(), vec![1; 9], "each asked for once");
    for frame in 1..=2 {
        let shown = r.render(&d, 32, 32, view, &opts);
        assert_eq!(asked(), vec![1; 9], "frame {frame} asks for none again");
        assert_eq!(&shown.pixel(16, 16)[..3], &[0, 0, 255], "frame {frame} draws the art");
    }
}

/// An 80×40 pixel preview of one color, as fine as the box of [`doc_with`] is drawn, with nothing
/// else stored of the file.
fn fine_preview(px: [u8; 4]) -> ImageBlob {
    let pixels =
        craft_image_codecs::Image::from_raw(80, 40, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, px.repeat(80 * 40))
            .expect("an 80×40 image");
    let png = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).expect("a PNG");
    let mut blob = ImageBlob::new("image/png", png.to_vec());
    blob.proxy = Some(blob.bytes.clone());
    blob
}

/// Two documents that store other previews of one file each show their own on screen.
#[test]
fn on_screen_each_document_shows_its_own_preview_of_a_file() {
    let _serial = serial();
    let key = "own-previews";
    for color in [[255, 0, 0, 255], [0, 200, 0, 255], [255, 0, 0, 255]] {
        let mut d = doc_with(key, b"own previews");
        d.images.insert(key.into(), fine_preview(color));
        render(&d, true);
        settle();
        assert_eq!(render(&d, true).pixel(50, 30), color);
    }
    assert_eq!(placed_document::scheduled(key), 2, "a bitmap for each preview");
}

/// A saved preview stands for its file in the color settings it was made with. In others the file is
/// read again, though the preview is fine enough, and the preview shows when it can't be.
#[test]
fn on_screen_a_file_is_read_again_when_its_preview_shows_other_color_settings() {
    use vectorcraft_color::cms;
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let settings = [cms::GENERIC_CMYK, cms::DEVICE_CMYK]
        .map(|cmyk| Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap()));
    let red = [255, 0, 0, 255];
    // Both have equal previews: what is known of one is not known of the other file's.
    for (key, other) in [("later-colors", [0, 0, 255, 255]), ("later-missing-colors", red)] {
        let mut d = doc_with(key, b"later colors");
        let blob = fine_preview(red);
        d.images.insert(key.into(), blob.clone());
        placed_document::note_preview_colors(key, &blob.bytes, &settings[0]);
        let shown = |cms: &Arc<cms::Cms>| {
            cms::with_active(cms.clone(), || {
                render(&d, true);
                settle();
                render(&d, true).pixel(50, 30)
            })
        };
        let before = later_reads(key).len();
        let first = shown(&settings[0]);
        assert_eq!(first, red, "{key}: the preview");
        assert_eq!(later_reads(key).len(), before, "{key}: not read for it");
        let second = shown(&settings[1]);
        assert!(later_reads(key).len() > before, "{key}: read in the other settings");
        assert_eq!(second, other, "{key}: what shows then");
    }
}

/// A PNG or JPEG preview records which black it shows without changing its pixels.
#[test]
fn the_file_of_a_preview_records_its_black() {
    use crate::encode::{png, web};
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, decode, encode};

    let image = Image::from_raw(16, 16, ChannelLayout::Rgb, SampleType::U8, [200, 30, 90].repeat(16 * 16)).unwrap();
    for format in [Format::Png, Format::Jpeg] {
        let file = encode(&image, format, &EncodeOptions::default()).unwrap();
        assert_eq!(placed_document::preview_black(&file), None, "{format:?}");
        for (rich, mark) in [(false, "VectorCraft accurate black"), (true, "VectorCraft rich black")] {
            let recorded = placed_document::with_black(file.clone(), rich);
            assert_eq!(placed_document::preview_black(&recorded), Some(rich), "{format:?}");
            assert!(decode(&recorded).unwrap().to_rgba8() == decode(&file).unwrap().to_rgba8(), "{format:?}");

            let start = recorded.windows(mark.len()).position(|part| part == mark.as_bytes()).unwrap();
            let end = start + mark.len() + if format == Format::Png { 4 } else { 0 };
            for len in 0..recorded.len() {
                assert_eq!(placed_document::preview_black(&recorded[..len]), (len >= end).then_some(rich), "{format:?}, {len} bytes");
            }

            let twice = placed_document::with_black(recorded.clone(), !rich);
            assert_eq!(placed_document::preview_black(&twice), Some(!rich), "{format:?}, marked twice");

            let elsewhere = if format == Format::Png { png::with_srgb(recorded) } else { web::jpeg_comment(recorded, "Another comment") };
            assert_eq!(placed_document::preview_black(&elsewhere), None, "{format:?}, mark in a later position");

            let longer = format!("{mark} with extra text");
            let longer = if format == Format::Png {
                png::with_text(file.clone(), &[("Comment", longer.into())])
            } else {
                web::jpeg_comment(file.clone(), &longer)
            };
            assert_eq!(placed_document::preview_black(&longer), None, "{format:?}, mark in a longer comment");
            if format == Format::Png {
                let title = png::with_text(file.clone(), &[("Title", mark.into())]);
                assert_eq!(placed_document::preview_black(&title), None, "mark under another keyword");
            }
        }
    }
    let without_app0 = placed_document::with_black(vec![0xff, 0xd8, 0xff, 0xd9], true);
    assert_eq!(placed_document::preview_black(&without_app0), Some(true), "JPEG comment directly after SOI");
}

/// A saved preview stands for its file with the pure CMYK black it records, or the color of the ink
/// when it has no record. A frame showing the other black reads the file again even with a fine preview.
#[test]
fn on_screen_a_file_is_read_again_when_its_preview_shows_the_other_black() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    for (key, recorded) in [("later-accurate-black", Some(false)), ("later-rich-black", Some(true)), ("later-unrecorded-black", None)] {
        let mut blob = fine_preview(red);
        if let Some(rich) = recorded {
            blob.bytes = Arc::new(placed_document::with_black(blob.bytes.to_vec(), rich));
            blob.proxy = Some(blob.bytes.clone());
        }
        let made_rich = recorded == Some(true);
        let mut d = doc_with(key, b"later black");
        d.images.insert(key.into(), blob);
        let shown = |rich_black| {
            let opts = RenderOptions { background: Some([255; 4]), progressive_placed: true, rich_black, ..Default::default() };
            let frame = || Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
            frame();
            settle();
            frame().pixel(50, 30)
        };
        let before = later_reads(key).len();
        assert_eq!(shown(made_rich), red, "{key}: the preview");
        assert_eq!(later_reads(key).len(), before, "{key}: not read for it");
        assert_eq!(shown(!made_rich), blue, "{key}: the file");
        assert!(later_reads(key).len() > before, "{key}: read for the other black");
    }
}

/// The canvas keeps the preview of an unreadable file when it records the other black.
#[test]
fn on_screen_an_unreadable_file_keeps_its_preview_of_the_other_black() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let key = "later-missing-other-black";
    let red = [255, 0, 0, 255];
    let mut d = doc_with(key, b"bad");
    let mut blob = fine_preview(red);
    blob.bytes = Arc::new(placed_document::with_black(blob.bytes.to_vec(), false));
    blob.proxy = Some(blob.bytes.clone());
    d.images.insert(key.into(), blob);
    let opts = RenderOptions { background: Some([255; 4]), progressive_placed: true, rich_black: true, ..Default::default() };
    let frame = || Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    frame();
    settle();
    assert_eq!(frame().pixel(50, 30), red, "the saved preview shows after the failed read");
    settle();
    assert_eq!(placed_document::scheduled(key), 1, "the mismatched preview prompted one attempt");
}

/// A bitmap made for a caller is not shown to another one, which may read other linked files.
#[test]
fn on_screen_callers_that_may_read_other_files_have_bitmaps_of_their_own() {
    use std::cell::Cell;
    thread_local! {
        static CALLER: Cell<u8> = const { Cell::new(0) };
    }
    struct Caller(u8);
    impl vectorcraft_doc::placed_document::ReadScope for Caller {
        fn same_here(&self) -> bool {
            self.0 == CALLER.get()
        }
    }
    if !super::in_own_process("tests::placed_document::on_screen_callers_that_may_read_other_files_have_bitmaps_of_their_own") {
        return;
    }
    let _serial = serial();
    vectorcraft_doc::placed_document::set_read_scope(|| Arc::new(Caller(CALLER.get())));
    let d = doc("caller-bitmaps");
    let asked = [0, 0, 1, 0, 1].map(|caller| {
        CALLER.set(caller);
        render(&d, true);
        settle();
        placed_document::scheduled("caller-bitmaps")
    });
    assert_eq!(asked, [1, 1, 2, 2, 2]);
}

/// A bitmap that was not kept (it would have taken the bitmaps past the most they may hold) is
/// not asked for again: its file draws exactly at that zoom step, at once.
#[test]
fn a_bitmap_not_kept_draws_exactly_without_being_asked_for() {
    let _serial = serial();
    let d = doc("unkept-1");
    render(&d, false);
    // The box is drawn at 2 pixels a point: zoom step 2.
    let NodeKind::PlacedDocument(p) = &d.node(NodeId(50)).unwrap().kind else { panic!("a placed document") };
    placed_document::mark_unkept(p, &d.images["unkept-1"], 2.0);
    let shown = render(&d, true);
    assert_eq!(&shown.pixel(50, 30)[..3], &[0, 0, 255], "the art, drawn exactly");
    assert_eq!(placed_document::scheduled("unkept-1"), 0, "not asked for");
}

/// A file that can't be read, without a preview: its bitmap is asked for once, the screen is
/// not told to draw again, and later frames draw the placeholder without asking again.
#[test]
fn a_bitmap_that_cant_be_made_is_not_asked_for_again() {
    let _serial = serial();
    let d = doc_with("unreadable-1", b"bad");
    let generation = placed_document::generation();
    render(&d, true);
    settle();
    assert_eq!(placed_document::generation(), generation, "nothing new to draw");
    let later = render(&d, true);
    assert_eq!(placed_document::scheduled("unreadable-1"), 1, "asked for once");
    let shown = &later.pixel(50, 30)[..3];
    assert!(shown != [255, 255, 255] && shown != [0, 0, 255], "the placeholder: {shown:?}");
}

/// A bitmap made for a frame that marks images whose pixels can't be decoded shows such an image
/// in the file as a crossed box; one made for a frame that does not shows the art under it.
#[test]
fn a_bitmap_marks_undecoded_images_when_the_frame_does() {
    let d = doc_with("cut-1", b"cut");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let Some(blob) = d.images.get("cut-1") else { panic!("the file's bytes") };
    for mark in [false, true] {
        // 40 × 20 pixels at one pixel a point; the image covers x 0 to 20.
        let Some(pm) = placed_document::bitmap(p, blob, 1.0, mark) else { panic!("a bitmap") };
        let pixel = |x: usize, y: usize| pm.data_as_u8_slice()[(y * 40 + x) * 4..][..4].to_vec();
        assert_eq!(pixel(30, 10), [0, 0, 255, 255], "mark {mark}: the art beside the image");
        assert_eq!(pixel(5, 10) != [0, 0, 255, 255], mark, "mark {mark}: the crossed box over the art: {:?}", pixel(5, 10));
    }
}

/// Frames with and without marks on undecoded images ask for bitmaps of their own, so a bitmap
/// made for one is not shown in the other. The file can't be read, so no bitmap is made after
/// the test ends.
#[test]
fn bitmaps_with_and_without_undecoded_marks_are_asked_for_apart() {
    let _serial = serial();
    let d = doc_with("marks-1", b"bad");
    for mark in [false, true] {
        let opts = RenderOptions { progressive_placed: true, mark_undecoded_images: mark, ..Default::default() };
        Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    }
    assert_eq!(placed_document::scheduled("marks-1"), 2, "one for each");
}

/// A placed file's bitmap draws its images as the frame does (File Handling › Display Bitmaps as
/// Anti-aliased Images, #10712): smoothed, a scaled-up 2×2 checker shows greys between its
/// squares; not smoothed, every pixel is one of its own colors. Frames with and without smoothing
/// ask for bitmaps of their own.
#[test]
fn a_bitmap_smooths_its_images_when_the_frame_does() {
    let _serial = serial();
    let d = doc_with("checker-1", b"checker");
    let greys = |smooth_images: bool| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: true, smooth_images, ..Default::default() };
        Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        settle();
        let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        // The placed box spans x 10 to 90; the checker's squares meet at x = 50.
        (12..88).filter(|x| (16..240).contains(&r.pixel(*x, 20)[0])).count()
    };
    assert_eq!(greys(false), 0, "not smoothed: black, then white");
    assert!(greys(true) >= 4, "smoothed: a ramp from black to white");
    assert_eq!(greys(false), 0, "not smoothed again: the smoothed bitmap is not shown");
    assert_eq!(placed_document::scheduled("checker-1"), 2, "one for each");
}

/// A placed file's bitmap shows pure CMYK black as the frame does (Appearance of Black › On
/// Screen): as RGB black with rich black, else through the CMYK profile. Frames with and without
/// rich black ask for bitmaps of their own.
#[test]
fn a_bitmap_shows_pure_black_as_the_frame_does() {
    let _serial = serial();
    let d = doc_with("rich-black-1", b"black-plate");
    let black = |rich_black: bool| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: true, rich_black, ..Default::default() };
        Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        settle();
        Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 30)
    };
    let accurate = Color::cmyk(0.0, 0.0, 0.0, 1.0).to_rgba8(1.0);
    assert!(accurate[0] > 10, "the profile's black is a dark gray: {accurate:?}");
    for (rich_black, want) in [(true, [0, 0, 0, 255]), (false, accurate), (true, [0, 0, 0, 255])] {
        let got = black(rich_black);
        let off = got.iter().zip(want).map(|(a, b)| a.abs_diff(b)).max();
        assert!(off <= Some(1), "rich black {rich_black}: {got:?} for {want:?}");
    }
    assert_eq!(placed_document::scheduled("rich-black-1"), 2, "one for each");
}

/// On screen, a placed document whose file uses a plug-in shows a bitmap made again once that
/// plug-in is installed, and again once it is removed. The plug-in draws a triangle in place of
/// the file's black square, leaving its lower right corner to the blue page.
#[test]
fn a_placed_bitmap_is_made_again_when_a_plugin_its_file_uses_is_installed_or_removed() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_plugins::wat as tpl;

    let _serial = serial();
    // Another test's install or removal would make the bitmap again between the frames compared.
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    let d = doc_with("plugin-bitmap-1", b"plugin bitmap");
    // (40, 40) shows (15, 15) of the file: in the square, and past the triangle's long side.
    let shown = |d: &Document| {
        render(d, true);
        settle();
        render(d, true).pixel(40, 40)[..3].to_vec()
    };
    let near = |got: &[u8], want: [u8; 3]| got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 24);
    let without = shown(&d);
    let triangle = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(0.0, 20.0)], true));
    let output = serde_json::json!({"objects": [{"path": triangle}]}).to_string();
    let module = wat::parse_str(tpl::returning(&tpl::manifest(PLACED_PLUGIN, "effect", "{}"), &output)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let installed = shown(&d);
    let was_installed = vectorcraft_plugins::registry::remove(PLACED_PLUGIN);
    let removed = shown(&d);
    assert!(was_installed, "the plug-in was installed");
    assert!(near(&without, [0, 0, 0]), "without the plug-in the square draws as it is: {without:?}");
    assert!(near(&installed, [0, 0, 255]), "installing the plug-in makes the bitmap again with its triangle: {installed:?}");
    assert!(near(&removed, [0, 0, 0]), "removing the plug-in makes the bitmap again without it: {removed:?}");
}

/// On screen, a placed bitmap drawn from its file stays when a plug-in its file uses changes and
/// the file can no longer be read: it is not replaced by the saved preview, and it is not asked
/// for again while nothing else changes.
#[test]
fn a_placed_bitmap_stays_when_its_file_cant_be_read_to_make_it_again() {
    use vectorcraft_plugins::wat as tpl;

    let _serial = serial();
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    const KEY: &str = "unread-bitmap-1";
    let mut d = doc_with(KEY, b"plugin unread");
    let shown = |d: &Document| {
        render(d, true);
        settle();
        render(d, true).pixel(40, 40)[..3].to_vec()
    };
    let near = |got: &[u8], want: [u8; 3]| got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 24);
    let drawn = shown(&d);
    assert!(near(&drawn, [0, 0, 0]), "drawn from the file: {drawn:?}");
    // The file now can't be read; its saved preview is green.
    let raw = [0u8, 200, 0, 255].repeat(16);
    let green = craft_image_codecs::Image::from_raw(4, 4, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).unwrap();
    let png = craft_image_codecs::encode(&green, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let mut blob = ImageBlob::new("application/json", b"bad plugin".to_vec());
    blob.proxy = Some(Arc::new(png.to_vec()));
    d.images.insert(KEY.into(), blob);
    let module = wat::parse_str(tpl::returning(&tpl::manifest(PLACED_PLUGIN, "effect", "{}"), "{\"objects\": []}")).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let generation = placed_document::generation();
    let after = shown(&d);
    let made_again = placed_document::generation();
    let scheduled = placed_document::scheduled(KEY);
    let again = shown(&d);
    let removed = vectorcraft_plugins::registry::remove(PLACED_PLUGIN);
    assert!(removed, "the plug-in was installed");
    assert!(near(&after, [0, 0, 0]), "the bitmap drawn from the file stays: {after:?}");
    assert_eq!(made_again, generation, "keeping the bitmap is not a new one");
    assert!(near(&again, [0, 0, 0]), "{again:?}");
    assert_eq!(placed_document::scheduled(KEY), scheduled, "the kept bitmap is not asked for again");
}

/// A bitmap drawn from its file stays when neither the file nor a saved preview can be read.
#[test]
fn a_placed_bitmap_stays_when_its_file_cant_be_read_and_has_no_preview() {
    use vectorcraft_plugins::wat as tpl;

    let _serial = serial();
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    const KEY: &str = "unread-bitmap-no-preview-1";
    let mut d = doc_with(KEY, b"plugin unread without preview");
    let shown = |d: &Document| {
        render(d, true);
        settle();
        render(d, true).pixel(40, 40)[..3].to_vec()
    };
    let black = |got: &[u8]| got.iter().all(|&c| c <= 24);
    let drawn = shown(&d);
    assert!(black(&drawn), "drawn from the file: {drawn:?}");
    d.images.insert(KEY.into(), ImageBlob::new("application/json", b"bad plugin without preview".to_vec()));
    let module = wat::parse_str(tpl::returning(&tpl::manifest(PLACED_PLUGIN, "effect", "{}"), "{\"objects\": []}")).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let generation = placed_document::generation();
    let after = shown(&d);
    let made_again = placed_document::generation();
    let scheduled = placed_document::scheduled(KEY);
    let again = shown(&d);
    let final_generation = placed_document::generation();
    let removed = vectorcraft_plugins::registry::remove(PLACED_PLUGIN);
    assert!(removed, "the plug-in was installed");
    assert!(black(&after), "the bitmap drawn from the file stays: {after:?}");
    assert_eq!(made_again, generation, "keeping the bitmap is not a new one");
    assert!(black(&again), "{again:?}");
    assert_eq!(final_generation, generation, "the further frame keeps the same bitmap");
    assert_eq!(placed_document::scheduled(KEY), scheduled, "the kept bitmap is not asked for again");
    d.images.insert(KEY.into(), ImageBlob::new("application/json", b"plugin readable again".to_vec()));
    let recovered = shown(&d);
    assert!(black(&recovered), "the readable file draws again: {recovered:?}");
    assert!(placed_document::generation() > generation, "removing the plug-in refreshes the readable file instead of leaving it failed");
}

/// On screen, a saved preview with enough pixels for the zoom replaces the bitmap drawn from the
/// file when a plug-in the file uses changes.
#[test]
fn a_preview_used_on_purpose_replaces_the_bitmap_drawn_from_the_file() {
    use vectorcraft_plugins::wat as tpl;

    let _serial = serial();
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    const KEY: &str = "plugin-preview-on-purpose-1";
    let mut d = doc_with(KEY, b"plugin preview on purpose");
    let shown = |d: &Document| {
        render(d, true);
        settle();
        render(d, true).pixel(40, 40)[..3].to_vec()
    };
    let near = |got: &[u8], want: [u8; 3]| got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 24);
    let drawn = shown(&d);
    assert!(near(&drawn, [0, 0, 0]), "drawn from the file: {drawn:?}");
    // The 80 by 40 pixel preview covers the 40 by 20 point box at the on-screen scale of 2.
    let raw = [0u8, 200, 0, 255].repeat(80 * 40);
    let green =
        craft_image_codecs::Image::from_raw(80, 40, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).unwrap();
    let png = craft_image_codecs::encode(&green, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let mut blob = ImageBlob::new("image/png", png.to_vec());
    blob.proxy = Some(blob.bytes.clone());
    d.images.insert(KEY.into(), blob);
    let module = wat::parse_str(tpl::returning(&tpl::manifest(PLACED_PLUGIN, "effect", "{}"), "{\"objects\": []}")).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let generation = placed_document::generation();
    let after = shown(&d);
    let made_again = placed_document::generation();
    let removed = vectorcraft_plugins::registry::remove(PLACED_PLUGIN);
    assert!(removed, "the plug-in was installed");
    assert!(near(&after, [0, 200, 0]), "a preview used on purpose replaces the bitmap drawn from the file");
    assert!(made_again > generation, "the preview makes a new bitmap");
}

/// On screen, a placed document whose file shows type in a missing font shows a bitmap made again
/// once that font arrives.
#[test]
fn a_placed_bitmap_is_made_again_when_the_font_its_type_uses_arrives() {
    let _serial = serial();
    let _adding = crate::tests_fontchange::adding_fonts();
    // A family no other test adds: the fonts are shared by every test in the process.
    const FAMILY: &str = "Remade Serif 4";
    let d = doc_with("type-bitmap-1", format!("type {FAMILY}").as_bytes());
    let shown = |d: &Document| {
        for _ in 0..10 {
            let scheduled = placed_document::scheduled("type-bitmap-1");
            let frame = render(d, true);
            settle();
            if placed_document::scheduled("type-bitmap-1") == scheduled {
                return frame.pixels;
            }
        }
        panic!("the bitmap did not settle within 10 rounds");
    };
    let before = shown(&d);
    assert!(vectorcraft_text::FontDb::global().add_font(crate::tests_fontchange::serif_as(FAMILY)) > 0);
    let after = shown(&d);
    assert!(before != after, "the font that arrived makes the bitmap again with the type set in it");
}

/// A placed document whose file shows type keeps its bitmap in a document with a composite font
/// of its own, which the frame lends while it draws: the bitmap is not asked for again. Each
/// attempt uses a file of its own, and one in which the fonts changed is not counted.
#[test]
fn a_placed_bitmap_of_type_is_kept_in_a_document_with_its_own_composite_font() {
    use vectorcraft_doc::{CompositeFont, CompositePart, CompositeParts};
    let _serial = serial();
    let _fonts = crate::tests_fontchange::fonts_steady();
    for attempt in 0..5 {
        let key = format!("type-lent-{attempt}");
        let mut d = doc_with(&key, b"type Source Sans 3");
        let parts = CompositeParts::all(CompositePart::new("Source Sans 3", "Regular"));
        d.composite_fonts.push(CompositeFont { name: "CF Placed Host".into(), parts, custom: Vec::new() });
        let before = vectorcraft_text::layout_inputs();
        for _ in 0..3 {
            render(&d, true);
            settle();
        }
        if before != vectorcraft_text::layout_inputs() {
            continue;
        }
        assert_eq!(placed_document::scheduled(&key), 1, "the bitmap is asked for once");
        return;
    }
    panic!("the fonts changed during all 5 attempts");
}

/// A bitmap made on the thread drawing a document draws its file's type with the file's own
/// composite fonts, not with those the document lends meanwhile: the file sets its type in a name
/// only that document defines, which the file draws as a missing font in any case.
#[test]
fn a_bitmap_made_while_a_document_lends_its_composite_fonts_draws_the_files_own() {
    use vectorcraft_doc::{CompositeFont, CompositePart, CompositeParts};
    let _fonts = crate::tests_fontchange::fonts_steady();
    let d = doc_with("type-lent-host-1", b"type CF Placed Host Only");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let Some(blob) = d.images.get("type-lent-host-1") else { panic!("the file's bytes") };
    let made =
        || crate::tests_fontchange::with_fonts_unchanged(|| placed_document::bitmap(p, blob, 2.0, false).map(|pm| pm.data_as_u8_slice().to_vec()));
    let alone = made();
    let parts = CompositeParts::all(CompositePart::new("JetBrains Mono", "Regular"));
    let host = [CompositeFont { name: "CF Placed Host Only".into(), parts, custom: Vec::new() }];
    let lent = {
        let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&host);
        made()
    };
    assert!(alone.is_some(), "a bitmap");
    assert!(lent == alone, "the document's composite font does not reach the file's type");
}

/// Once bitmaps are ready, drawing again where [`placed_area`] says gives what drawing the whole
/// frame again gives. The area of a file covers every object showing it (a group's member and
/// an object with a drop shadow too) and no object showing another file; art of a brush or a
/// symbol showing it makes it everything.
#[test]
fn a_ready_bitmap_draws_again_where_its_file_shows() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut d = Document::new(100.0, 100.0);
    for key in ["area-a", "area-b"] {
        d.images.insert(key.into(), ImageBlob::new("application/json", format!("{{\"doc\": \"{key}\"}}").into_bytes()));
    }
    let l = d.layers[0].id;
    // 20 × 10 point boxes: A loose at (5, 5), with a shadow at (30, 40) and in a group at (5, 80);
    // B at (75, 5). Only the shadow reaches past x = 50, and only the group's member past y = 50.
    let at = |x: f64, y: f64| Affine::translate((x, y)) * Affine::scale(0.5);
    d.insert(Some(l), 0, placed_node(60, "area-a", 40.0, 20.0, at(5.0, 5.0))).unwrap();
    let group = NodeKind::Group { children: vec![Arc::new(placed_node(61, "area-a", 40.0, 20.0, at(5.0, 80.0)))], clip: false };
    d.insert(Some(l), 1, Node::new(NodeId(62), group)).unwrap();
    let mut shadowed = placed_node(63, "area-a", 40.0, 20.0, at(30.0, 40.0));
    let params = serde_json::json!({"x": 4, "y": 4, "blur": 1, "opacity": 100});
    shadowed.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
    d.insert(Some(l), 2, shadowed).unwrap();
    d.insert(Some(l), 3, placed_node(64, "area-b", 40.0, 20.0, at(75.0, 5.0))).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), progressive_placed: true, ..Default::default() };
    let mut r = Renderer::new();
    let generation = placed_document::generation();
    // The first frame shows the placeholders: the worker waits until it is drawn.
    let gate = shut_gate();
    let before = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    drop(gate);
    settle();
    let made = placed_document::made_between(generation, placed_document::generation()).expect("known");
    let files = |keys: &[&str]| keys.iter().map(|k| k.to_string()).collect::<std::collections::HashSet<_>>();
    assert_eq!(made, files(&["area-a", "area-b"]), "both files' bitmaps");
    let only_a = files(&["area-a"]);
    let Changed::Area(a) = placed_area(&d, &only_a) else { panic!("an area") };
    for (x, y) in [(6.0, 6.0), (24.0, 14.0), (31.0, 41.0), (53.0, 53.0), (6.0, 81.0), (24.0, 89.0)] {
        assert!(a.contains(craft_geom::Point::new(x, y)), "({x}, {y}) in {a:?}");
    }
    assert!(a.x1 < 75.0, "not B: {a:?}");
    // Drawn again only there, it is what the whole frame drawn again shows.
    let Changed::Area(area) = placed_area(&d, &made) else { panic!("an area") };
    let after = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    let [x0, y0, x1, y1] = view_pixels(area, Affine::IDENTITY, 100, 100).expect("on screen");
    let from_corner = Affine::translate((-f64::from(x0), -f64::from(y0)));
    let part = r.render(&d, x1 - x0, y1 - y0, from_corner, &opts);
    // The part has its own origin, from which coordinates round differently on an edge: it is
    // exactly the whole drawn from that corner, and `after` to within one level there.
    let cornered = Renderer::new().render(&d, 100 - x0, 100 - y0, from_corner, &opts);
    let mut patched = before.pixels.clone();
    for y in 0..y1 - y0 {
        let (from, to, n) = ((y * (x1 - x0) * 4) as usize, (((y0 + y) * 100 + x0) * 4) as usize, ((x1 - x0) * 4) as usize);
        let (drawn, expected) = (&part.pixels[from..from + n], (y * (100 - x0) * 4) as usize);
        assert!(drawn == &cornered.pixels[expected..expected + n], "drawn again in {area:?}, row {y} differs from the whole from its corner");
        super::changed::assert_drawn_alike(drawn, &after, &after, [x0, y0 + y], &format!("drawn again in {area:?}"));
        patched[to..to + n].copy_from_slice(&after.pixels[to..to + n]);
    }
    assert!(patched == after.pixels, "around {area:?}, nothing changed");
    assert!(before.pixels != after.pixels, "the bitmaps show");
    // Other files change nothing; art of a brush or a symbol showing the file changes everything.
    assert_eq!(placed_area(&d, &files(&["area-z"])), Changed::Nothing);
    let mut brushed = d.clone();
    let scatter = vectorcraft_brush::Scatter { art: placed_node(66, "area-a", 40.0, 20.0, Affine::IDENTITY), ..Default::default() };
    let brush = vectorcraft_brush::Brush { name: "Cards".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) };
    vectorcraft_brush::store(&mut brushed, &[brush]);
    assert_eq!(placed_area(&brushed, &only_a), Changed::Everything);
    d.symbols.push(vectorcraft_doc::Symbol {
        dynamic: false,
        name: "Card".into(),
        art: Arc::new(placed_node(65, "area-a", 40.0, 20.0, Affine::IDENTITY)),
    });
    assert_eq!(placed_area(&d, &only_a), Changed::Everything);
}

#[test]
fn a_placed_document_kept_as_its_preview_draws_the_preview() {
    let _serial = serial();
    let mut d = doc("preview-1");
    // Only the preview (a 20×10 green PNG) is there, and the file can't be read here.
    let img = image::RgbaImage::from_pixel(20, 10, image::Rgba([0, 200, 0, 255]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let mut blob = ImageBlob::new("image/png", png);
    blob.proxy = Some(blob.bytes.clone());
    d.images.insert("preview-1".into(), blob);
    let exact = render(&d, false);
    assert_eq!(&exact.pixel(50, 30)[..3], &[0, 200, 0], "the preview, in the box");
    assert_eq!(&exact.pixel(95, 95)[..3], &[255, 255, 255]);
    // On screen past the preview's resolution (it has 0.5 px a point; this is 2): still the preview.
    render(&d, true);
    settle();
    let shown = render(&d, true);
    assert_eq!(&shown.pixel(50, 30)[..3], &[0, 200, 0]);
}

#[test]
fn a_document_that_places_itself_draws_a_few_levels_deep_then_stops() {
    let _serial = serial();
    let d = doc_with("loop-1", b"loop");
    placed_document::reset_deepest();
    let r = render(&d, false);
    let deepest = placed_document::deepest();
    assert!((2..=vectorcraft_doc::placed_document::MAX_DEPTH).contains(&deepest), "drawn {deepest} levels deep");
    assert_eq!(&r.pixel(50, 30)[..3], &[0, 0, 255]);
    // On screen too.
    render(&d, true);
    settle();
    assert_eq!(&render(&d, true).pixel(50, 30)[..3], &[0, 0, 255]);
}

#[test]
fn the_depth_limit_draws_the_saved_preview_beside_full_bytes() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let pixels =
        craft_image_codecs::Image::from_raw(1, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![0, 200, 0, 255])
            .unwrap();
    let preview = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
    use vectorcraft_doc::placed_document::MAX_DEPTH;
    for (depth, expected) in [(MAX_DEPTH - 1, [0, 0, 255]), (MAX_DEPTH, [0, 200, 0])] {
        let leaf_key = format!("depth-preview-leaf-{depth}");
        let mut leaf = placed_node(50, &leaf_key, 40.0, 20.0, Affine::IDENTITY);
        let mut inner = Document::new(40.0, 20.0);
        let mut blob = ImageBlob::new("application/json", b"depth-preview-blue".to_vec());
        blob.proxy = Some(Arc::new(preview.to_vec()));
        inner.images.insert(leaf_key, blob);
        for level in (0..depth).rev() {
            let key = format!("depth-saved-preview-{depth}-{level}");
            let mut outer = Document::new(100.0, 100.0);
            let xf = if level == 0 { Affine::translate((10.0, 10.0)) } else { Affine::IDENTITY };
            let node = placed_node(51 + level as u64, &key, 40.0, 20.0, xf);
            let NodeKind::PlacedDocument(place) = &node.kind else { panic!("the fixture creates a placed document") };
            let blob = ImageBlob::new("application/json", b"depth-test".to_vec());
            outer.keep_placed_read(place, blob.bytes.clone(), (inner, leaf, frame));
            outer.images.insert(key, blob);
            leaf = node;
            inner = outer;
        }
        let layer = inner.layers[0].id;
        inner.insert(Some(layer), 0, leaf).unwrap();
        let _reads = inner.use_prepared_placed_reads();
        let shown = render(&inner, false);
        assert_eq!(&shown.pixel(25, 20)[..3], &expected, "{depth} wrappers");
        assert_eq!(&shown.pixel(95, 95)[..3], &[255, 255, 255]);
    }
}

#[test]
fn placed_output_budget_exhaustion_keeps_conservative_bounds() {
    let _serial = serial();
    let d = doc_with("placed-output-work-budget", b"blank-result");
    let top = d.layers[0].children().unwrap()[0].clone();
    let frame = top.geometric_bounds().unwrap();
    let unread = crate::fx::effect_cull_bounds_with_budget(&d.symbol_boxes(), &top, 1).unwrap();
    assert!(unread.x0 <= frame.x0 && unread.x1 >= frame.x1, "an unread file keeps its placed box");
    d.with_placed_art();
    let symbols = d.symbol_boxes();
    let precise = crate::fx::effect_cull_bounds_with_budget(&symbols, &top, 1).unwrap();
    let exhausted = crate::fx::effect_cull_bounds_with_budget(&symbols, &top, 0).unwrap();
    assert!(precise.width() < frame.width(), "available work measures the painted result rather than the blank source");
    assert!(exhausted.x0 <= frame.x0 && exhausted.x1 >= frame.x1, "exhaustion keeps the full placed box");
    assert!(exhausted.x0 <= precise.x0 && exhausted.x1 >= precise.x1, "fallback includes the painted horizontal reach");
}

/// Readable CMYK placements match exact colors; unreadable display placements keep their placeholder.
#[test]
fn cmyk_placements_match_exact_output_when_the_file_is_readable() {
    let _serial = serial();
    for (suffix, bytes) in [("opaque", b"cmyk-gray".as_slice()), ("half", b"cmyk-gray-half".as_slice()), ("missing", b"bad".as_slice())] {
        for mode in [vectorcraft_doc::ColorMode::Rgb, vectorcraft_doc::ColorMode::Cmyk] {
            let key = format!("cmyk-placement-{suffix}-{mode:?}");
            let mut d = doc_with(&key, bytes);
            d.color_mode = mode;
            let exact = render(&d, false);
            render(&d, true);
            settle();
            let cached = render(&d, true);
            if suffix == "missing" && mode == vectorcraft_doc::ColorMode::Rgb {
                assert!(cached.pixel(50, 30)[0] < exact.pixel(50, 30)[0], "an unreadable display placement keeps its placeholder");
            } else {
                assert_eq!(cached.pixel(50, 30), exact.pixel(50, 30), "{suffix}, {mode:?}: cached and exact art agree");
            }
            assert_eq!(cached.pixel(95, 95), exact.pixel(95, 95), "the empty margin stays clear");
            assert_eq!(render(&d, true).pixels, cached.pixels, "warm placements keep their appearance");
        }
    }
}

/// Placed bitmaps retain the requested color context and use distinct pictures for different settings.
#[test]
fn placed_bitmaps_keep_requested_color_settings() {
    use vectorcraft_color::cms::{Cms, ColorSettings, DEVICE_CMYK, with_active};
    let _serial = serial();
    let key = "placed-color-context";
    let d = doc_with(key, b"cmyk-inks");
    let device = Arc::new(Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap());
    let normal = Arc::new(Cms::default());
    let exact_device = with_active(device.clone(), || render(&d, false));
    with_active(device.clone(), || render(&d, true));
    settle();
    let shown_device = with_active(device.clone(), || render(&d, true));
    assert_eq!(shown_device.pixel(50, 30), exact_device.pixel(50, 30), "a background job uses the requesting frame's settings");
    let warm = placed_document::scheduled(key);
    with_active(device, || render(&d, true));
    assert_eq!(placed_document::scheduled(key), warm, "idle frames reuse the bitmap");
    let exact_normal = with_active(normal.clone(), || render(&d, false));
    assert_ne!(exact_normal.pixel(50, 30), exact_device.pixel(50, 30), "the working spaces show different colors");
    with_active(normal.clone(), || render(&d, true));
    settle();
    assert_eq!(with_active(normal, || render(&d, true)).pixel(50, 30), exact_normal.pixel(50, 30));
    assert!(placed_document::scheduled(key) > warm, "different settings get a fresh bitmap");
}

/// A reload invalidates a placed bitmap without changing its settings; a failed load preserves reuse.
#[test]
fn placed_bitmaps_follow_profile_generation() {
    if !super::in_own_process("tests::placed_document::placed_bitmaps_follow_profile_generation") {
        return;
    }
    use vectorcraft_color::cms;
    let _serial = serial();
    let key = "placed-profile-generation";
    let d = doc_with(key, b"cmyk-inks");
    let exact = render(&d, false);
    render(&d, true);
    settle();
    assert_eq!(render(&d, true).pixel(50, 30), exact.pixel(50, 30), "the bitmap shows its file");
    let warm = placed_document::scheduled(key);
    render(&d, true);
    assert_eq!(placed_document::scheduled(key), warm, "idle frames reuse the bitmap");
    assert!(cms::register_icc(b"invalid profile", None).is_err());
    render(&d, true);
    assert_eq!(placed_document::scheduled(key), warm, "a failed load keeps the existing bitmap");
    let bytes = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let profile = cms::register_icc(&bytes, Some("Placed bitmap test profile".into())).unwrap();
    render(&d, true);
    settle();
    assert_eq!(render(&d, true).pixel(50, 30), exact.pixel(50, 30));
    assert!(placed_document::scheduled(key) > warm, "a profile reload refreshes the bitmap");
    let warm = placed_document::scheduled(key);
    render(&d, true);
    assert_eq!(placed_document::scheduled(key), warm, "the new generation reuses its bitmap");
    assert!(cms::unregister_icc(&profile.name));
}

/// While an image that a placed file links to is gone, the bitmap for new color settings shows the art
/// of the earlier read. Once a read has found the image, the bitmap is drawn again.
#[test]
fn a_bitmap_of_earlier_art_is_drawn_again_once_the_linked_file_is_back() {
    if !super::in_own_process("tests::placed_document::a_bitmap_of_earlier_art_is_drawn_again_once_the_linked_file_is_back") {
        return;
    }
    use vectorcraft_color::cms;
    use vectorcraft_doc::source_icc::{cmyk_source, watch_inks};
    let _serial = serial();
    let key = "placed-link-back";
    let d = doc_with(key, b"link back");
    let bytes = d.images.get(key).unwrap().bytes.clone();
    let node = placed_node(50, key, 40.0, 20.0, Affine::IDENTITY);
    let NodeKind::PlacedDocument(p) = &node.kind else { panic!("a placed document") };
    let [first, second, third] = [cms::GENERIC_CMYK, cms::DEVICE_CMYK, cms::FOGRA51_CMYK]
        .map(|cmyk| Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap()));
    // Reads the file in `settings` as a page of `color`, showing the stored preview of an image that is `gone`.
    let read_in = |settings: &Arc<cms::Cms>, color: Color, gone: bool| {
        cms::with_active(settings.clone(), || {
            let ((), inks) = watch_inks(|| drop(cmyk_source(None)));
            let mut file = Document::new(40.0, 20.0);
            if gone {
                let mut blob = ImageBlob::new("image/png", vec![1]);
                blob.proxy = Some(blob.bytes.clone());
                file.images.insert("gone".into(), blob);
            }
            let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
            let page = Node::path(NodeId(1), shapes::rectangle(frame), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
            vectorcraft_doc::placed_document::prime_with_inks(p, bytes.clone(), inks, (file, page, frame));
        });
    };
    let shown = || {
        cms::with_active(second.clone(), || {
            render(&d, true);
            settle();
            render(&d, true).pixel(50, 30)
        })
    };
    read_in(&first, Color::BLACK, false);
    read_in(&second, Color::WHITE, true);
    assert_eq!(shown(), [0, 0, 0, 255], "the art of the earlier read");
    read_in(&third, Color::WHITE, false);
    read_in(&second, Color::WHITE, false);
    assert_eq!(shown(), [255; 4], "the art of the new read");
}

/// A placed file that reads as blue, primed with a black page read in the first color settings.
fn placed_with_earlier_color_read(key: &str) -> (Document, Arc<Node>, [Arc<vectorcraft_color::cms::Cms>; 2]) {
    use vectorcraft_color::cms;
    use vectorcraft_doc::source_icc::{cmyk_source, watch_inks};
    let mut d = doc_with(key, key.as_bytes());
    let bytes = d.images.get(key).unwrap().bytes.clone();
    let placed = d.remove(NodeId(50)).unwrap();
    let NodeKind::PlacedDocument(p) = &placed.kind else { panic!("a placed document") };
    let [first, second] = [cms::GENERIC_CMYK, cms::DEVICE_CMYK]
        .map(|cmyk| Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap()));
    cms::with_active(first.clone(), || {
        let ((), inks) = watch_inks(|| drop(cmyk_source(None)));
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let page = Node::path(NodeId(1), shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        vectorcraft_doc::placed_document::prime_with_inks(p, bytes, inks, (Document::new(40.0, 20.0), page, frame));
    });
    (d, placed, [first, second])
}

/// An uncached envelope bends a placed file read in the active color settings.
#[test]
fn an_envelope_evaluated_without_the_cache_reads_its_placed_file_in_the_active_color_settings() {
    if !super::in_own_process("tests::placed_document::an_envelope_evaluated_without_the_cache_reads_its_placed_file_in_the_active_color_settings") {
        return;
    }
    use vectorcraft_color::cms;
    let _serial = serial();
    let (d, placed, [first, second]) = placed_with_earlier_color_read("enveloped-uncached-inks");
    let bent = Arc::new(envelope(placed, Default::default()));
    let fills = |settings: &Arc<cms::Cms>| {
        cms::with_active(settings.clone(), || {
            let mut fills = vec![];
            for n in Renderer::new().live_expanded(&d.symbol_boxes(), &bent, false).iter() {
                n.walk(&mut |m| fills.push(m.appearance.fill_paint()));
            }
            fills.retain(|f| !f.is_none());
            fills
        })
    };
    assert_eq!(fills(&first), [Paint::solid(Color::BLACK)], "the earlier read in its own settings");
    assert_eq!(fills(&second), [Paint::solid(Color::rgb(0.0, 0.0, 1.0))], "a new read in the other settings");
}

/// An uncached geometry effect reshapes a placed file read in the active color settings.
#[test]
fn an_effect_evaluated_without_the_cache_reads_its_placed_file_in_the_active_color_settings() {
    if !super::in_own_process("tests::placed_document::an_effect_evaluated_without_the_cache_reads_its_placed_file_in_the_active_color_settings") {
        return;
    }
    use vectorcraft_color::cms;
    let _serial = serial();
    let (d, placed, [first, second]) = placed_with_earlier_color_read("effect-uncached-inks");
    let moved = Arc::new(reshaped(placed, "effect"));
    let fills = |settings: &Arc<cms::Cms>| {
        cms::with_active(settings.clone(), || {
            let art = Renderer::new().fx_art(&d.symbol_boxes(), &moved, false);
            let mut fills = vec![];
            art.walk(&mut |n| fills.push(n.appearance.fill_paint()));
            fills.retain(|f| !f.is_none());
            fills
        })
    };
    assert_eq!(fills(&first), [Paint::solid(Color::BLACK)], "the earlier read in its own settings");
    assert_eq!(fills(&second), [Paint::solid(Color::rgb(0.0, 0.0, 1.0))], "a new read in the other settings");
}

/// Halftone dots of a live object that holds a white stroke and a placed file take the colors that
/// the file has in the active color settings, though nothing drew it in them before.
#[test]
fn halftone_dots_of_a_live_object_read_its_placed_file_in_the_active_color_settings() {
    if !super::in_own_process("tests::placed_document::halftone_dots_of_a_live_object_read_its_placed_file_in_the_active_color_settings") {
        return;
    }
    use vectorcraft_color::cms;
    use vectorcraft_effects::addons::halftone::Halftone;
    let _serial = serial();
    let (d, placed, [first, second]) = placed_with_earlier_color_read("halftone-uncached-inks");
    let white = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 1.0);
    let stroked = Arc::new(Node::path(NodeId(51), shapes::rectangle(Rect::new(14.0, 14.0, 20.0, 20.0)), white));
    let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![placed, stroked], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
        (*rows, *cols) = (1, 1);
    }
    let repeat = Node::new(NodeId(60), NodeKind::Repeat(spec));
    let ht = Halftone::from_params(&serde_json::json!({"frequency": 18, "angle": 0, "fromArt": true, "clip": false}));
    let bounds = Rect::new(10.0, 10.0, 90.0, 50.0);
    let (region, scale) = ht.plan(bounds).unwrap();
    // Whether there are black dots, and whether there are blue ones.
    let dots = |settings: &Arc<cms::Cms>| {
        cms::with_active(settings.clone(), || {
            let read = crate::addons::halftone::read(&d, vec![repeat.clone()], &ht, region, scale, false).unwrap();
            assert_eq!((read.below.len() + read.above.len(), read.uncut), (1, false), "the white stroke is taken out");
            let colors: Vec<[f32; 3]> = read.layers(&ht, bounds).0.iter().map(|(_, color)| color.to_rgb()).collect();
            let dark = |[r, g, _]: &[f32; 3]| r.max(*g) < 0.2;
            (colors.iter().any(|c| dark(c) && c[2] < 0.2), colors.iter().any(|c| dark(c) && c[2] > 0.8))
        })
    };
    assert_eq!(dots(&first), (true, false), "the earlier read in its own settings");
    assert_eq!(dots(&second), (false, true), "a new read in the other settings");
}

/// Display placement preserves the source mode used by pixel effects, including its fourth channel.
#[test]
fn placed_bitmaps_keep_the_source_effect_color_mode() {
    use vectorcraft_doc::{ColorMode, Effect};
    let picture = |mode, angle| {
        let mut d = Document::new_with_mode(64.0, 64.0, mode);
        let mut art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 64.0, 64.0)),
            Appearance::basic(Paint::solid(Color::gray(0.5)), Paint::None, 0.0),
        );
        art.appearance.effects.push(Effect {
            id: "pixelate.colorHalftone".into(),
            params: serde_json::json!({"maxRadius": 4, "channel4": angle}),
            visible: true,
        });
        placed_document::render_inside(&mut Renderer::new(), &d, &Arc::new(art), 64, 64, Affine::IDENTITY, false).unwrap().pixels
    };
    assert_ne!(picture(ColorMode::Cmyk, 45), picture(ColorMode::Cmyk, 30), "a CMYK effect keeps its fourth channel");
    assert_eq!(picture(ColorMode::Rgb, 45), picture(ColorMode::Rgb, 30), "an RGB effect has no fourth channel");
    let d = Document::new_with_mode(64.0, 64.0, ColorMode::Cmyk);
    let empty = Arc::new(Node::group(NodeId(999), Vec::new()));
    let blank = placed_document::render_inside(&mut Renderer::new(), &d, &empty, 64, 64, Affine::IDENTITY, false).unwrap();
    assert_eq!(blank.pixel(32, 32), [0; 4], "missing art stays transparent in display ink");
}

#[test]
fn exhausted_placed_output_budget_keeps_loaded_art_past_the_frame() {
    let _serial = serial();
    for bytes in [b"tall".as_slice(), b"tall-clipped", b"bad"] {
        let key = format!("budget-extent-{}", String::from_utf8_lossy(bytes));
        let d = doc_with(&key, bytes);
        let top = d.layers[0].children().unwrap()[0].clone();
        let frame = top.geometric_bounds().unwrap();
        for budget in [0, 1] {
            let unread = crate::fx::effect_cull_bounds_with_budget(&d.symbol_boxes(), &top, budget).unwrap();
            assert_eq!(unread, frame, "unread placements keep their frame");
        }
        let prepared = d.with_placed_art();
        let symbols = prepared.symbol_boxes();
        let precise = crate::fx::effect_cull_bounds_with_budget(&symbols, &top, 1).unwrap();
        let exhausted = crate::fx::effect_cull_bounds_with_budget(&symbols, &top, 0).unwrap();
        assert!(exhausted.union(precise) == exhausted, "exhaustion contains loaded paint in both dimensions: {exhausted:?}, {precise:?}");
        assert_eq!(precise.y1 > frame.y1, bytes == b"tall", "only unclipped loaded art extends below the frame");
        assert_eq!(exhausted, crate::fx::effect_cull_bounds_with_budget(&symbols, &top, 0).unwrap(), "repeated fallback keeps the extent");
        let mut shifted = top.as_ref().clone();
        shifted.id = NodeId(9001);
        shifted.transform(Affine::translate((0.0, 100.0)), true);
        let repeated = Node::group(NodeId(9002), vec![top.clone(), Arc::new(shifted)]);
        let repeated_bounds = crate::fx::effect_cull_bounds_with_budget(&symbols, &repeated, 0).unwrap();
        assert!(repeated_bounds.union(exhausted) == repeated_bounds, "the shared extent includes the first placement");
        assert!(repeated_bounds.y1 >= precise.y1 + 100.0, "the cached extent follows the second placement");
        let mut symbol_doc = prepared.clone().into_owned();
        symbol_doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Budget placement".into(), art: top.clone() });
        let instance = Node::new(NodeId(9003), NodeKind::SymbolInstance { symbol: "Budget placement".into(), xf: Affine::IDENTITY });
        for budget in [0, 1] {
            let fallback = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &instance, budget).unwrap();
            assert!(fallback.union(precise) == fallback, "symbol fallback keeps the loaded placement's painted reach: {fallback:?}, {precise:?}");
        }

        let mut shifted_symbol = instance.clone();
        shifted_symbol.transform(Affine::translate((0.0, 100.0)), true);
        let symbols_twice = Node::group(NodeId(9004), vec![Arc::new(instance.clone()), Arc::new(shifted_symbol)]);
        let shared = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &symbols_twice, 0).unwrap();
        assert!(shared.y1 >= precise.y1 + 100.0, "cached symbol extents follow each placement");
        symbol_doc.set_symbol_nine_slice("Budget placement", Some(vectorcraft_doc::SymbolNineSlice::default()));
        for xf in [Affine::IDENTITY, Affine::scale_non_uniform(1.5, 2.0)] {
            let mut guided = instance.clone();
            guided.transform(xf, true);
            let precise = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &guided, 1).unwrap();
            let fallback = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &guided, 0).unwrap();
            assert!(fallback.union(precise) == fallback, "guided symbol fallback contains the loaded placements: {fallback:?}, {precise:?}");
        }
        if bytes == b"tall" {
            let mut stroked = instance.clone();
            stroked.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 50.0).into();
            let precise = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &stroked, 1).unwrap();
            let fallback = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &stroked, 0).unwrap();
            assert!(fallback.union(precise) == fallback, "the instance's own stroke stays around loaded art beyond the frame");

            let source =
                Node::path(NodeId(9100), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, Paint::None, 50.0));
            symbol_doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Override extent".into(), art: Arc::new(source.clone()) });
            let ordinary = Node::new(NodeId(9101), NodeKind::SymbolInstance { symbol: "Override extent".into(), xf: Affine::IDENTITY });
            let mut painted = ordinary.clone();
            painted.id = NodeId(9102);
            painted
                .extras_mut()
                .symbol_overrides
                .push(vectorcraft_doc::symbol_overrides::SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() });
            let mut filled = ordinary.clone();
            filled.id = NodeId(9104);
            filled
                .extras_mut()
                .symbol_overrides
                .push(vectorcraft_doc::symbol_overrides::SymbolOverride { fill: Some(Paint::solid(Color::BLACK)), ..Default::default() });
            let art = vectorcraft_doc::symbol_overrides::dynamic_art(&source, &painted);
            let wide = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &art, 0).unwrap();
            assert!(wide.height() > source.geometric_bounds().unwrap().height(), "the override strokes past the source geometry");
            let pair = Node::group(NodeId(9103), vec![Arc::new(ordinary), Arc::new(filled), Arc::new(painted)]);
            let shared = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &pair, 0).unwrap();
            assert!(shared.union(wide) == shared, "a different instance's override gets its own source measurement: {shared:?}, {wide:?}");

            for (id, params) in [
                ("distort.transform", serde_json::json!({"moveH": 30, "moveV": 20})),
                ("stylize.dropShadow", serde_json::json!({"x": 30, "y": 20, "blur": 0})),
            ] {
                let mut effected = top.as_ref().clone();
                effected.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: params.clone(), visible: true });
                let precise = crate::fx::effect_cull_bounds_with_budget(&symbols, &effected, 1).unwrap();
                let fallback = crate::fx::effect_cull_bounds_with_budget(&symbols, &effected, 0).unwrap();
                assert!(fallback.union(precise) == fallback, "fallback keeps the placement's own effect: {id}, {precise:?}, {fallback:?}");
                let mut effected_symbol = instance.clone();
                effected_symbol.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
                let precise = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &effected_symbol, 1).unwrap();
                let fallback = crate::fx::effect_cull_bounds_with_budget(&symbol_doc.symbol_boxes(), &effected_symbol, 0).unwrap();
                assert!(fallback.union(precise) == fallback, "symbol fallback keeps its own effect: {id}, {precise:?}, {fallback:?}");
            }
        }
    }
}

#[test]
fn exhausted_placed_output_budget_stops_recursive_files() {
    let _serial = serial();
    let d = doc_with("recursive-output-budget", b"loop");
    let prepared = d.with_placed_art();
    let top = &d.layers[0].children().unwrap()[0];
    let frame = top.geometric_bounds().unwrap();
    let bounds = crate::fx::effect_cull_bounds_with_budget(&prepared.symbol_boxes(), top, 0).unwrap();
    assert!(bounds.union(frame) == bounds, "recursive fallback includes the outer painted page");
    assert!(
        bounds.width() <= d.artboards[0].rect.width() && bounds.height() <= d.artboards[0].rect.height(),
        "smaller nested pages stay inside the document: {bounds:?}"
    );
}

#[test]
fn raster_only_placed_output_measures_loaded_art_at_each_budget() {
    let _serial = serial();
    for (bytes, rasterized) in [
        (b"tall".as_slice(), false),
        (b"tall-clipped".as_slice(), false),
        (b"bad".as_slice(), false),
        (b"tall".as_slice(), true),
        (b"nested-extent".as_slice(), true),
        (b"bad".as_slice(), true),
    ] {
        let d = doc_with(&format!("raster-only-extent-{}-{rasterized}", String::from_utf8_lossy(bytes)), bytes);
        let prepared = d.with_placed_art();
        let mut top = (**d.layers[0].children().unwrap().first().unwrap()).clone();
        top.appearance.effects.push(vectorcraft_doc::Effect {
            id: if rasterized { "rasterize" } else { "stylize.dropShadow" }.into(),
            params: if rasterized {
                serde_json::json!({"background": "white"})
            } else {
                serde_json::json!({"x": 0, "y": 20, "blur": 0, "opacity": 100})
            },
            visible: true,
        });
        let symbols = prepared.symbol_boxes();
        let source = if let NodeKind::PlacedDocument(p) = &top.kind { p.art(&top) } else { panic!("expected a placed document node") };
        let expected = source.iter().fold(None, |acc, art| craft_geom::union_opt(acc, crate::effect_bounds(&symbols, art)));
        for budget in [0, 1, 2] {
            let bounds = crate::fx::effect_cull_bounds_with_budget(&symbols, &top, budget).unwrap();
            if let Some(paint) = expected {
                assert!(
                    bounds.y1 >= paint.y1 + if rasterized { 0.0 } else { 20.0 },
                    "loaded art and its raster effect fit at budget {budget}, rasterized {rasterized}: {bounds:?}, {paint:?}"
                );
            } else {
                assert!(bounds.union(top.geometric_bounds().unwrap()) == bounds, "unavailable files keep their frame");
            }
        }
    }
}

#[test]
fn exhausted_nested_placements_keep_prepared_read_keys() {
    let _serial = serial();
    for bytes in [b"nested-extent".as_slice(), b"nested-extent-symbol", b"nested-extent-bad"] {
        let d = doc_with(&format!("nested-output-{}", String::from_utf8_lossy(bytes)), bytes);
        let prepared = d.with_placed_art();
        let symbols = prepared.symbol_boxes();
        let top = d.layers[0].children().unwrap().first().unwrap();
        let precise = crate::fx::effect_cull_bounds_with_budget(&symbols, top, 3).unwrap();
        assert_eq!(
            precise.y1 > top.geometric_bounds().unwrap().y1,
            !bytes.ends_with(b"bad"),
            "only loaded nested paint reaches past the outer frame"
        );
        for budget in [0, 1, 2] {
            let bounds = crate::fx::effect_cull_bounds_with_budget(&symbols, top, budget).unwrap();
            assert!(bounds.union(precise) == bounds, "exhausted nested bounds keep prepared paint at budget {budget}: {bounds:?}, {precise:?}");
        }
        let moved = Affine::translate((0.0, 100.0));
        let mut last = (**top).clone();
        last.id = NodeId(9201);
        last.transform(moved, true);
        let mut placements = vec![top.clone(); 257];
        placements.push(Arc::new(last));
        let many = Node::group(NodeId(9200), placements);
        let bounds = crate::fx::effect_cull_bounds_with_budget(&symbols, &many, 256).unwrap();
        let last_paint = moved.transform_rect_bbox(precise);
        assert!(bounds.union(last_paint) == bounds, "the last placement's distinct paint survives the exhausted shared budget");
    }
}

#[test]
fn a_document_that_places_itself_several_times_draws_a_bounded_number_of_placements() {
    let _serial = serial();
    // Four placements of the file in itself, eight levels deep, are tens of thousands of draws.
    let d = doc_with("fan-1", b"fan");
    placed_document::EXPANDED.with(|n| n.set(0));
    let r = render(&d, false);
    let drawn = placed_document::EXPANDED.with(|n| n.get());
    assert!(drawn > 100, "the placements are drawn from their file: {drawn}");
    assert!(drawn <= u64::from(placed_document::MAX_PLACED_EXPANSIONS), "drawn {drawn} times");
    assert_eq!(&r.pixel(50, 30)[..3], &[0, 0, 255]);
}

#[test]
fn cold_sibling_pattern_tiles_do_not_each_get_a_placement_allowance() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    for (key, x) in [("fan-pattern-left", 0.0), ("fan-pattern-right", 50.0)] {
        d.images.insert(key.into(), ImageBlob::new("application/json", b"fan".to_vec()));
        let art = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::IDENTITY);
        let mut def = vectorcraft_doc::pattern::PatternDef::new(key, vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 40.0, 20.0);
        d.patterns.push(def);
        let fill = vectorcraft_doc::pattern::pattern_paint(key);
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0));
        d.insert(Some(layer), 0, n).unwrap();
    }
    placed_document::EXPANDED.with(|n| n.set(0));
    let _ = render(&d, false);
    let draws = placed_document::EXPANDED.with(|n| n.get());
    assert!(draws > 100 && draws <= u64::from(placed_document::MAX_PLACED_EXPANSIONS), "expanded {draws} placements");
}

#[test]
fn repeated_pattern_fills_share_one_nested_tile_admission() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_loader(gated_blue_page);
    let mut d = Document::new(100.0, 100.0);
    let key = "shared-placement-pattern-tile";
    d.images.insert(key.into(), ImageBlob::new("application/json", b"wide 3".to_vec()));
    let art = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::IDENTITY);
    let mut def = vectorcraft_doc::pattern::PatternDef::new(key, vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 40.0, 20.0);
    d.patterns.push(def);
    let layer = d.layers[0].id;
    for i in 0..8 {
        let x = f64::from(i) * 10.0;
        let fill = vectorcraft_doc::pattern::pattern_paint(key);
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0));
        d.insert(Some(layer), i as usize, n).unwrap();
    }
    let d = d.with_placed_art();
    let opts = RenderOptions { progressive_placed: false, ..Default::default() };
    let limit = placed_document::PLACEMENT_LIMIT.replace(4);
    let before = placed_document::refused_placed_expansions();
    let expanded = placed_document::EXPANDED.get();
    let mut r = Renderer::new();
    let cold = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(placed_document::EXPANDED.get() - expanded >= 3, "the tile's real nested artwork is drawn");
    assert_eq!(placed_document::refused_placed_expansions(), before, "eight fills reuse one three-placement tile");
    let warm = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(placed_document::refused_placed_expansions(), before);
    assert_eq!(warm.pixels, cold.pixels);

    // A warm cache is not a grant for the next frame.
    placed_document::PLACEMENT_LIMIT.set(2);
    let _ = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    placed_document::PLACEMENT_LIMIT.set(limit);
    assert!(placed_document::refused_placed_expansions() > before, "a new frame with only two admissions cannot reuse the complete tile");
}

#[test]
fn an_inline_bitmap_with_refused_nested_placements_is_not_kept() {
    let _serial = serial();
    settle();
    let key = "placement-budget-inline-1";
    let d = doc_with(key, b"wide 2");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let blob = d.images[key].clone();
    {
        let _frame = placed_document::ExpansionFrame::begin();
        let mut budget = placed_document::Expansions::default();
        let limit = placed_document::PLACEMENT_LIMIT.replace(2);
        assert!(budget.admit(0));
        let before = placed_document::refused_placed_expansions();
        placed_document::make_here(p, blob.clone(), 2.0, Box::new(|make| make()));
        assert_eq!(placed_document::refused_placed_expansions(), before, "discarded work does not report a drawing refusal");
        assert_eq!(budget.snapshot().admitted(), 1, "discarded work restores the earlier sibling's allowance");
        placed_document::PLACEMENT_LIMIT.set(limit);
        assert!(!placed_document::bitmap_kept_for(key), "an incomplete bitmap cannot be kept");
        assert!(!placed_document::failed_for(key), "a later frame may retry");
        assert!(!placed_document::bitmap_unkept_for(key), "the inherited allowance is only temporarily exhausted");
        assert!(!placed_document::pending_for(key));
    }
    placed_document::make_here(p, blob, 2.0, Box::new(|make| make()));
    assert!(placed_document::bitmap_kept_for(key), "a later frame with room can make the bitmap");
}

#[test]
fn rasterize_bands_share_nested_placement_work() {
    let _serial = serial();
    let mut d = doc_with("wide-rasterize-1", b"wide 1000");
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
        id: "rasterize".into(),
        params: serde_json::json!({"background": "transparent", "useDocumentResolution": false, "resolution": 720}),
        visible: true,
    });
    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let render = || {
        let mut r = Renderer::new();
        r.threads = 0;
        r.render(&d, 100, 100, Affine::IDENTITY, &opts)
    };
    let whole = render();
    let before = placed_document::refused_placed_expansions();
    let draws = crate::fx::RASTERIZED.get();
    let fallbacks = crate::rasterize_band_fallbacks();
    let budget = crate::fx::RASTERIZE_BUDGET.replace(50_000.0);
    let banded = render();
    crate::fx::RASTERIZE_BUDGET.set(budget);
    assert!(crate::fx::RASTERIZED.get() - draws > 4, "the bands must request more than 4096 placements altogether");
    assert_eq!(placed_document::refused_placed_expansions(), before);
    assert_eq!(crate::rasterize_band_fallbacks(), fallbacks, "the banded render was kept, not retried at frame resolution");
    assert_eq!(banded.pixels, whole.pixels);
}

#[test]
fn both_editor_visibility_passes_replay_the_nested_placement_allowance() {
    let _serial = serial();
    let mut d = doc_with("wide-visibility-1", b"wide 2049");
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let mut guide = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(45.0, 25.0, 55.0, 35.0)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let mut marks = Node::group(d.alloc_id(), vec![Arc::new(guide)]);
    marks.blend = vectorcraft_color::BlendMode::Multiply;
    d.insert(Some(d.layers[0].id), 0, marks).unwrap();
    let proof = crate::proof::ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
    let opts = RenderOptions {
        proof: Some(proof),
        overprint_preview: true,
        artboards: true,
        color_single_plate: true,
        guide: ([0; 3], false),
        ..Default::default()
    };
    placed_document::EXPANDED.with(|n| n.set(0));
    let before = placed_document::refused_placed_expansions();
    let _ = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(placed_document::EXPANDED.with(|n| n.get()) >= 2049 * 3, "display and the visibility passes visit the nested art");
    assert_eq!(placed_document::refused_placed_expansions(), before, "each visibility pass has the same allowance");
}

#[test]
fn a_bitmap_exhausting_a_fresh_placement_allowance_falls_back_to_exact_drawing() {
    let _serial = serial();
    settle();
    let key = "placement-budget-fresh-1";
    let d = doc_with(key, b"wide 4");
    let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(50)).map(|n| &n.kind) else { panic!("a placed document") };
    let limit = placed_document::PLACEMENT_LIMIT.replace(2);
    let before = placed_document::refused_placed_expansions();
    let generation = placed_document::generation();
    placed_document::make_here(p, d.images[key].clone(), 2.0, Box::new(|make| make()));
    placed_document::PLACEMENT_LIMIT.set(limit);
    assert!(placed_document::refused_placed_expansions() > before);
    assert!(placed_document::bitmap_unkept_for(key));
    assert!(!placed_document::bitmap_kept_for(key));
    assert!(!placed_document::failed_for(key));
    assert!(!placed_document::pending_for(key));
    assert!(placed_document::generation() > generation, "the display is notified of the exact-draw fallback");
    let _ = render(&d, true);
    assert_eq!(placed_document::scheduled(key), 0, "no further failing bitmap job is queued");
}

/// A transparent Bitmap inside a CMYK effect reads both of its own ink planes; neither
/// consumes the other plane's nested-placement visits. The page's ink passes replay too.
#[test]
fn transparent_bitmap_ink_passes_replay_nested_placement_work() {
    let _serial = serial();
    let mut d = doc_with("placement-budget-bitmap-inks-1", b"wide 4");
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.node_mut(NodeId(50)).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
        id: "rasterize".into(),
        params: serde_json::json!({"background": "transparent", "colorModel": "bitmap", "useDocumentResolution": false, "resolution": 72}),
        visible: true,
    });
    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let limit = placed_document::PLACEMENT_LIMIT.replace(5);
    let before = placed_document::refused_placed_expansions();
    placed_document::EXPANDED.with(|n| n.set(0));
    let mut r = Renderer::new();
    r.threads = 0;
    let _ = r.render_region_inks(&d, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, &opts);
    placed_document::PLACEMENT_LIMIT.set(limit);
    assert!(placed_document::EXPANDED.with(|n| n.get()) >= 8, "at least both ink draws visit the placements");
    assert_eq!(placed_document::refused_placed_expansions(), before);
}

#[test]
fn inline_bitmap_refusal_draws_exactly_instead_of_a_placeholder() {
    let _serial = serial();
    settle();
    let key = "placement-budget-inline-exact-1";
    let d = doc_with(key, b"wide 2");
    placed_document::make_here_for(key);
    let draw = |progressive| {
        let _frame = placed_document::ExpansionFrame::begin();
        let limit = placed_document::PLACEMENT_LIMIT.replace(2);
        let mut budget = placed_document::Expansions::default();
        assert!(budget.admit(0));
        let before = placed_document::refused_placed_expansions();
        let image = render(&d, progressive);
        let refusals = placed_document::refused_placed_expansions() - before;
        let admitted = budget.snapshot().admitted();
        placed_document::PLACEMENT_LIMIT.set(limit);
        (image, refusals, admitted)
    };
    let (inline, refused, admitted) = draw(true);
    assert_eq!(placed_document::scheduled(key), 1, "the inline bitmap was attempted");
    assert!(!placed_document::bitmap_unkept_for(key), "the inherited limit is not permanent");
    assert!(!placed_document::bitmap_kept_for(key));
    let (exact, exact_refused, exact_admitted) = draw(false);
    assert_eq!(inline.pixels, exact.pixels, "a declined bitmap draws the exact fallback");
    assert_eq!((refused, admitted), (exact_refused, exact_admitted));
    assert_eq!(admitted, 2);
    assert!(refused > 0, "the exact fallback itself reaches the limit");
}

#[test]
fn repeated_knockout_and_blending_groups_share_placement_admissions() {
    let _serial = serial();
    for knockout in [true, false] {
        let key = format!("placement-budget-repeated-group-{knockout}");
        let d = doc_with(&key, b"wide 3");
        let d = remade(d, |d, placed| {
            let mut placed = Arc::unwrap_or_clone(placed);
            placed.opacity = 0.6;
            if !knockout {
                placed.blend = vectorcraft_color::BlendMode::Multiply;
            }
            let back = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(5.0, 5.0, 95.0, 55.0)),
                Appearance::basic(Paint::solid(Color::rgb(0.8, 0.7, 0.1)), Paint::None, 0.0),
            );
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(back), Arc::new(placed)]);
            if knockout {
                group.knockout = vectorcraft_doc::Knockout::On;
            } else {
                group.blend = vectorcraft_color::BlendMode::Multiply;
            }
            group
        });
        let d = d.with_placed_art();
        let limit = placed_document::PLACEMENT_LIMIT.replace(3);
        let before = placed_document::refused_placed_expansions();
        placed_document::EXPANDED.set(0);
        let capped = render(&d, false);
        assert!(placed_document::EXPANDED.get() >= 6, "both group passes draw the nested placements");
        assert_eq!(placed_document::refused_placed_expansions(), before, "the repeated pass does not spend the allowance twice");
        placed_document::PLACEMENT_LIMIT.set(limit);
        assert_eq!(capped.pixels, render(&d, false).pixels);
    }
}

#[test]
fn nested_placement_refusal_marks_the_canvas_frame_as_view_sized() {
    let _serial = serial();
    let d = doc_with("placement-budget-view-sized", b"wide 3");
    let opts = RenderOptions { progressive_placed: false, ..Default::default() };
    let limit = placed_document::PLACEMENT_LIMIT.replace(2);
    let before = placed_document::refused_placed_expansions();
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    placed_document::PLACEMENT_LIMIT.set(limit);
    assert!(placed_document::refused_placed_expansions() > before);
    assert!(r.stats.view_sized > 0, "a refused frame cannot be reused for newly visible strips");
    assert_eq!(r.stats.placement_refusals, placed_document::refused_placed_expansions() - before);
    assert!(r.stats.view_sized_bounds().is_none());
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(r.stats.placement_refusals, 0, "a later frame with enough allowance resets the count");
}

/// A colour halftone's cold CMY/K sample is nested in the same admission
/// frame as ordinary placed art. It must not return earlier siblings' spent
/// visits, even when the next sibling has the same placement identity.
#[test]
fn colour_halftone_sampling_preserves_enclosing_placement_visits() {
    let _serial = serial();
    let mut d = doc_with("placement-budget-colour-halftone", b"wide 2");
    let art = d.remove(NodeId(50)).unwrap();
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nested".into(), art });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nested".into(), xf: Affine::IDENTITY });
    d.insert(Some(d.layers[0].id), 0, instance).unwrap();

    let mut dots = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(1.0, 1.0, 23.0, 19.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.2, 0.4, 0.8)), Paint::None, 0.0),
    );
    dots.appearance.effects.push(vectorcraft_doc::Effect {
        id: vectorcraft_effects::addons::halftone::HALFTONE.into(),
        params: serde_json::json!({"frequency": 6, "mode": "cmyk", "clip": false}),
        visible: true,
    });
    let d = d.with_placed_art();
    let _frame = placed_document::ExpansionFrame::begin();
    let limit = placed_document::PLACEMENT_LIMIT.replace(3);
    let before = placed_document::refused_placed_expansions();
    placed_document::EXPANDED.set(0);
    let budget = placed_document::Expansions::default();

    // Draw the instance, sample the intervening live effect, then draw an
    // identical instance. Keeping the enclosing frame open makes the nested
    // sample share the actual admission table, just as it does on the page.
    let _ = render(&d, false);
    assert_eq!(budget.snapshot().admitted(), 2);
    assert_eq!(placed_document::EXPANDED.get(), 2);
    let sampled = crate::addons::halftone::SAMPLED.get();
    assert!(crate::addons::halftone::art(&d, &dots).is_some());
    assert!(crate::addons::halftone::SAMPLED.get() > sampled, "the colour sample was cold");
    assert_eq!(budget.snapshot().admitted(), 2);
    assert_eq!(placed_document::refused_placed_expansions(), before);

    let _ = render(&d, false);
    placed_document::PLACEMENT_LIMIT.set(limit);
    assert_eq!(budget.snapshot().admitted(), 3, "the later sibling must pay for its own visit");
    assert_eq!(placed_document::EXPANDED.get(), 3, "only three actual nested placements are admitted");
    assert_eq!(placed_document::refused_placed_expansions(), before + 1);
}

/// A preview does not expand a file, whether the linked source is missing or
/// the embedded file cannot be decoded. Enough of either preview to exhaust
/// the old counter must leave the following readable file's art visible.
#[test]
fn missing_nested_previews_do_not_spend_placement_admissions() {
    let _serial = serial();
    vectorcraft_doc::placed_document::set_file_reader(read_draft_files_again);
    let key = "placement-budget-missing-outer";
    let doc = doc_with(key, b"placement-budget-missing-outer");
    let NodeKind::PlacedDocument(p) = &doc.node(NodeId(50)).unwrap().kind else { panic!("a placed file") };
    let mut file = Document::new(40.0, 20.0);
    let missing = "later-missing-placement-budget";
    let invalid = "placement-budget-invalid-embedded";
    let readable = "placement-budget-readable";
    file.images.insert(missing.into(), white_preview());
    let mut bad = ImageBlob::new("application/json", b"bad placement-budget".to_vec());
    bad.proxy = Some(white_preview().bytes);
    assert!(!bad.is_proxy());
    file.images.insert(invalid.into(), bad);
    file.images.insert(readable.into(), ImageBlob::new("application/json", b"blue".to_vec()));
    let mut children = Vec::new();
    for key in [missing, invalid] {
        for _ in 0..6 {
            children.push(Arc::new(placed_node(100 + children.len() as u64, key, 40.0, 20.0, Affine::IDENTITY)));
        }
    }
    children.push(Arc::new(placed_node(100 + children.len() as u64, readable, 40.0, 20.0, Affine::IDENTITY)));
    let art = Node::group(NodeId(0), children);
    vectorcraft_doc::placed_document::prime(p, doc.images[key].bytes.clone(), (file, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
    let limit = placed_document::PLACEMENT_LIMIT.replace(4);
    let prepared = doc.with_placed_art();
    for input in [&doc, prepared.as_ref()] {
        let _output = vectorcraft_doc::placed_document::OutputReads::begin();
        let _frame = placed_document::ExpansionFrame::begin();
        let before = placed_document::refused_placed_expansions();
        let drawn = render(input, false);
        assert_eq!(drawn.pixel(50, 30), [0, 0, 255, 255], "the last readable file draws over the white previews");
        assert_eq!(placed_document::refused_placed_expansions(), before, "previews never cause a drawing-limit warning");
        assert_eq!(placed_document::Expansions::default().snapshot().admitted(), 1, "only the readable nested file expands");
    }
    placed_document::PLACEMENT_LIMIT.set(limit);
}

/// A complete halftone sample still spends placement work. Redrawing the same
/// document with the same renderer must not give a later placement more room.
#[test]
fn halftone_sampling_spends_the_same_placement_work_on_each_draw() {
    let _serial = serial();
    let d = doc_with("placement-budget-halftone-cache", b"wide 3");
    let mut d = remade(d, |d, placed| {
        let mut group = Node::group(d.alloc_id(), vec![placed]);
        group.appearance.effects.push(vectorcraft_doc::Effect {
            id: vectorcraft_effects::addons::halftone::HALFTONE.into(),
            params: serde_json::json!({"frequency": 6, "clip": false}),
            visible: true,
        });
        group
    });
    let key = "placement-budget-halftone-later";
    d.images.insert(key.into(), ImageBlob::new("application/json", b"wide 3".to_vec()));
    let later = placed_node(d.alloc_id().0, key, 40.0, 20.0, Affine::translate((10.0, 60.0)) * Affine::scale(2.0));
    d.insert(Some(d.layers[0].id), 1, later).unwrap();
    let d = d.with_placed_art();
    let opts = RenderOptions { progressive_placed: false, ..Default::default() };
    let limit = placed_document::PLACEMENT_LIMIT.replace(5);
    let mut r = Renderer::new();
    let mut draw = || {
        let before = placed_document::refused_placed_expansions();
        let sampled = crate::addons::halftone::SAMPLED.get();
        let image = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert!(crate::addons::halftone::SAMPLED.get() > sampled, "the halftone's placement work is sampled in every frame");
        (image, placed_document::refused_placed_expansions() - before, r.stats.placement_refusals)
    };
    let (first, refused, warnings) = draw();
    let (second, refused_again, warnings_again) = draw();
    placed_document::PLACEMENT_LIMIT.set(limit);
    assert!(refused > 0 && warnings > 0, "the later card reaches the placement limit");
    assert_eq!((refused_again, warnings_again), (refused, warnings));
    assert_eq!(second.pixels, first.pixels, "a warm frame cannot show more nested placements");

    // A measurement of the complete sample can hand its art to the draw
    // within that frame without charging three placements a second time.
    let symbols = d.symbol_boxes();
    let group = &d.layers[0].children().unwrap()[0];
    let _frame = placed_document::ExpansionFrame::begin();
    let budget = placed_document::Expansions::default();
    let measured = r.measured_fx_art(&symbols, group);
    let admitted = budget.snapshot().admitted();
    assert_eq!(admitted, 3);
    let drawn = r.fx_art(&symbols, group, true);
    assert!(Arc::ptr_eq(&measured, &drawn), "the draw uses its already charged measurement");
    assert_eq!(budget.snapshot().admitted(), admitted);
    assert!(
        r.fx_arts.get(&(Arc::as_ptr(group) as usize), r.stamp).is_none(),
        "the placement-dependent sample is not promoted to the persistent effect cache"
    );
}

/// The outline of a feathered group evaluates its child's Vector Halftone.
/// The picture samples that live art again, but the same placements should
/// consume one allowance rather than one for each pass.
#[test]
fn feathered_halftone_group_shares_its_outline_placement_work() {
    halftone_group_shares_its_outline_placement_work("stylize.feather", serde_json::json!({"radius": 3}));
}

#[test]
fn clipped_rasterized_halftone_group_shares_its_outline_placement_work() {
    halftone_group_shares_its_outline_placement_work("rasterize", serde_json::json!({"clippingMask": true, "background": "transparent"}));
}

fn halftone_group_shares_its_outline_placement_work(effect: &str, params: serde_json::Value) {
    let _serial = serial();
    let d = doc_with(&format!("placement-budget-{effect}-halftone"), b"wide 3");
    let d = remade(d, |d, placed| {
        let square = Arc::new(Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(8.0, 8.0, 18.0, 18.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        ));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: square });
        let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY }));
        let mut halftone = Node::group(d.alloc_id(), vec![instance, placed]);
        halftone.appearance.effects.push(vectorcraft_doc::Effect {
            id: vectorcraft_effects::addons::halftone::HALFTONE.into(),
            params: serde_json::json!({"frequency": 6, "clip": false}),
            visible: true,
        });
        let mut parent = Node::group(d.alloc_id(), vec![Arc::new(halftone)]);
        parent.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
        parent
    });
    let d = d.with_placed_art();
    let opts = RenderOptions { progressive_placed: false, ..Default::default() };
    let limit = placed_document::PLACEMENT_LIMIT.replace(4);
    let before = placed_document::refused_placed_expansions();
    let sampled = crate::addons::halftone::SAMPLED.get();
    let mut r = Renderer::new();
    let cold = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(crate::addons::halftone::SAMPLED.get() - sampled >= 2, "both the outline and content sampled the halftone");
    assert_eq!(placed_document::refused_placed_expansions(), before, "three placements fit in the frame allowance of four");
    let warm = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(placed_document::refused_placed_expansions(), before, "a warm frame does not refuse any placement either");
    assert_eq!(warm.pixels, cold.pixels);

    // The same actual render must still refuse work with fewer admissions
    // than its three distinct nested placements, including on a warm renderer.
    placed_document::PLACEMENT_LIMIT.set(2);
    let _ = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    placed_document::PLACEMENT_LIMIT.set(limit);
    assert!(placed_document::refused_placed_expansions() > before, "the measured region cannot bypass the hard placement cap");
}

/// A halftone sample starts its own renderer at sample-local pixel zero,
/// but its placement refusal belongs to the root image's selected sheet.
#[test]
fn halftone_placement_refusal_is_observed_on_the_selected_right_sheet() {
    let _serial = serial();
    let d = doc_with("placement-budget-halftone-right-sheet", b"wide 3");
    let d = remade(d, |d, mut placed| {
        let NodeKind::PlacedDocument(p) = &mut Arc::make_mut(&mut placed).kind else { panic!("expected a linked document") };
        p.xf = Affine::translate((100.0, 0.0)) * p.xf;
        let mut halftone = Node::group(d.alloc_id(), vec![placed]);
        halftone.appearance.effects.push(vectorcraft_doc::Effect {
            id: vectorcraft_effects::addons::halftone::HALFTONE.into(),
            params: serde_json::json!({"frequency": 6, "clip": false}),
            visible: true,
        });
        halftone
    });
    let d = d.with_placed_art();
    let opts = RenderOptions { progressive_placed: false, ..Default::default() };
    let limit = placed_document::PLACEMENT_LIMIT.replace(2);
    let before = placed_document::refused_placed_expansions();
    let sampled = crate::addons::halftone::SAMPLED.get();
    let (_, observed) = placed_document::with_refusal_areas(vec![Rect::new(100.0, 0.0, 200.0, 100.0)], || {
        Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts)
    });
    placed_document::PLACEMENT_LIMIT.set(limit);
    assert!(crate::addons::halftone::SAMPLED.get() > sampled, "the live halftone really sampled");
    assert!(placed_document::refused_placed_expansions() > before, "the sample actually reached the hard limit");
    assert!(observed, "the selected right sheet contains the sample's refused placement");
}
