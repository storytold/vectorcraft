//! An image a file draws more than once is written once, in the `<defs>`, and drawn with `<use>`:
//! in the layers, patterns, symbols and masks alike. The file draws and opens as one that writes
//! the image each time.

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use craft_svg::tree::draw::resvg;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, ImageBlob, ImageObject, LinkInfo, Node, NodeKind, OpacityMask, PatternDef, Symbol};
use vectorcraft_svg::{ExportOptions, ImageMode, ObjectIds, Profile, Styling, export_full, export_full_observing_images, import};

const DATA: &str = "data:image/png;base64,";

/// A 2 × 2 px PNG: red, green, blue and `last`.
fn png(last: [u8; 4]) -> Vec<u8> {
    let rgba = [[255, 0, 0, 255], [0, 160, 0, 255], [0, 0, 255, 255], last].concat();
    let img = craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// A 120 × 120 pt page with the images "pic" and "other".
fn page() -> Document {
    let mut d = Document::new(120.0, 120.0);
    d.images.insert("pic".into(), ImageBlob::png(png([255, 255, 0, 255])));
    d.images.insert("other".into(), ImageBlob::png(png([0, 255, 255, 255])));
    d
}

/// Image `key` drawn 20 pt wide with its corner at (`x`, `y`).
fn picture(d: &mut Document, key: &str, x: f64, y: f64) -> Node {
    let im = ImageObject {
        key: key.into(),
        width: 2,
        height: 2,
        xf: Affine::translate((x, y)) * Affine::scale(10.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))
}

/// Put `n` on top of the default layer.
fn add(d: &mut Document, n: Node) {
    d.insert(d.default_layer(), usize::MAX, n).unwrap();
}

/// A 100 pt square at (10, 10) filled with pattern "Texture" placed by `xf`.
fn patterned(d: &mut Document, xf: Affine) -> Node {
    let paint = Paint::Pattern { pattern: "Texture".into(), xf };
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 110.0)), Appearance::basic(paint, Paint::None, 0.0))
}

/// Pattern "Texture": image "pic" three times across and three times down, each `edit`ed.
fn add_texture(d: &mut Document, edit: impl Fn(&mut Node)) {
    let mut art = vec![];
    for i in 0..9 {
        let mut n = picture(d, "pic", f64::from(i % 3) * 20.0, f64::from(i / 3) * 20.0);
        edit(&mut n);
        art.push(Arc::new(n));
    }
    d.patterns.push(PatternDef::new("Texture", art));
}

/// `d` as SVG with the default options.
fn export(d: &Document) -> String {
    export_full(d, &ExportOptions::default(), None).svg
}

/// `svg` with each `<use>` of an image in the defs replaced by the image itself, as a file that
/// shares none has it.
fn inlined(svg: &str) -> String {
    const MARK: &str = " data-vc-shared-image=\"true\"";
    let mut shared = vec![];
    let mut out = String::new();
    for line in svg.lines() {
        if let Some((head, image)) = line.split_once(MARK) {
            shared.push((head.split('"').nth(1).unwrap().to_string(), image.split_once(" xlink:href").unwrap()));
            continue;
        }
        let of = |id: &str| format!(" xlink:href=\"#{id}\"/>");
        match shared.iter().find(|(id, _)| line.ends_with(&of(id))) {
            Some((id, (size, href))) => {
                let line = line.replacen("<use", "<image", 1);
                out.push_str(line.strip_suffix(&of(id)).unwrap());
                out.push_str(&format!("{size} xlink:href{href}"));
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    assert!(!shared.is_empty(), "{svg}");
    out
}

/// The page's pixels as the SVG renderer (resvg) draws `svg`.
fn drawn(svg: &str) -> Vec<u8> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(120, 120).unwrap();
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    pixmap.data().to_vec()
}

/// What `svg` opens as: each layer's objects with their names and children, and every image,
/// patterns' and symbols' included.
fn opened(svg: &str) -> Vec<String> {
    let d = import(svg).unwrap();
    let mut out = vec![];
    d.walk(|n| out.push(format!("{:?} {:?} {:?}", n.name, n.opacity, n.children().map(Vec::len))));
    d.visit_images(|n, im| out.push(format!("{:?} {} {:?}", n.name, im.key, im.xf)));
    out
}

/// `svg` draws image data `images` times with `uses` `<use>`s, and looks and opens as a file that
/// writes the image each time.
fn check(svg: &str, images: usize, uses: usize) {
    assert_eq!(svg.matches(DATA).count(), images, "{svg}");
    assert_eq!(svg.matches("<use").count(), uses, "{svg}");
    let each = inlined(svg);
    assert_eq!(each.matches("<use").count(), 0, "{each}");
    assert!(each.matches(DATA).count() > images, "{each}");
    let pixels = drawn(svg);
    assert!(pixels.iter().any(|v| *v != 0), "something is drawn: {svg}");
    assert!(pixels == drawn(&each), "drawn differently: {svg}");
    assert_eq!(opened(svg), opened(&each), "{svg}");
}

#[test]
fn placed_copies_share_one_image_and_a_single_image_stays_where_it_is() {
    let mut d = page();
    let mut n = picture(&mut d, "pic", 10.0, 10.0);
    n.name = Some("Photo".into());
    add(&mut d, n);
    let one = export(&d);
    assert_eq!((one.matches(DATA).count(), one.matches("<image").count()), (1, 1), "{one}");
    assert!(!one.contains("<use") && !one.contains("data-vc-shared-image") && !one.contains("<defs"), "{one}");

    for (x, y) in [(40.0, 10.0), (10.0, 40.0), (40.0, 40.0)] {
        let mut n = picture(&mut d, "pic", x, y);
        n.opacity = 0.5;
        add(&mut d, n);
    }
    // Another image, once: it stays where it is drawn, and keeps the id the shared one would take.
    let mut other = picture(&mut d, "other", 80.0, 80.0);
    other.name = Some("image-1".into());
    add(&mut d, other);
    let styles = [Styling::PresentationAttributes, Styling::InlineStyle, Styling::InternalCss, Styling::StyleEntities];
    for (profile, styling) in styles.map(|s| (Profile::Svg11, s)).into_iter().chain([(Profile::Tiny12, Styling::default())]) {
        let svg = export_full(&d, &ExportOptions { profile, styling, ..Default::default() }, None).svg;
        check(&svg, 2, 4);
        assert!(svg.contains("<use id=\"Photo\" transform="), "the object keeps its id: {svg}");
        assert!(svg.contains("<image id=\"image-1\" width="), "{svg}");
    }
    for object_ids in [ObjectIds::Minimal, ObjectIds::Unique] {
        check(&export_full(&d, &ExportOptions { object_ids, ..Default::default() }, None).svg, 2, 4);
    }
    let minified = export_full(&d, &ExportOptions { minify: true, ..Default::default() }, None).svg;
    assert_eq!((minified.matches(DATA).count(), minified.matches("<use").count()), (2, 4), "{minified}");
    assert!(drawn(&minified) == drawn(&export(&d)), "{minified}");
}

/// The image observer hears of every object that shows an image, also of those that share one.
#[test]
fn every_object_that_shares_an_image_is_observed() {
    let mut d = page();
    for (key, x) in [("pic", 10.0), ("pic", 40.0), ("other", 70.0)] {
        let n = picture(&mut d, key, x, 10.0);
        add(&mut d, n);
    }
    let seen = std::cell::RefCell::new(vec![]);
    let observe = |key: &str, _: &ImageBlob| seen.borrow_mut().push(key.to_string());
    let svg = export_full_observing_images(&d, &ExportOptions::default(), None, Some(&observe)).svg;
    assert_eq!(svg.matches(DATA).count(), 2, "{svg}");
    assert_eq!(seen.into_inner(), ["pic", "pic", "other"]);
}

/// The image observer hears only of images that are in the file: an image in the innermost of thirty
/// nested symbols is left out when the blurs on the instances would nest the file too deep to be read.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_image_left_out_with_its_nested_symbol_is_not_observed() {
    for (blurs, want) in [(0, vec!["pic"]), (8, vec![])] {
        let mut d = page();
        let mut art = picture(&mut d, "pic", 10.0, 10.0);
        for level in 0..30 {
            let symbol = format!("Level {level}");
            d.symbols.push(Symbol { name: symbol.clone(), art: Arc::new(art), dynamic: false });
            art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
            let blur = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1.0}), visible: true };
            art.appearance.effects = vec![blur; blurs];
        }
        add(&mut d, art);
        let (svg, seen) = vectorcraft_doc::depth::with_deep_stack(|| {
            let seen = std::cell::RefCell::new(vec![]);
            let observe = |key: &str, _: &ImageBlob| seen.borrow_mut().push(key.to_string());
            let svg = export_full_observing_images(&d, &ExportOptions::default(), None, Some(&observe)).svg;
            (svg, seen.take())
        });
        assert_eq!(svg.contains(DATA), blurs == 0, "{blurs} blurs: {svg}");
        assert_eq!(seen, want, "{blurs} blurs");
    }
}

/// Named images that sit in no named layer open as objects of one layer, not as a layer each, when
/// they share their pixels too.
#[test]
fn named_copies_outside_a_named_layer_open_in_one_layer() {
    let mut d = page();
    for (name, x) in [("Left", 10.0), ("Right", 60.0)] {
        let mut n = picture(&mut d, "pic", x, 10.0);
        n.name = Some(name.into());
        add(&mut d, n);
    }
    let svg = export(&d);
    let layer = svg.split("<g id=\"").nth(1).unwrap().split('"').next().unwrap();
    let svg = svg.replacen(&format!("<g id=\"{layer}\""), "<g", 1);
    check(&svg, 1, 2);
    let back = import(&svg).unwrap();
    assert_eq!(back.layers.len(), 1, "{svg}");
    assert_eq!(back.layers[0].children().map(Vec::len), Some(2), "{svg}");
}

/// Images stored under two keys with the same bytes are one image in the file; an image of the
/// same bytes shown at another size is another.
#[test]
fn images_of_the_same_bytes_share_whatever_their_keys() {
    let mut d = page();
    let same = d.images["pic"].clone();
    d.images.insert("copy".into(), same);
    for (key, x) in [("pic", 10.0), ("copy", 40.0)] {
        let n = picture(&mut d, key, x, 10.0);
        add(&mut d, n);
    }
    check(&export(&d), 1, 2);

    let mut wide = picture(&mut d, "pic", 10.0, 60.0);
    if let NodeKind::Image(im) = &mut wide.kind {
        im.width = 4;
    }
    add(&mut d, wide);
    check(&export(&d), 2, 2);
}

/// A pattern draws its image for every tile that reaches into its period, and is written once for
/// each placement: all of them share the image.
#[test]
fn pattern_tiles_and_placements_share_one_image() {
    let mut d = page();
    add_texture(&mut d, |_| {});
    let first = patterned(&mut d, Affine::IDENTITY);
    add(&mut d, first);
    check(&export(&d), 1, 9);

    let second = patterned(&mut d, Affine::scale(0.5));
    add(&mut d, second);
    let svg = export(&d);
    assert_eq!(svg.matches("<pattern ").count(), 2, "{svg}");
    check(&svg, 1, 18);
}

/// A gray image colorized by its fill is written as a generated PNG, which a pattern's tiles share.
#[test]
fn colorized_images_in_a_pattern_share_one_image() {
    let mut d = page();
    let gray = image::GrayImage::from_raw(2, 2, vec![0, 80, 160, 255]).unwrap();
    let mut bytes = std::io::Cursor::new(vec![]);
    gray.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    d.images.insert("pic".into(), ImageBlob::png(bytes.into_inner()));
    add_texture(&mut d, |n| n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(200, 0, 0)))));
    let square = patterned(&mut d, Affine::IDENTITY);
    add(&mut d, square);
    check(&export(&d), 1, 9);
}

/// A symbol's art, an opacity mask's and a placed image share it.
#[test]
fn symbols_masks_and_layers_share_one_image() {
    let mut d = page();
    let art = picture(&mut d, "pic", 0.0, 0.0);
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    for x in [10.0, 40.0] {
        let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((x, 10.0)) });
        add(&mut d, n);
    }
    let placed = picture(&mut d, "pic", 80.0, 10.0);
    add(&mut d, placed);
    let fill = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 0)), Paint::None, 0.0);
    let mut masked = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 60.0, 30.0, 80.0)), fill);
    let art = picture(&mut d, "pic", 10.0, 60.0);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    add(&mut d, masked);

    let svg = export(&d);
    assert_eq!(svg.matches(DATA).count(), 1, "{svg}");
    // The symbol's art, the placed image, the mask's art; and the instances use the symbol.
    assert_eq!(svg.matches("xlink:href=\"#image-1\"").count(), 3, "{svg}");
    assert_eq!(svg.matches("<use").count(), 5, "{svg}");
    let each = inlined(&svg);
    assert!(drawn(&svg) == drawn(&each), "drawn differently: {svg}");
    assert_eq!(opened(&svg), opened(&each), "{svg}");
}

/// Linked images share their link too. SVG Source shows each object as an element of its own, so
/// it shares none.
#[test]
fn linked_images_share_their_link_but_not_in_svg_source() {
    let mut d = page();
    for (path, x) in [("a.png", 10.0), ("a.png", 40.0), ("b.png", 70.0)] {
        let mut n = picture(&mut d, "pic", x, 10.0);
        if let NodeKind::Image(im) = &mut n.kind {
            im.link = Some(LinkInfo::new(path));
        }
        add(&mut d, n);
    }
    let opts = ExportOptions { images: ImageMode::Link, ..Default::default() };
    let svg = export_full(&d, &opts, None).svg;
    assert_eq!((svg.matches("\"a.png\"").count(), svg.matches("\"b.png\"").count()), (1, 1), "{svg}");
    assert_eq!(svg.matches("<use").count(), 2, "{svg}");
    assert_eq!(opened(&svg), opened(&inlined(&svg)), "{svg}");

    let source = export_full(&d, &ExportOptions { editor_markers: true, ..opts }, None).svg;
    assert_eq!((source.matches("<image").count(), source.matches("\"a.png\"").count()), (3, 2), "{source}");
    assert!(!source.contains("<use"), "{source}");
}
