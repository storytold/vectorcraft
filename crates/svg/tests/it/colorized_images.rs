//! Colorized gray and bilevel image export, checked as pixels as well as markup.

use craft_geom::Affine;
use craft_svg::tree::draw::resvg;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::{Appearance, ColorMode, Document, ImageBlob, ImageObject, LinkInfo, Node, NodeKind, OpacityMask, Symbol};
use vectorcraft_svg::{ExportOptions, ImageMode, Profile, Styling, base64_encode, export_full};

fn bilevel() -> Vec<u8> {
    let entries: [(u16, u16, u32); 9] =
        [(256, 3, 2), (257, 3, 1), (258, 3, 1), (259, 3, 1), (262, 3, 1), (273, 4, 122), (277, 3, 1), (278, 3, 1), (279, 4, 1)];
    let mut out = b"II*\0".to_vec();
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&9u16.to_le_bytes());
    for (tag, kind, value) in entries {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.push(0b0100_0000);
    out
}

fn png(img: image::DynamicImage) -> Vec<u8> {
    // Through the image crate, so a gray image stays gray (colorizing reads gray images only).
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn document(bytes: Vec<u8>, paint: Option<Paint>) -> Document {
    let mut d = Document::new(80.0, 40.0);
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb8(255, 0, 0)), global: true, spot: true });
    d.images.insert("source".into(), ImageBlob::new("image/tiff", bytes));
    let im = ImageObject {
        key: "source".into(),
        width: 2,
        height: 1,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(20.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().pixelated = true;
    n.extras_mut().colorize = paint.map(Box::new);
    d.insert(d.default_layer(), 0, n).unwrap();
    d
}

fn rendered(svg: &str) -> ([u8; 4], [u8; 4]) {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(80, 40).unwrap();
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    let sample = |x| {
        let p = pixmap.pixel(x, 15).unwrap().demultiply();
        [p.red(), p.green(), p.blue(), p.alpha()]
    };
    (sample(15), sample(45))
}

fn samples(svg: &str, points: &[(u32, u32)]) -> Vec<[u8; 4]> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(80, 40).unwrap();
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    points
        .iter()
        .map(|&(x, y)| {
            let p = pixmap.pixel(x, y).unwrap().demultiply();
            [p.red(), p.green(), p.blue(), p.alpha()]
        })
        .collect()
}

#[test]
fn repeated_colorized_source_shares_coverage_but_keeps_instance_paint() {
    let mut d = document(bilevel(), Some(Paint::solid(Color::rgb8(255, 0, 0))));
    let first_id = d.layers[0].children().unwrap()[0].id;
    if let NodeKind::Image(im) = &mut d.node_mut(first_id).unwrap().kind {
        im.xf = Affine::translate((10.0, 10.0)) * Affine::scale(10.0);
    }
    for (i, color) in [(1, Color::rgb8(0, 0, 255)), (2, Color::rgb8(255, 0, 0))] {
        let mut next = (*d.layers[0].children().unwrap()[0]).clone();
        next.id = d.alloc_id();
        next.extras_mut().colorize = Some(Box::new(Paint::solid(color)));
        if let NodeKind::Image(im) = &mut next.kind {
            im.xf = Affine::translate((10.0 + f64::from(i) * 25.0, 10.0)) * Affine::scale(10.0);
        }
        d.insert(d.default_layer(), i as usize, next).unwrap();
    }
    for profile in [Profile::Svg11, Profile::Tiny12] {
        let svg = export_full(&d, &ExportOptions { profile, artboard: Some(0), ..Default::default() }, None).svg;
        let png_count = svg.matches("data:image/png;base64,").count();
        assert_eq!(png_count, if profile == Profile::Svg11 { 1 } else { 2 }, "{svg}");
        assert_eq!(svg.matches("<use").count(), if profile == Profile::Svg11 { 3 } else { 2 }, "{svg}");
        let actual = samples(&svg, &[(15, 15), (25, 15), (40, 15), (50, 15), (65, 15), (75, 15)]);
        let expected: [[u8; 4]; 6] = [[255, 0, 0, 255], [255; 4], [0, 0, 255, 255], [255; 4], [255, 0, 0, 255], [255; 4]];
        for (got, want) in actual.iter().zip(expected) {
            assert!(got.iter().zip(want).all(|(&a, b)| i16::from(a).abs_diff(i16::from(b)) <= 25), "{actual:?}\n{svg}");
        }
    }
}

#[test]
fn colorize_mask_region_follows_an_image_far_from_the_origin() {
    let mut d = document(bilevel(), Some(Paint::solid(Color::rgb8(255, 0, 0))));
    let id = d.layers[0].children().unwrap()[0].id;
    if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
        im.xf = Affine::translate((200_010.0, 10.0)) * Affine::scale(20.0);
    }
    let svg = export_full(&d, &ExportOptions::default(), None).svg;
    let mask = svg.lines().find(|l| l.contains("<mask id=\"colorize-mask")).unwrap();
    assert!(mask.contains("x=\"200009\" y=\"9\" width=\"42\" height=\"22\""), "{mask}");
}

#[test]
fn bilevel_process_and_spot_use_coverage_in_embed_link_and_tiny() {
    let paints = [Paint::solid(Color::rgb8(255, 0, 0)), Paint::Solid { color: Color::rgb8(255, 0, 0), swatch: Some("Ink".into()), tint: 1.0 }];
    for paint in paints {
        let d = document(bilevel(), Some(paint));
        for profile in [Profile::Svg11, Profile::Tiny12] {
            let opts = ExportOptions { profile, artboard: Some(0), ..Default::default() };
            let embedded = export_full(&d, &opts, None);
            assert_eq!(rendered(&embedded.svg), ([255, 0, 0, 255], [255, 255, 255, 255]), "{}", embedded.svg);
            assert!(!embedded.svg.contains("data-vc-shared-image"), "single images stay inline");
            assert_eq!(embedded.svg.contains("<mask id=\"colorize-mask"), profile == Profile::Svg11);
            assert!(embedded.svg.contains("image-rendering=\"optimizeSpeed\""));
            let linked = export_full(&d, &ExportOptions { images: ImageMode::Link, ..opts }, None);
            assert_eq!(linked.linked.len(), 1);
            let file = &linked.linked[0];
            assert!(linked.svg.contains(&file.name));
            let decoded = craft_image_codecs::decode(&file.bytes).unwrap();
            let rgba = image::RgbaImage::from_raw(decoded.width(), decoded.height(), decoded.to_rgba8()).unwrap();
            assert_eq!((rgba.get_pixel(0, 0).0[3], rgba.get_pixel(1, 0).0[3]), (255, 0));
            let inlined = linked.svg.replace(&file.name, &format!("data:image/png;base64,{}", base64_encode(&file.bytes)));
            assert_eq!(rendered(&inlined), rendered(&embedded.svg));
        }
    }
}

#[test]
fn gray_alpha_and_two_spot_tints_keep_distinct_colors() {
    let bytes = png(image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(2, 1, vec![0, 128, 128, 255]).unwrap()));
    let mut d = document(bytes, Some(Paint::Solid { color: Color::rgb8(255, 0, 0), swatch: Some("Ink".into()), tint: 1.0 }));
    let mut second = (*d.layers[0].children().unwrap()[0]).clone();
    second.id = d.alloc_id();
    second.extras_mut().colorize = Some(Box::new(Paint::Solid { color: Color::rgb8(255, 128, 128), swatch: Some("Ink".into()), tint: 0.5 }));
    if let NodeKind::Image(im) = &mut second.kind {
        im.xf = Affine::translate((10.0, 25.0)) * Affine::scale(10.0);
    }
    d.insert(d.default_layer(), 1, second).unwrap();
    let out = export_full(&d, &ExportOptions { artboard: Some(0), ..Default::default() }, None);
    // Both tints are of one spot ink.
    assert_eq!(out.warnings, ["SVG has only RGB colors: 1 CMYK, Lab or spot color is written as sRGB"]);
    let svg = out.svg;
    assert_eq!(svg.matches("<mask id=\"colorize-mask").count(), 2);
    assert!(svg.contains("#ff0000") && svg.contains("#ff8080"), "{svg}");
    let linked = export_full(&d, &ExportOptions { images: ImageMode::Link, artboard: Some(0), ..Default::default() }, None);
    assert_eq!(linked.linked.len(), 1, "both tints use one coverage PNG");
    assert_eq!(linked.svg.matches(&linked.linked[0].name).count(), 2);
    let (a, b) = rendered(&svg);
    assert!((a[1] as i16 - 127).abs() <= 2 && (b[1] as i16 - 128).abs() <= 2, "{a:?} {b:?}");
}

#[test]
fn gray_midtone_uses_process_cmyk_display_color() {
    let color = Color::cmyk(0.2, 0.7, 0.1, 0.1);
    let bytes = png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![128, 255]).unwrap()));
    let d = document(bytes, Some(Paint::solid(color)));
    let out = export_full(&d, &ExportOptions { artboard: Some(0), ..Default::default() }, None);
    let (actual, white) = rendered(&out.svg);
    let rgb = color.to_rgb();
    let expected = rgb.map(|v| (255.0 * (1.0 - 127.0 / 255.0 + v.clamp(0.0, 1.0) * 127.0 / 255.0)).round() as u8);
    for i in 0..3 {
        assert!((i16::from(actual[i]) - i16::from(expected[i])).abs() <= 2, "{actual:?}, expected {expected:?}");
    }
    assert_eq!(white, [255; 4]);
    assert_eq!(out.warnings, ["SVG has only RGB colors: 1 CMYK, Lab or spot color is written as sRGB"]);
    // SVG Tiny bakes the color into the image's pixels: still converted.
    let tiny = export_full(&d, &ExportOptions { profile: Profile::Tiny12, artboard: Some(0), ..Default::default() }, None);
    assert_eq!(tiny.warnings, ["SVG has only RGB colors: 1 CMYK, Lab or spot color is written as sRGB"]);
}

#[test]
fn uncolorized_and_color_image_controls_keep_original_paths() {
    let gray = document(bilevel(), None);
    let svg = export_full(&gray, &ExportOptions { artboard: Some(0), ..Default::default() }, None).svg;
    assert!(!svg.contains("colorize-mask") && svg.contains("<image"));
    let patterned = document(bilevel(), Some(Paint::Pattern { pattern: "missing".into(), xf: Affine::IDENTITY }));
    assert_eq!(export_full(&patterned, &ExportOptions { artboard: Some(0), ..Default::default() }, None).svg, svg);
    let color = png(image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(2, 1, vec![0, 0, 255, 0, 255, 0]).unwrap()));
    let mut d = document(color, None);
    d.images.get_mut("source").unwrap().mime = "image/png".into();
    let before = export_full(&d, &ExportOptions { artboard: Some(0), ..Default::default() }, None).svg;
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 0, 0))));
    assert_eq!(export_full(&d, &ExportOptions { artboard: Some(0), ..Default::default() }, None).svg, before);
    // Pixels that aren't grayscale (an embedded SVG, unknown bytes) keep the uncolorized path.
    let svg_source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="1"><rect width="2" height="1" fill="blue"/></svg>"#.to_vec();
    for (bytes, mime) in [(svg_source, "image/svg+xml"), (vec![1, 2, 3], "image/tiff")] {
        let mut d = document(bytes, None);
        d.images.get_mut("source").unwrap().mime = mime.into();
        let before = export_full(&d, &ExportOptions { artboard: Some(0), ..Default::default() }, None);
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 0, 0))));
        let after = export_full(&d, &ExportOptions { artboard: Some(0), ..Default::default() }, None);
        assert!(after.svg.contains("<image"), "{mime}");
        assert_eq!((after.svg, after.warnings), (before.svg, before.warnings), "{mime}");
    }

    let mut truncated = bilevel();
    truncated.pop(); // Keep the TIFF header, but remove its pixel data.
    let damaged = document(truncated, Some(Paint::solid(Color::rgb8(255, 0, 0))));
    assert!(damaged.images["source"].gray_source().is_some());
    let out = export_full(&damaged, &ExportOptions { artboard: Some(0), ..Default::default() }, None);
    assert!(!out.svg.contains("<image"));
    assert_eq!(out.warnings, ["an image couldn't be decoded and is missing from the picture"]);

    let mut missing = document(bilevel(), Some(Paint::solid(Color::rgb8(255, 0, 0))));
    missing.images.remove("source");
    let id = missing.layers[0].children().unwrap()[0].id;
    if let NodeKind::Image(im) = &mut missing.node_mut(id).unwrap().kind {
        im.link = Some(LinkInfo::new("/original/gray.tiff"));
    }
    let out = export_full(&missing, &ExportOptions { artboard: Some(0), images: ImageMode::Link, ..Default::default() }, None);
    assert!(!out.svg.contains("/original/gray.tiff") && !out.svg.contains("<image"));
    assert!(out.linked.is_empty());
    assert_eq!(out.warnings, ["an image couldn't be decoded and is missing from the picture"]);

    missing.images.insert("source".into(), ImageBlob::new("image/tiff", vec![]));
    let out = export_full(&missing, &ExportOptions { artboard: Some(0), ..Default::default() }, None);
    assert!(!out.svg.contains("/original/gray.tiff") && !out.svg.contains("<image"));
    assert_eq!(out.warnings, ["an image couldn't be decoded and is missing from the picture"]);
}

/// An image with neither pixels nor a linked file is left out with a warning. One with a linked file
/// names that file and gives none.
#[test]
fn an_image_with_neither_pixels_nor_a_link_is_noted() {
    let mut d = document(bilevel(), None);
    d.images.remove("source");
    let id = d.layers[0].children().unwrap()[0].id;
    let options = ExportOptions { artboard: Some(0), ..Default::default() };
    let out = export_full(&d, &options, None);
    assert!(!out.svg.contains("<image"), "{}", out.svg);
    assert_eq!(out.warnings, ["an image couldn't be decoded and is missing from the picture"]);

    let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("{id:?} is not an image") };
    im.link = Some(LinkInfo::new("/original/gray.tiff"));
    let out = export_full(&d, &options, None);
    assert!(out.svg.contains("href=\"/original/gray.tiff\""), "{}", out.svg);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

/// An opaque colorized image hides what is below its white pixels in both profiles: its color over
/// white is in its pixels, with no mask.
#[test]
fn an_opaque_colorized_image_covers_the_art_below() {
    let mut d = document(bilevel(), Some(Paint::solid(Color::rgb8(255, 0, 0))));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    for profile in [Profile::Svg11, Profile::Tiny12] {
        let svg = export_full(&d, &ExportOptions { profile, artboard: Some(0), ..Default::default() }, None).svg;
        assert!(!svg.contains("colorize-mask"), "{profile:?}: {svg}");
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(80, 40).unwrap();
        // Green art below the image.
        pixmap.fill(resvg::tiny_skia::Color::from_rgba8(0, 255, 0, 255));
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
        let px = |x| {
            let p = pixmap.pixel(x, 15).unwrap().demultiply();
            [p.red(), p.green(), p.blue(), p.alpha()]
        };
        assert_eq!([px(15), px(45)], [[255, 0, 0, 255], [255, 255, 255, 255]], "{profile:?}");
    }
}

/// An opaque colorized image in a CMYK color draws a midtone as the color at that tint, its inks
/// scaled before the conversion to RGB.
#[test]
fn an_opaque_cmyk_image_tints_inks_before_rgb_conversion() {
    let color = Color::cmyk(0.5, 0.0, 0.0, 0.5);
    let bytes = png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![128, 255]).unwrap()));
    let mut d = document(bytes, Some(Paint::solid(color)));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    let expected = color.tinted(127.0 / 255.0).to_rgb().map(|v| (v * 255.0).round() as u8);
    for profile in [Profile::Svg11, Profile::Tiny12] {
        let out = export_full(&d, &ExportOptions { profile, artboard: Some(0), ..Default::default() }, None);
        let (actual, paper) = rendered(&out.svg);
        let close = (0..3).all(|c| actual[c].abs_diff(expected[c]) <= 2);
        assert!(close, "{profile:?}: {actual:?}, expected {expected:?}");
        assert_eq!(paper, [255; 4]);
        assert_eq!(out.warnings, ["SVG has only RGB colors: 1 CMYK, Lab or spot color is written as sRGB"]);
    }
}

/// A CMYK document draws the color of a colorized image in the inks it separates into, and each
/// midtone of an opaque one in the inks of its own tint.
#[test]
fn a_colorized_image_of_a_cmyk_document_shows_the_colors_of_its_inks() {
    let color = Color::rgb8(0, 0, 255);
    let bytes = png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![128, 255]).unwrap()));
    let tint = color.tinted(127.0 / 255.0);
    assert!((0..3).any(|c| tint.to_rgba8(1.0)[c].abs_diff(tint.separated().to_rgba8(1.0)[c]) > 4), "setup: the inks show another color");
    for (opaque, bytes, shown) in [(false, bilevel(), color), (true, bytes, tint)] {
        let mut d = document(bytes, Some(Paint::solid(color)));
        d.color_mode = ColorMode::Cmyk;
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = opaque;
        let expected = shown.separated().to_rgba8(1.0);
        for profile in [Profile::Svg11, Profile::Tiny12] {
            let out = export_full(&d, &ExportOptions { profile, artboard: Some(0), ..Default::default() }, None);
            let (actual, _) = rendered(&out.svg);
            assert!((0..3).all(|c| actual[c].abs_diff(expected[c]) <= 2), "opaque {opaque}, {profile:?}: {actual:?}, expected {expected:?}");
        }
    }
}

/// An opaque image in full Gray is black in an opacity mask and outside it, but its midtones are not
/// alike in a CMYK document: each place gets pixels of its own, also in a symbol that both show,
/// whichever comes first.
#[test]
fn an_opaque_gray_image_in_a_mask_keeps_its_own_midtones() {
    let gray = Color::gray(1.0);
    let midtone = gray.tinted(127.0 / 255.0);
    let mut want = [midtone, midtone.separated()].map(|c| c.to_rgba8(1.0)[0]);
    want.sort_unstable();
    assert_ne!(want[0], want[1], "setup: the inks show another gray");
    let bytes = png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![128, 255]).unwrap()));
    for (symbol, mask_first) in [(false, false), (true, false), (true, true)] {
        let mut d = document(bytes.clone(), Some(Paint::solid(gray)));
        d.color_mode = ColorMode::Cmyk;
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
        let mut art = (*d.layers[0].children().unwrap()[0]).clone();
        d.remove(id).unwrap();
        if symbol {
            d.symbols.push(Symbol { dynamic: false, name: "Photo".into(), art: std::sync::Arc::new(art) });
            art = Node::new(id, NodeKind::SymbolInstance { symbol: "Photo".into(), xf: Affine::IDENTITY });
        }
        let mut masked = Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 50.0, 30.0)),
            Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0),
        );
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art.clone(), true)));
        for n in if mask_first { [masked, art] } else { [art, masked] } {
            d.insert(d.default_layer(), usize::MAX, n).unwrap();
        }
        let out = export_full(&d, &ExportOptions { images: ImageMode::Link, artboard: Some(0), ..Default::default() }, None);
        let mut got: Vec<u8> = out.linked.iter().map(|file| image::load_from_memory(&file.bytes).unwrap().to_rgba8().get_pixel(0, 0).0[0]).collect();
        got.sort_unstable();
        assert_eq!(got, want, "symbol {symbol}, mask first {mask_first}");
    }
}

/// A symbol needs its own definition for each place even when both images are already cached.
#[test]
fn a_symbol_with_a_cached_opaque_gray_image_keeps_both_midtones() {
    let gray = Color::gray(1.0);
    let midtone = gray.tinted(127.0 / 255.0);
    let page_pixel = midtone.separated().to_rgba8(1.0);
    let mask_pixel = midtone.to_rgba8(1.0);
    assert_ne!(page_pixel, mask_pixel, "the inks show another gray");
    let bytes = png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![128, 255]).unwrap()));
    let mut d = document(bytes, Some(Paint::solid(gray)));
    d.color_mode = ColorMode::Cmyk;
    let id = d.layers[0].children().unwrap()[0].id;
    let image = d.node_mut(id).unwrap();
    image.extras_mut().colorize_opaque = true;
    let mut symbol_art = image.clone();
    symbol_art.id = d.alloc_id();
    let mut mask_image = symbol_art.clone();
    mask_image.id = d.alloc_id();
    let masked = |d: &mut Document, art| {
        let mut n = Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 50.0, 30.0)),
            Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0),
        );
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        d.insert(d.default_layer(), usize::MAX, n).unwrap();
    };
    masked(&mut d, mask_image);
    d.symbols.push(Symbol { dynamic: false, name: "Photo".into(), art: std::sync::Arc::new(symbol_art) });
    let instance = |d: &mut Document| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Photo".into(), xf: Affine::IDENTITY });
    let page = instance(&mut d);
    d.insert(d.default_layer(), usize::MAX, page).unwrap();
    let mask = instance(&mut d);
    masked(&mut d, mask);

    let out = export_full(&d, &ExportOptions { images: ImageMode::Link, ..Default::default() }, None);
    let (defs, page) = out.svg.split_once("</defs>").unwrap();
    let mask = defs.rsplit_once("<mask ").unwrap().1.split_once("</mask>").unwrap().0;
    let symbols: Vec<_> = defs.split("<symbol ").skip(1).map(|s| s.split_once("</symbol>").unwrap().0).collect();
    assert_eq!(symbols.len(), 2, "{}", out.svg);
    for (symbol, use_site, want) in [(symbols[0], page, page_pixel), (symbols[1], mask, mask_pixel)] {
        let id = symbol.split_once("id=\"").unwrap().1.split_once('"').unwrap().0;
        assert!(use_site.contains(&format!("href=\"#{id}\"")), "{}", out.svg);
        let file = out.linked.iter().find(|file| symbol.contains(&format!("href=\"{}\"", file.name))).unwrap();
        let pixels = image::load_from_memory(&file.bytes).unwrap().to_rgba8();
        assert_eq!(pixels.get_pixel(0, 0).0, want, "{id}");
    }
}

/// Two opaque instances of one image, in a CMYK color and in the RGB color it converts to, write
/// their own midtones: the samples are tints in each color's model, so they do not share pixels.
#[test]
fn opaque_images_in_colors_of_one_rgb_keep_their_own_midtones() {
    let cmyk = Color::cmyk(0.5, 0.0, 0.0, 0.5);
    let [r, g, b] = cmyk.to_rgb();
    let rgb = Color::Rgb { r, g, b };
    let bytes = png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![128, 255]).unwrap()));
    let mut d = document(bytes, Some(Paint::solid(cmyk)));
    let first = d.layers[0].children().unwrap()[0].id;
    d.node_mut(first).unwrap().extras_mut().colorize_opaque = true;
    let mut second = (*d.layers[0].children().unwrap()[0]).clone();
    second.id = d.alloc_id();
    second.extras_mut().colorize = Some(Box::new(Paint::solid(rgb)));
    if let NodeKind::Image(im) = &mut second.kind {
        im.xf = Affine::translate((50.0, 10.0)) * Affine::scale(20.0);
    }
    d.insert(d.default_layer(), 1, second).unwrap();
    let to8 = |c: Color| c.tinted(127.0 / 255.0).to_rgb().map(|v| (v * 255.0).round() as u8);
    let (want_cmyk, want_rgb) = (to8(cmyk), to8(rgb));
    assert!((0..3).any(|c| want_cmyk[c].abs_diff(want_rgb[c]) > 4), "{want_cmyk:?} {want_rgb:?}");
    let out = export_full(&d, &ExportOptions { images: ImageMode::Link, artboard: Some(0), ..Default::default() }, None);
    // The midtone pixel of each written PNG, in document order.
    let got: Vec<[u8; 3]> = out
        .linked
        .iter()
        .map(|file| {
            let p = image::load_from_memory(&file.bytes).unwrap().to_rgba8().get_pixel(0, 0).0;
            [p[0], p[1], p[2]]
        })
        .collect();
    assert_eq!(got.len(), 2, "one PNG for each color");
    for (actual, expected) in got.iter().zip([want_cmyk, want_rgb]) {
        assert!((0..3).all(|c| actual[c].abs_diff(expected[c]) <= 1), "{got:?}, expected {want_cmyk:?} and {want_rgb:?}");
    }
}

/// A black-and-white colorized image (a 1-bit image mask) keeps hard pixels, as the renderer and
/// PDF export draw it, with or without the Pixelated setting of its own: it asks for `crisp-edges`, which
/// keeps them hard at any scale, after `pixelated` for viewers without it, both in a style (as
/// attributes, viewers ignore those CSS values), and an `optimizeSpeed` attribute, which SVG Tiny
/// has alone. One with grey pixels asks for nothing; its own setting is a `pixelated` attribute.
#[test]
fn a_black_and_white_colorized_image_asks_for_hard_pixels() {
    let gray = png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![128, 255]).unwrap()));
    let d = document(gray.clone(), Some(Paint::solid(Color::rgb8(255, 0, 0))));
    let svg = export_full(&d, &ExportOptions { artboard: Some(0), ..Default::default() }, None).svg;
    // The attribute is on the image in the mask and on the rectangle the mask cuts out, and there is
    // no other request.
    let marked = svg.lines().filter(|l| l.contains(" image-rendering=\"pixelated\""));
    let mut elements: Vec<_> = marked.filter_map(|l| l.split_whitespace().next()).collect();
    elements.sort_unstable();
    assert_eq!(elements, ["<image", "<rect"], "{svg}");
    assert_eq!(svg.matches("image-rendering").count(), 2, "{svg}");
    for (bytes, hard, marked) in [(bilevel(), true, false), (bilevel(), true, true), (gray, false, false)] {
        let mut d = document(bytes, Some(Paint::solid(Color::rgb8(255, 0, 0))));
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().pixelated = marked;
        for profile in [Profile::Svg11, Profile::Tiny12] {
            let svg = export_full(&d, &ExportOptions { profile, artboard: Some(0), ..Default::default() }, None).svg;
            let style = "style=\"image-rendering:pixelated;image-rendering:crisp-edges\"";
            assert_eq!(svg.contains("image-rendering=\"optimizeSpeed\""), hard, "{profile:?}, hard {hard}: {svg}");
            assert_eq!(svg.contains(style), hard && profile == Profile::Svg11, "{profile:?}, hard {hard}: {svg}");
            assert!(!svg.contains("image-rendering=\"pixelated\""), "{profile:?}: {svg}");
            assert_eq!(svg.matches("pixelated").count(), svg.matches(style).count(), "{profile:?}: {svg}");
        }
    }
}

/// A scale at which each 20-point pixel of the image is 50.6 device pixels, not a whole number.
const FRACTIONAL: f32 = 2.53;

/// The pixels across the image (10 to 50 points, 20 points down) drawn by the SVG renderer
/// (resvg) at `scale`, the image's own edges left out: they are partly covered wherever they fall.
fn across(svg: &str, scale: f32) -> Vec<[u8; 4]> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let (w, h) = ((80.0 * scale).ceil() as u32, (40.0 * scale).ceil() as u32);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).unwrap();
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let (from, to, y) = ((10.0 * scale).ceil() as u32 + 1, (50.0 * scale).floor() as u32 - 1, (20.0 * scale) as u32);
    (from..to)
        .map(|x| {
            let p = pixmap.pixel(x, y).unwrap().demultiply();
            [p.red(), p.green(), p.blue(), p.alpha()]
        })
        .collect()
}

/// Drawn by the SVG renderer at a scale where each image pixel isn't a whole number of device
/// pixels, the black-and-white image's pixels are each the ink or the white below, none partly
/// covered, in both profiles and with each way of writing styles, alone or twice (the copies share
/// one image, `<use>`); without the hard-pixel request, it is smoothed. The renderer ignores
/// `pixelated` and `crisp-edges` written as attributes (CSS values), so
/// `image-rendering="pixelated"`, as this image was written before, is smoothed too. In a style
/// it draws both with nearest sampling, so it can't show the difference between them that
/// browsers may make. The exported image opens with hard pixels (the Pixelated setting) again.
#[test]
fn a_black_and_white_colorized_image_keeps_hard_pixels_at_a_fractional_scale() {
    let mut d = document(bilevel(), Some(Paint::solid(Color::rgb8(255, 0, 0))));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().pixelated = false;
    // Twice, the copy on top of the first: written as one shared image.
    let mut twice = d.clone();
    let mut copy = (*twice.layers[0].children().unwrap()[0]).clone();
    copy.id = twice.alloc_id();
    twice.insert(twice.default_layer(), 1, copy).unwrap();
    let partly = |px: &[[u8; 4]]| px.iter().filter(|p| ![[255, 0, 0, 255], [255, 255, 255, 255]].contains(*p)).count();
    let svg11 = |styling| ExportOptions { profile: Profile::Svg11, styling, artboard: Some(0), ..Default::default() };
    let options = [
        svg11(Styling::PresentationAttributes),
        svg11(Styling::InlineStyle),
        svg11(Styling::StyleEntities),
        svg11(Styling::InternalCss),
        ExportOptions { profile: Profile::Tiny12, artboard: Some(0), ..Default::default() },
    ];
    for opts in options {
        for (doc, shared) in [(&d, false), (&twice, true)] {
            let what = format!("{:?}, {:?}, shared {shared}", opts.profile, opts.styling);
            let svg = export_full(doc, &opts, None).svg;
            assert_eq!(svg.contains("data-vc-shared-image"), shared, "{what}: {svg}");
            let hard = across(&svg, FRACTIONAL);
            assert_eq!(hard.len(), 98, "{what}");
            assert!(hard.contains(&[255, 0, 0, 255]) && hard.contains(&[255, 255, 255, 255]), "{what}: {hard:?}");
            assert_eq!(partly(&hard), 0, "{what}: {hard:?}\n{svg}");
            let back = vectorcraft_svg::import(&svg).unwrap();
            // The image itself, or in SVG 1.1 the opacity mask's image.
            let mut images = vec![];
            back.visit_images(|n, _| images.push(n.extras().pixelated));
            assert!(!images.is_empty() && images.iter().all(|p| *p), "{what}: {images:?}");
        }
    }
    let svg = export_full(&d, &svg11(Styling::PresentationAttributes), None).svg;
    let request = " image-rendering=\"optimizeSpeed\" style=\"image-rendering:pixelated;image-rendering:crisp-edges\"";
    let plain = svg.replace(request, "");
    assert!(!plain.contains("image-rendering"), "{plain}");
    assert!(partly(&across(&plain, FRACTIONAL)) >= 10, "smoothed without it");
    let pixelated = svg.replace(request, " image-rendering=\"pixelated\"");
    assert!(partly(&across(&pixelated, FRACTIONAL)) >= 10, "the renderer ignores pixelated as an attribute");
}

/// An opaque colorized image (an image in one ink) is not a mask: black and white, it is still
/// written without `image-rendering`, as PDF export lets viewers smooth it.
#[test]
fn an_opaque_black_and_white_colorized_image_is_smoothed() {
    let mut d = document(bilevel(), Some(Paint::solid(Color::rgb8(255, 0, 0))));
    let id = d.layers[0].children().unwrap()[0].id;
    let node = d.node_mut(id).unwrap();
    node.extras_mut().pixelated = false;
    node.extras_mut().colorize_opaque = true;
    for profile in [Profile::Svg11, Profile::Tiny12] {
        let svg = export_full(&d, &ExportOptions { profile, artboard: Some(0), ..Default::default() }, None).svg;
        assert!(!svg.contains("image-rendering"), "{profile:?}: {svg}");
    }
}
