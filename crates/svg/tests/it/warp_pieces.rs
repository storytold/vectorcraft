//! The pieces a raster mesh warp cuts an image into overlap their neighbors: in SVG a partly
//! transparent image keeps its own alpha where they do, and the pieces share one copy of the image.

use craft_geom::{Affine, Point};
use craft_svg::tree::draw::resvg;
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::mesh_warp_image;
use vectorcraft_doc::{Appearance, Document, ImageBlob, ImageObject, Knockout, Node, NodeKind};
use vectorcraft_svg::{ExportOptions, export_full};
use vectorcraft_testkit::raster::{Image, render_artboard};

/// A 100 × 100 pt page holding a 4 × 4 px red image at half alpha over (10, 10)–(90, 90), pushed
/// through `f` as 4 × 4 cells (with `masked`, as Preserve Shape Using Transparency cuts it).
fn warped(f: &dyn Fn(Point) -> Point, masked: bool) -> Document {
    warped_pixels(f, masked, [255, 0, 0, 128], |_| {})
}

/// [`warped`] with every pixel `rgba`, after `tweak` adjusts the image object.
fn warped_pixels(f: &dyn Fn(Point) -> Point, masked: bool, rgba: [u8; 4], tweak: impl FnOnce(&mut Node)) -> Document {
    let img = craft_image_codecs::Image::from_raw(4, 4, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba.repeat(16))
        .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let mut d = Document::new(100.0, 100.0);
    d.images.insert("pic".into(), ImageBlob::png(png));
    let im = ImageObject {
        key: "pic".into(),
        width: 4,
        height: 4,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(20.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    tweak(&mut n);
    let g = mesh_warp_image(&n, &im, f, 4, false, masked);
    d.insert(d.default_layer(), 0, g).unwrap();
    d
}

/// `svg` drawn at 4 px a point over transparency: of the pixels inside (12, 12)–(88, 88), the most
/// and the least opaque, each with its position.
fn alpha_range(svg: &str) -> ((u32, u32, u8), (u32, u32, u8)) {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(400, 400).unwrap();
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(4.0, 4.0), &mut pixmap.as_mut());
    let (mut most, mut least) = ((0, 0, 0u8), (0, 0, 255u8));
    for y in 48..352 {
        for x in 48..352 {
            let a = pixmap.pixel(x, y).unwrap().alpha();
            if a > most.2 {
                most = (x, y, a);
            }
            if a < least.2 {
                least = (x, y, a);
            }
        }
    }
    (most, least)
}

#[test]
fn a_half_transparent_image_is_half_transparent_where_its_warp_pieces_overlap() {
    let same = |p: Point| p;
    for masked in [false, true] {
        let svg = export_full(&warped(&same, masked), &ExportOptions::default(), None).svg;
        // Where pieces overlap, the image's alpha does not add up (it reached 75 % there). The
        // viewer rasterizes each piece's triangle and the masks over it one by one, so pixels on a
        // triangle's antialiased edge come out a little lighter.
        let (most, least) = alpha_range(&svg);
        assert!(most.2 <= 134, "masked {masked}: {most:?}");
        assert!(least.2 >= 104, "masked {masked}: {least:?}");
        // The 32 pieces draw one copy of the image.
        assert_eq!(svg.matches("data:image/png;base64,").count(), 1, "masked {masked}");
    }
}

/// Warp pieces with the same preview can link to different source files.
#[test]
fn shared_warp_images_keep_each_linked_source() {
    use std::sync::Arc;
    use vectorcraft_doc::LinkInfo;
    use vectorcraft_svg::ImageMode;

    fn link_pieces(n: &mut Node, i: &mut usize, same: bool) {
        if let NodeKind::Image(im) = &mut n.kind {
            im.link = Some(LinkInfo::new(if same || (*i).is_multiple_of(2) { "first.png" } else { "second.png" }));
            *i += 1;
        }
        for child in n.children_mut().into_iter().flatten() {
            link_pieces(Arc::make_mut(child), i, same);
        }
    }

    for same in [false, true] {
        let mut d = warped(&|p| p, false);
        let group = d.node_mut(d.layers[0].children().unwrap()[0].id).unwrap();
        let mut pieces = 0;
        link_pieces(group, &mut pieces, same);
        assert!(pieces > 1);
        let link = ExportOptions { images: ImageMode::Link, ..Default::default() };
        let svg = export_full(&d, &link, None).svg;
        assert_eq!(svg.matches("xlink:href=\"first.png\"").count(), 1);
        assert_eq!(svg.matches("xlink:href=\"second.png\"").count(), usize::from(!same));
        let embedded = export_full(&d, &ExportOptions::default(), None).svg;
        assert_eq!(embedded.matches("data:image/png;base64,").count(), 1);
    }
}

/// An image whose left half is opaque and whose right half is at half alpha, cut into 4 × 4 cells:
/// its opaque pixels stay opaque on the pieces' antialiased edges, away from the partly
/// transparent pixels, and the right half stays half transparent.
#[test]
fn opaque_pixels_stay_opaque_where_warp_pieces_overlap() {
    let mut data = Vec::with_capacity(16 * 16 * 4);
    for _ in 0..16 {
        for x in 0..16 {
            data.extend_from_slice(&[255, 0, 0, if x < 8 { 255 } else { 128 }]);
        }
    }
    let img = craft_image_codecs::Image::from_raw(16, 16, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, data).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    for masked in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        d.images.insert("pic".into(), ImageBlob::png(png.clone()));
        let im = ImageObject {
            key: "pic".into(),
            width: 16,
            height: 16,
            xf: Affine::translate((10.0, 10.0)) * Affine::scale(5.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
        let g = mesh_warp_image(&n, &im, &|p| p, 4, false, masked);
        d.insert(d.default_layer(), 0, g).unwrap();
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(400, 400).unwrap();
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(4.0, 4.0), &mut pixmap.as_mut());
        let alpha = |x0: u32, x1: u32| {
            let mut range = (255u8, 0u8);
            for y in 48..352 {
                for x in x0..x1 {
                    let a = pixmap.pixel(x, y).unwrap().alpha();
                    range = (range.0.min(a), range.1.max(a));
                }
            }
            range
        };
        // The first column of cells and its seam with the second, (12, 12)–(29.75, 88).
        let opaque = alpha(48, 119);
        assert!(opaque.0 >= 253, "masked {masked}: {opaque:?}");
        // The right half, (62, 12)–(88, 88).
        let half = alpha(248, 352);
        assert!(half.0 >= 104 && half.1 <= 134, "masked {masked}: {half:?}");
    }
}

/// Pieces the file leaves out share no image: with Images set to Link, the warp pieces of a linked
/// image that are hidden, or sit in hidden clip groups, put no `<image>` naming its file in the
/// defs unless hidden layers are kept. Visible pieces share one.
#[test]
fn hidden_warp_pieces_share_no_image() {
    let path = "/away/photo.png";
    let svg = |d: &Document, hidden_layers: bool| {
        let opts = ExportOptions { images: vectorcraft_svg::ImageMode::Link, hidden_layers, ..ExportOptions::default() };
        export_full(d, &opts, None).svg
    };
    // Every image in `n` linked to `path`.
    fn link(n: &mut Node, path: &str) {
        if let NodeKind::Image(im) = &mut n.kind {
            im.link = Some(vectorcraft_doc::LinkInfo::new(path));
        }
        for c in n.children_mut().into_iter().flatten() {
            link(std::sync::Arc::make_mut(c), path);
        }
    }
    for masked in [false, true] {
        // Hide every image (`ancestor` false), or every clip group holding one (`ancestor` true).
        for ancestor in [false, true] {
            let mut d = warped_pixels(&|p| p, masked, [255, 0, 0, 255], |_| {});
            let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
            let g = std::sync::Arc::make_mut(&mut layer.children_mut().unwrap()[0]);
            link(g, path);
            let visible = d.clone();
            assert_eq!(svg(&visible, false).matches(path).count(), 1, "masked {masked}: the pieces share one image");
            let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
            let g = std::sync::Arc::make_mut(&mut layer.children_mut().unwrap()[0]);
            for piece in g.children_mut().unwrap() {
                let piece = std::sync::Arc::make_mut(piece);
                match piece.children_mut() {
                    Some(kids) if !ancestor => std::sync::Arc::make_mut(&mut kids[1]).visible = false,
                    _ => piece.visible = false,
                }
            }
            assert!(!svg(&d, false).contains(path), "masked {masked}, ancestor {ancestor}: {}", svg(&d, false));
            assert_eq!(svg(&d, true).matches(path).count(), 1, "masked {masked}, ancestor {ancestor}");
        }
    }
}

/// An image whose corners Perspective Distort moved is written with its pixels between those
/// corners: opaque just inside each corner of the quad, and clear where its rectangle was but the
/// quad is not.
#[test]
fn a_distorted_image_is_written_between_its_corners() {
    let q = [(40.0, 10.0), (60.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| Point::new(x, y));
    let mut d = Document::new(100.0, 100.0);
    let n = distorted_image(&mut d, q, 4);
    d.insert(d.default_layer(), 0, n).unwrap();
    let svg = export_full(&d, &ExportOptions::default(), None).svg;
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(400, 400).unwrap();
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(4.0, 4.0), &mut pixmap.as_mut());
    let alpha = |x: f64, y: f64| pixmap.pixel((x * 4.0) as u32, (y * 4.0) as u32).unwrap().alpha();
    // A point (in points) 2 pt inside each corner, toward the quad's middle.
    let mid = Point::new(50.0, 50.0);
    for c in q {
        let inside = c + (mid - c).normalize() * 2.0;
        assert!(alpha(inside.x, inside.y) > 200, "{c:?}: {}", alpha(inside.x, inside.y));
    }
    // The rectangle's top corners lie outside the quad.
    assert_eq!(alpha(14.0, 14.0), 0);
    assert_eq!(alpha(86.0, 14.0), 0);
}

/// A plain opaque red `px` × `px` image over (10, 10)–(90, 90), its corners moved to `q`.
fn distorted_image(d: &mut Document, q: [Point; 4], px: u32) -> Node {
    let img = craft_image_codecs::Image::from_raw(
        px,
        px,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        [255, 0, 0, 255].repeat((px * px) as usize),
    )
    .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    d.images.insert("pic".into(), ImageBlob::png(png));
    let im = ImageObject {
        key: "pic".into(),
        width: px,
        height: px,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(80.0 / f64::from(px)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.set_image_corners(q).unwrap();
    n
}

/// A distorted image in a symbol instance that scales it is cut into as many pieces as the same
/// image placed directly at that size.
#[test]
fn a_distorted_image_in_a_scaled_instance_is_cut_as_finely_as_one_placed_directly() {
    let q = [(40.0, 10.0), (60.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| Point::new(x, y));
    let pieces = |d: &Document| export_full(d, &ExportOptions::default(), None).svg.matches("<clipPath").count();
    let mut direct = Document::new(400.0, 400.0);
    let mut n = distorted_image(&mut direct, q, 64);
    n.transform(Affine::scale(4.0), false);
    direct.insert(direct.default_layer(), 0, n).unwrap();
    let in_instance = |scale: f64| {
        let mut d = Document::new(400.0, 400.0);
        let n = distorted_image(&mut d, q, 64);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Pic".into(), art: std::sync::Arc::new(n) });
        let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pic".into(), xf: Affine::scale(scale) });
        d.insert(d.default_layer(), 0, inst).unwrap();
        d
    };
    let (want, unscaled, scaled) = (pieces(&direct), pieces(&in_instance(1.0)), pieces(&in_instance(4.0)));
    assert!(scaled > unscaled, "{scaled} {unscaled}");
    assert!(scaled.abs_diff(want) * 10 <= want, "{scaled} against {want}");
}

/// The pieces of a half transparent image knock out the fill of the clipping path that they are in
/// over their whole triangles, on the canvas and in the file, also with another object beside them.
/// Pieces that paint as their shape leave the fill visible through their alpha. Those of an opaque
/// image cover it and need no mask.
#[test]
fn warp_pieces_knock_out_the_fill_of_their_clipping_path() {
    let same = |p: Point| p;
    // The image's alpha, whether another object is beside the pieces, whether the pieces paint as
    // their shape, the color over the pieces, and the masks around the fill.
    for (alpha, beside, as_shape, want, masks) in [
        (128, false, false, [255, 127, 127], 1),
        (128, true, false, [255, 127, 127], 1),
        (255, false, false, [255, 0, 0], 0),
        (255, true, false, [255, 0, 0], 0),
        (128, true, true, [128, 80, 0], 0),
    ] {
        let mut d = warped_pixels(&same, false, [255, 0, 0, alpha], |_| {});
        let green = Appearance::basic(Paint::solid(Color::rgb8(0, 160, 0)), Paint::None, 0.0);
        let clip = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), green);
        let id = d.alloc_id();
        let blue = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 200)), Paint::None, 0.0);
        let corner = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(94.0, 94.0, 98.0, 98.0)), blue);
        let layer = std::sync::Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
        let mut pieces = layer.remove(0);
        // The pieces of a plain group are the elements of the knockout group around it.
        let group = std::sync::Arc::make_mut(&mut pieces);
        group.knockout = Knockout::Neutral;
        for piece in group.children_mut().unwrap() {
            std::sync::Arc::make_mut(piece).knockout_shape = as_shape;
        }
        let mut children = vec![clip.into(), pieces];
        if beside {
            children.push(corner.into());
        }
        let mut group = Node::group(id, children);
        (group.knockout, group.isolate) = (Knockout::On, true);
        group.set_clips(true);
        layer.insert(0, group.into());
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
        let fill = xml.descendants().find(|n| n.attribute("fill").is_some_and(|f| f == "#00a000")).unwrap();
        assert_eq!(fill.ancestors().filter(|a| a.has_attribute("mask")).count(), masks, "alpha {alpha}, shape {as_shape}: {svg}");
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(100, 100).unwrap();
        pixmap.fill(resvg::tiny_skia::Color::WHITE);
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
        let file = Image { width: 100, height: 100, rgba: pixmap.data().to_vec() };
        for (what, image) in [("file", &file), ("canvas", &render_artboard(&d))] {
            for (x, y, want) in [(36, 40, want), (5, 5, [0, 160, 0])] {
                let got = image.over_white(x, y);
                let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max();
                assert!(off <= Some(3), "alpha {alpha}, shape {as_shape}, {what} at {x},{y}: {got:?}, want {want:?}\n{svg}");
            }
        }
    }
}

/// Pieces of an opaque image are drawn one over another without knockout masks; a colorize paint
/// draws a gray image's light pixels partly transparent, so its pieces take them.
#[test]
fn only_pieces_that_show_through_take_knockout_masks() {
    let same = |p: Point| p;
    let knockouts = |d: &Document| export_full(d, &ExportOptions::default(), None).svg.matches("id=\"knockout").count();
    assert_eq!(knockouts(&warped_pixels(&same, false, [128, 128, 128, 255], |_| {})), 0);
    let colorized = warped_pixels(&same, false, [128, 128, 128, 255], |n| {
        n.extras_mut().colorize = Some(Box::new(vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::rgb(1.0, 0.0, 0.0))));
    });
    assert!(knockouts(&colorized) > 0);
}
