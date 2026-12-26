//! What the writers write, read back by the reader (`vectorcraft-eps-read`).

use std::sync::Arc;

use craft_geom::{Point, Rect};
use vectorcraft_color::{Color, GradientKind, Paint};
use vectorcraft_doc::{AppearanceItem, Document, LineCap, Node, NodeKind, PatternDef};
use vectorcraft_testkit::raster::{diff, render_artboard};

use crate::{EpsOptions, Level, Preview, import};

/// Every object of the first layer, down through groups, in order.
fn all(d: &Document) -> Vec<Arc<Node>> {
    fn walk(n: &Arc<Node>, out: &mut Vec<Arc<Node>>) {
        out.push(n.clone());
        for c in n.children().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = vec![];
    for n in d.layers[0].children().unwrap() {
        walk(n, &mut out);
    }
    out
}

fn fill(n: &Node) -> Option<&Paint> {
    n.appearance.items.iter().find_map(|i| match i {
        AppearanceItem::Fill(f) => Some(&f.paint),
        _ => None,
    })
}

fn stroke(n: &Node) -> Option<&vectorcraft_doc::StrokeLayer> {
    n.appearance.items.iter().find_map(|i| match i {
        AppearanceItem::Stroke(s) => Some(s),
        _ => None,
    })
}

fn bounds(n: &Node) -> Rect {
    n.geometric_bounds().unwrap()
}

fn near(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() < 0.05)
}

/// The document editing data gives.
struct Read {
    doc: Document,
}

fn read(data: &[u8]) -> Result<Read, String> {
    crate::ai_alone_decoded(data, Default::default(), Default::default()).map(|(doc, _)| Read { doc })
}

fn read_ok(body: &str) -> Read {
    read(stream(body).as_bytes()).unwrap()
}

/// Editing data: header comments (crop marks 0 0 200 100), then `body`.
fn stream(body: &str) -> String {
    format!(
        "%!PS-Adobe-3.0\n%%Creator: test\n%AI5_FileFormat 14.0\n%AI3_Cropmarks: 0 0 200 100\n%%EndComments\n%%BeginProlog\n%%EndProlog\n%%BeginSetup\n%%EndSetup\n{body}\n%%PageTrailer\ngsave annotatepage grestore showpage\n%%Trailer\n%%EOF\n"
    )
}

/// One layer named `L` holding `art`.
fn layer(art: &str) -> String {
    format!("%AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(L) Ln\n0 A\n0 Xw\n{art}\nLB\n%AI5_EndLayer--\n")
}

fn rect_path(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    format!("{x0} {y0} m\n{x0} {y1} L\n{x1} {y1} L\n{x1} {y0} L\n{x0} {y0} L\n")
}

/// Editing data in the version 7 form with the art size around the template box's center (an artboard
/// 200 by 100 from the origin), `setup` (pattern definitions), then `body`.
fn pattern_read7(setup: &str, body: &str) -> Read {
    let data = format!(
        "%!PS-Adobe-3.0\n%%Creator: test\n%AI5_FileFormat 2.0\n%AI5_ArtSize: 200 100\n%AI3_TemplateBox: 100 50 100 50\n%%EndComments\n%%BeginProlog\n%%EndProlog\n%%BeginSetup\n{setup}%%EndSetup\n{body}\n%%PageTrailer\ngsave annotatepage grestore showpage\n%%Trailer\n%%EOF\n"
    );
    read(data.as_bytes()).unwrap()
}

/// One layer named `name` with the version 7 form's ten operands before `Lb`, holding `art`.
fn pattern_layer7(name: &str, art: &str) -> String {
    format!("%AI5_BeginLayer\n1 1 1 1 0 0 0 79 128 255 Lb\n({name}) Ln\n0 A\n{art}LB\n%AI5_EndLayer--\n")
}

/// A definition of `name` in the version 7 form: its 20-point tile, then `layers`, the layer list.
fn pattern7(name: &str, layers: &str) -> String {
    format!("%AI3_BeginPattern: ({name})\n({name}) 0 0 20 20 [\n%AI3_Tile\n{layers}] E\n%AI3_EndPattern\n")
}

/// What the tile of `def` cuts: its art is one group clipped to the tile, and this is what the group
/// holds besides its clipping path.
fn cut_art(def: &PatternDef) -> &[Arc<Node>] {
    let [group] = def.art.as_slice() else { panic!("one group: {:#?}", def.art) };
    let NodeKind::Group { children, clip: true } = &group.kind else { panic!("a clipping group: {group:#?}") };
    let Some((clip, art)) = children.split_first() else { panic!("an empty group") };
    assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }), "{clip:#?}");
    assert_eq!(clip.geometric_bounds(), Some(def.tile));
    art
}

#[test]
fn the_writers_own_output_reads_back() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Dash};
    let mut d = Document::new(200.0, 100.0);
    let layer = d.layers[0].id;
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0);
    let mut red = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 60.0)), look);
    if let Some(AppearanceItem::Stroke(s)) = red.appearance.items.iter_mut().find(|i| matches!(i, AppearanceItem::Stroke(_))) {
        s.dash = Some(Dash { pattern: vec![6.0, 3.0], offset: 0.0, align_corners: false });
        s.cap = LineCap::Round;
    }
    d.insert(Some(layer), 0, red).unwrap();
    let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
    g.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(110.0, 50.0), end: Point::new(190.0, 50.0), aspect: 1.0, focal: None });
    let grad = Node::path(
        d.alloc_id(),
        shapes::ellipse(Rect::new(110.0, 10.0, 190.0, 90.0)),
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
    );
    d.insert(Some(layer), 1, grad).unwrap();
    for level in [Level::Three, Level::Two] {
        let r = d.artboards[0].rect;
        let o = EpsOptions { region: r, origin: Point::new(r.x0, r.y1), preview: Preview::None, level, ..EpsOptions::default() };
        let bytes = crate::export(&d, &o, None, None).unwrap().bytes;
        let back = import(&bytes).unwrap();
        assert!(back.warnings.is_empty(), "{level:?}: {:?}", back.warnings);
        assert_eq!(back.document.artboards[0].rect, Rect::new(0.0, 0.0, 200.0, 100.0));
        let objs = all(&back.document);
        let rect = objs.iter().find(|n| fill(n).is_some_and(|p| p.color() == Some(Color::rgb(1.0, 0.0, 0.0)))).unwrap();
        assert!(near(bounds(rect), Rect::new(10.0, 10.0, 90.0, 60.0)), "{:?}", bounds(rect));
        let st = objs.iter().find_map(|n| stroke(n)).unwrap();
        assert_eq!((st.width, st.cap, st.dash.as_ref().unwrap().pattern.clone()), (4.0, LineCap::Round, vec![6.0, 3.0]));
        // Level 3 writes the gradient as a shading (a gradient again); level 2 as bands.
        let gradients = objs.iter().filter(|n| matches!(fill(n), Some(Paint::Gradient(_)))).count();
        assert_eq!(gradients, usize::from(level == Level::Three), "{level:?}");
    }
}

/// A document with what the writer writes in its own ways: gradients, type, an image with
/// transparent pixels, a clipping group, a spot colour, dashes.
fn rich_doc() -> Document {
    use craft_geom::{Affine, shapes};
    use vectorcraft_color::{Gradient, GradientGeom, GradientPaint, Swatch};
    use vectorcraft_doc::{Appearance, CharStyle, ImageBlob, ImageObject, TextObject};
    let mut d = Document::new(300.0, 200.0);
    let layer = d.layers[0].id;
    let add = |d: &mut Document, n: Node| d.insert(Some(layer), usize::MAX, n).unwrap();
    let solid = |r, g, b| Paint::solid(Color::rgb(r, g, b));
    let n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 60.0)),
        Appearance::basic(solid(1.0, 0.0, 0.0), solid(0.0, 0.0, 1.0), 4.0),
    );
    add(&mut d, n);
    for (kind, r) in [(GradientKind::Linear, Rect::new(110.0, 10.0, 190.0, 90.0)), (GradientKind::Radial, Rect::new(200.0, 10.0, 290.0, 90.0))] {
        let mut g = GradientPaint::new(Gradient { kind, ..Gradient::default() });
        g.geom = Some(GradientGeom::fit(kind, r, 0.0));
        let n = Node::path(d.alloc_id(), shapes::ellipse(r), Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0));
        add(&mut d, n);
    }
    let style = CharStyle { size: 30.0, fill: solid(0.0, 0.5, 0.0), stroke: Paint::None, ..CharStyle::default() };
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 120.0), "Type", style))));
    add(&mut d, n);
    let mut img = image::RgbaImage::new(8, 4);
    for (x, _, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba(if x < 4 { [0, 0, 255, 255] } else { [255, 200, 0, 255] });
    }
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
    d.images.insert("pic".into(), ImageBlob::new("image/png", png));
    let im = ImageObject {
        key: "pic".into(),
        width: 8,
        height: 4,
        xf: Affine::new([10.0, 0.0, 0.0, 10.0, 110.0, 110.0]),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    add(&mut d, n);
    d.swatches.push(Swatch { name: "Spot".into(), paint: Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0)), global: true, spot: true });
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.5, 1.0, 0.0), swatch: Some("Spot".into()), tint: 1.0 };
    let mut clip = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(200.0, 110.0, 290.0, 190.0)), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let mut inner = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(190.0, 100.0, 300.0, 150.0)), Appearance::basic(spot, Paint::None, 0.0));
    inner.appearance.items.push(AppearanceItem::Stroke({
        let mut st = vectorcraft_doc::StrokeLayer::new(solid(0.0, 0.0, 0.0), 2.0);
        st.dash = Some(vectorcraft_doc::Dash { pattern: vec![4.0, 2.0], offset: 0.0, align_corners: false });
        st
    }));
    let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(inner)], clip: true });
    add(&mut d, g);
    d
}

#[test]
fn the_writers_output_reads_back_looking_the_same() {
    let d = rich_doc();
    let r = d.artboards[0].rect;
    let mut renderer = vectorcraft_render::Renderer::new();
    let want = renderer.render_region(&d, r, 1.0, true);
    for level in [Level::Three, Level::Two] {
        let o = EpsOptions { region: r, origin: Point::new(r.x0, r.y1), preview: Preview::None, level, ..EpsOptions::default() };
        let back = import(&crate::export(&d, &o, None, None).unwrap().bytes).unwrap();
        assert!(back.warnings.is_empty(), "{level:?}: {:?}", back.warnings);
        assert!(back.document.swatch("Spot").is_some_and(|s| s.spot), "{level:?}");
        let got = renderer.render_region(&back.document, back.document.artboards[0].rect, 1.0, true);
        assert_eq!((got.width, got.height), (want.width, want.height));
        // Pixels that differ visibly: anti-aliased edges, gradient steps at level 2.
        let off = want.pixels.chunks(4).zip(got.pixels.chunks(4)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 48)).count();
        assert!(off * 100 < want.pixels.len() / 4, "{level:?}: {off} pixels differ");
    }
}

/// The asymmetric tile from @yoriswind's replay for #10320: a 20 × 40 tile whose only art is a
/// 2 × 2 image of four colors over its upper half. Illustrator's data and VectorCraft's with the
/// mark write the image's matrix about the canvas point (here 7941, 7941), `[10 0 0 -10 -7941 7901]`;
/// the legacy control, VectorCraft's data without the mark, writes it in the tile's own space,
/// `[10 0 0 10 0 40]`. All three come in the same: over the upper half, the first row on top. An
/// image mirrored about the tile's y = 0 would land in the lower half with its rows reversed. A
/// period of the tiling then needs one instance of the art (what SVG export places in its pattern),
/// and `.ai` save writes the image once, in the pattern's definition, and reopens it in place.
#[test]
fn a_four_color_image_over_a_tall_tiles_upper_half_keeps_its_place_and_rows() {
    let marker = format!("%{}\n", crate::ai_editing::PATTERN_RASTER_CANVAS);
    let own = crate::ai_editing::CREATOR_TEXT;
    let (about_canvas, in_tile) = ("[ 10 0 0 -10 -7941 7901 ]", "[ 10 0 0 10 0 40 ]");
    // The samples, rows from the top: `zAA` `AzA` / `AAz` `zzA`.
    let (red, green, blue, yellow) = ([122, 65, 65, 255], [65, 122, 65, 255], [65, 65, 122, 255], [122, 122, 65, 255]);
    let opts = crate::ai_editing::AiEditingOptions { title: "Tall".into(), created: Some(0), ..Default::default() };
    for (creator, marker, m) in [("Adobe Illustrator(R) 24.0", "", about_canvas), (own, marker.as_str(), about_canvas), (own, "", in_tile)] {
        let who = format!("{creator} {marker:?}");
        let pattern = format!(
            "%AI3_BeginPattern: (Tall)\n(Tall) 0 0 20 40\n%_0 A\n%_0 Xw\n%_0 Ae\n%_u\n\
             %_%AI5_File:\n%_%AI5_BeginRaster\n%_() 1 XG\n%_/DeviceRGB XN\n%_{m} 2 2 0 Xh\n%_{m} 0 0 2 2 2 2 8 3 0 0 1 0 4 4 0 0\n\
             %_%%BeginData: 15\nXI\nzAAAzAAAzzzA%_%%EndData\n%_XH\n%_%AI5_EndRaster\n%_N\n%_U\nE\n%AI3_EndPattern\n"
        );
        let fill = format!("(Tall) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}f\n", rect_path(10.0, 20.0, 70.0, 80.0));
        let file = stream(&format!("{pattern}{}", layer(&fill)))
            .replacen("%%Creator: test\n", &format!("%%Creator: {creator}\n{marker}"), 1)
            .replace("%%EndComments", "%AI3_TemplateBox: 250.5 -250.5 250.5 -250.5\n%%EndComments");
        let doc = read(file.as_bytes()).unwrap().doc;
        // The color at `p` in the pattern's space, `None` off the image.
        let colors = |doc: &Document| {
            let def = doc.pattern("Tall").unwrap();
            let mut found = vec![];
            let mut stack: Vec<&Node> = def.art.iter().map(|a| a.as_ref()).collect();
            while let Some(n) = stack.pop() {
                match &n.kind {
                    NodeKind::Image(im) => found.push(im.clone()),
                    _ => stack.extend(n.children().into_iter().flatten().map(|c| c.as_ref())),
                }
            }
            let [im] = &found[..] else { panic!("{who}: {:#?}", def.art) };
            let rgba = craft_image_codecs::decode(&doc.images[&im.key].bytes).unwrap().to_rgba8();
            let at = |x: f64, y: f64| {
                let q = im.xf.inverse() * Point::new(x, y);
                ((0.0..2.0).contains(&q.x) && (0.0..2.0).contains(&q.y)).then(|| {
                    let i = (q.y as usize * 2 + q.x as usize) * 4;
                    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
                })
            };
            // The pattern's space is y down: the tile is 0..20 × -40..0, its upper half -40..-20.
            [at(5.0, -35.0), at(15.0, -35.0), at(5.0, -25.0), at(15.0, -25.0), at(5.0, -15.0), at(15.0, -5.0)]
        };
        let want = [Some(red), Some(green), Some(blue), Some(yellow), None, None];
        let def = doc.pattern("Tall").unwrap();
        assert_eq!(def.tile, Rect::new(0.0, -40.0, 20.0, 0.0), "{who}");
        assert_eq!(colors(&doc), want, "{who}");
        let (pw, ph) = def.period();
        assert_eq!(def.offsets_covering(Rect::new(0.0, 0.0, pw, ph)).len(), 1, "{who}");

        let out = crate::ai_editing::export_ai_editing(&doc, &opts).unwrap();
        let program = String::from_utf8_lossy(&out.program);
        assert_eq!(program.matches("%AI5_BeginRaster").count(), 1, "{who}: {:?}", out.warnings);
        let (_, def_text) = program.split_once("%AI3_BeginPattern: (Tall)").unwrap_or_else(|| panic!("{who}: {:?}", out.warnings));
        // The saved document's canvas point of art space's origin is (8091, 8141).
        assert!(def_text.contains("[10 0 0 -10 -8091 8101] 2 2 0 Xh"), "{who}: {def_text}");
        let (private, _) = crate::ai_editing::private_data(&doc, &opts).unwrap();
        let back = crate::ai_alone(&private.data).unwrap().0;
        assert_eq!(colors(&back), want, "{who}, saved and reopened");
    }
}

/// A definition's tile masks its art (#13838): a black square past the tile's right edge isn't drawn
/// over the orange square of the next tile, in either form of a definition. The pattern draws as
/// the one without the black square does, whose art stays as it is, and still does once saved, as a
/// definition again, and reopened.
#[test]
fn a_definitions_art_past_its_tile_is_not_drawn_over_the_next_tile() {
    let filled = format!("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}f\n", rect_path(0.0, 0.0, 200.0, 80.0));
    let operators = |past: &str| {
        let pattern = format!(
            "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 40 40\n%_0 A\n%_0 0 m\n%_40 0 L\n%_40 40 L\n%_0 40 L\n%_n\n\
             %_0 .5 1 0 k\n%_10 10 m\n%_30 10 L\n%_30 30 L\n%_10 30 L\n%_f\n{past}E\n%AI3_EndPattern\n"
        );
        read_ok(&format!("{pattern}{}", layer(&filled))).doc
    };
    let version_7 = |past: &str| {
        let layers = format!("(0 O 0 R 0 .5 1 0 k 0 0 0 1 K) @\n(\r5 5 m\r15 5 L\r15 15 L\r5 15 L\rf\r) &\n{past}");
        pattern_read7(&pattern7("Dots", &layers), &pattern_layer7("Art", &filled)).doc
    };
    let black = "%_0 0 0 1 k\n%_40 0 m\n%_80 0 L\n%_80 40 L\n%_40 40 L\n%_f\n";
    let black_7 = "(0 O 0 R 0 0 0 1 k 0 0 0 1 K) @\n(\r20 0 m\r40 0 L\r40 20 L\r20 20 L\rf\r) &\n";
    let forms = [("operators", operators(""), operators(black), (60, 80)), ("version 7", version_7(""), version_7(black_7), (30, 90))];
    let opts = crate::ai_editing::AiEditingOptions { title: "Dots".into(), created: Some(0), ..Default::default() };
    for (form, plain, past, (x, y)) in forms {
        let plain_art = &plain.pattern("Dots").unwrap().art;
        assert!(plain_art.iter().all(|n| matches!(n.kind, NodeKind::Path { .. })), "{form}: {plain_art:#?}");
        assert_eq!(cut_art(past.pattern("Dots").unwrap()).len(), plain_art.len() + 1, "{form}");
        let want = render_artboard(&plain);
        let orange = want.over_white(x, y);
        assert!(orange[0] > 200 && orange[2] < 100, "{form}: {orange:?}");
        assert!(diff(&want, &render_artboard(&past)).max <= 2, "{form}");

        let (private, _) = crate::ai_editing::private_data(&past, &opts).unwrap();
        let program = crate::ai_editing::export_ai_editing(&past, &opts).unwrap().program;
        assert!(String::from_utf8_lossy(&program).contains("%AI3_BeginPattern: (Dots)"), "{form}: a definition");
        let back = crate::ai_alone(&private.data).unwrap().0;
        cut_art(back.pattern("Dots").unwrap());
        assert!(diff(&want, &render_artboard(&back)).max <= 2, "{form}, saved and reopened");
    }
}
