//! The pieces a raster mesh warp cuts an image into overlap their neighbors: in SVG a partly
//! transparent image keeps its own alpha where they do, and the pieces share one copy of the image.

use craft_geom::{Affine, Point};
use craft_svg::tree::draw::resvg;
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::live::mesh_warp_image;
use vectorcraft_doc::{Appearance, Document, Effect, ImageBlob, ImageObject, Knockout, Node, NodeKind};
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

/// Puts the warp pieces of [`warped_pixels`] in a knockout clip group whose clipping path has a green
/// fill, after `tweak` adjusts each piece. With `beside`, a blue square is in the group too.
fn clip_warp_pieces(d: &mut Document, beside: bool, tweak: impl Fn(&mut Node)) {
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
        tweak(std::sync::Arc::make_mut(piece));
    }
    let mut children = vec![clip.into(), pieces];
    if beside {
        children.push(corner.into());
    }
    let mut group = Node::group(id, children);
    (group.knockout, group.isolate) = (Knockout::On, true);
    group.set_clips(true);
    layer.insert(0, group.into());
}

/// How many masks the green fill of [`clip_warp_pieces`] is drawn through in `svg`.
fn masks_around_the_fill(svg: &str) -> usize {
    let xml = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let fill = xml.descendants().find(|n| n.attribute("fill").is_some_and(|f| f == "#00a000")).unwrap();
    fill.ancestors().filter(|a| a.has_attribute("mask")).count()
}

/// Sets the source link of the image inside a warp piece cut by a clipping path.
fn link_warp_piece(piece: &mut Node, link: Option<&str>) {
    let image = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
    let NodeKind::Image(im) = &mut image.kind else { panic!("a piece clips its image") };
    im.link = link.map(vectorcraft_doc::LinkInfo::new);
}

/// Warp pieces of an image that can't be read here knock out the fill of the clipping path that they
/// are in, alone and beside another object: the image can be partly transparent where the file is
/// drawn. A JPEG has no alpha, so its pieces need no mask.
#[test]
fn warp_pieces_of_an_unread_image_knock_out_the_fill_of_their_clipping_path() {
    // The image's pixels (`None` when they are missing), its linked file, and the masks around the fill.
    for (blob, link, masks) in [
        (None, Some("linked.png"), 1),
        (Some(("image/jpeg", vec![])), Some("linked.png"), 1),
        (Some(("image/png", b"broken".to_vec())), None, 1),
        (Some(("image/jpeg", b"broken".to_vec())), None, 0),
    ] {
        for beside in [false, true] {
            let mut d = warped(&|p| p, false);
            d.images.clear();
            if let Some((mime, bytes)) = &blob {
                d.images.insert("pic".into(), ImageBlob::new(*mime, bytes.clone()));
            }
            clip_warp_pieces(&mut d, beside, |piece| link_warp_piece(piece, link));
            let svg = export_full(&d, &ExportOptions::default(), None).svg;
            let image = if link.is_some() { "xlink:href=\"linked.png\"" } else { "base64,YnJva2Vu" };
            assert!(svg.contains(image), "{blob:?}, beside {beside}: {svg}");
            assert_eq!(masks_around_the_fill(&svg), masks, "{blob:?}, {link:?}, beside {beside}: {svg}");
        }
    }
}

/// A warp image with an opaque stand-in needs a fill mask when the SVG links to its source,
/// which may have transparent pixels. Embedding the opaque stand-in or linking to a known
/// opaque source needs no fill mask.
#[test]
fn warp_pieces_of_a_linked_image_with_a_stand_in_knock_out_the_fill_of_their_clipping_path() {
    use vectorcraft_svg::ImageMode;

    for (images, stand_in, masks) in [(ImageMode::Link, true, 1), (ImageMode::Link, false, 0), (ImageMode::Embed, true, 0)] {
        let opts = ExportOptions { images, ..Default::default() };
        for beside in [false, true] {
            let mut d = warped_pixels(&|p| p, false, [255, 0, 0, 255], |_| {});
            let blob = d.images.get_mut("pic").unwrap();
            if stand_in {
                blob.proxy = Some(blob.bytes.clone());
                assert!(blob.is_proxy());
            }
            clip_warp_pieces(&mut d, beside, |piece| link_warp_piece(piece, Some("linked.png")));
            let svg = export_full(&d, &opts, None).svg;
            assert_eq!(
                svg.contains("xlink:href=\"linked.png\""),
                images == ImageMode::Link,
                "{images:?}, stand-in {stand_in}, beside {beside}: {svg}"
            );
            assert_eq!(masks_around_the_fill(&svg), masks, "{images:?}, stand-in {stand_in}, beside {beside}: {svg}");
        }
    }
}

/// An opaque image's pieces need a knockout mask for the fill when their triangle masks are translucent.
#[test]
fn warp_pieces_with_translucent_mask_art_knock_out_the_fill_of_their_clipping_path() {
    for (opacity, masks) in [(1.0, 0), (0.5, 1)] {
        let mut d = warped_pixels(&|p| p, true, [255, 0, 0, 255], |_| {});
        clip_warp_pieces(&mut d, true, |piece| {
            let mut extras = piece.extras_mut();
            let mask = extras.mask.as_mut().unwrap();
            std::sync::Arc::make_mut(&mut mask.art).opacity = opacity;
        });
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        assert_eq!(masks_around_the_fill(&svg), masks, "mask art opacity {opacity}: {svg}");
    }
}

/// Warp pieces cut by clipping paths need a knockout mask for the fill when an opacity mask on their
/// image makes it translucent.
#[test]
fn warp_clip_groups_with_masked_images_knock_out_the_fill_of_their_clipping_path() {
    let mut d = warped_pixels(&|p| p, false, [255, 0, 0, 255], |_| {});
    let white = Appearance::basic(Paint::solid(Color::rgb8(255, 255, 255)), Paint::None, 0.0);
    let mut art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), white);
    art.opacity = 0.5;
    let mask = vectorcraft_doc::OpacityMask::new(art, true);
    clip_warp_pieces(&mut d, true, |piece| {
        let image = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
        image.extras_mut().mask = Some(Box::new(mask.clone()));
    });
    let svg = export_full(&d, &ExportOptions::default(), None).svg;
    assert_eq!(masks_around_the_fill(&svg), 1, "{svg}");
}

/// Opaque warp pieces beside another object need a knockout mask for the clipping path's fill when
/// Feather softens the pieces or their images.
#[test]
fn feathered_warp_pieces_knock_out_the_fill_of_their_clipping_path() {
    for on_image in [false, true] {
        let mut d = warped_pixels(&|p| p, false, [255, 0, 0, 255], |_| {});
        clip_warp_pieces(&mut d, true, |piece| {
            let target = if on_image { std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]) } else { piece };
            target.appearance.effects.push(Effect { id: "stylize.feather".into(), params: serde_json::json!({ "radius": 4 }), visible: true });
        });
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        assert!(masks_around_the_fill(&svg) >= 1, "Feather on image {on_image}: {svg}");
    }
}

/// Opaque warp pieces with a blend mode need a knockout mask for the clipping path's fill.
#[test]
fn opaque_warp_pieces_with_a_blend_mode_knock_out_the_fill_of_their_clipping_path() {
    for (blend, masks) in [(BlendMode::Normal, 0), (BlendMode::Multiply, 1)] {
        let mut d = warped_pixels(&|p| p, false, [255, 0, 0, 255], |_| {});
        clip_warp_pieces(&mut d, false, |piece| piece.blend = blend);
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        assert_eq!(masks_around_the_fill(&svg), masks, "blend {blend:?}: {svg}");
    }
}

/// Exports a knockout clip group with unread warp pieces below opaque warp pieces, and returns
/// the SVG and the number of unread pieces. With `beside`, a blue square is in the group too.
fn export_unread_and_opaque_warp_pieces(beside: bool) -> (String, usize) {
    use std::sync::Arc;
    use vectorcraft_doc::LinkInfo;
    use vectorcraft_svg::ImageMode;

    let same = |p: Point| p;
    let mut d = warped_pixels(&same, false, [255, 0, 0, 255], |_| {});
    clip_warp_pieces(&mut d, beside, |piece| {
        let image = Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
        let NodeKind::Image(im) = &mut image.kind else { panic!("a piece clips its image") };
        im.link = Some(LinkInfo::new("opaque.png"));
    });
    let im = ImageObject {
        key: "unread".into(),
        width: 4,
        height: 4,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(20.0),
        link: Some(LinkInfo::new("unread.png")),
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    let mut unread = mesh_warp_image(&image, &im, &same, 4, false, false);
    unread.knockout = Knockout::Neutral;
    let unread_pieces = unread.children().unwrap().len();
    let layer = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
    Arc::make_mut(&mut layer[0]).children_mut().unwrap().insert(1, unread.into());

    let opts = ExportOptions { images: ImageMode::Link, ..Default::default() };
    (export_full(&d, &opts, None).svg, unread_pieces)
}

/// Opaque warp pieces above unread warp pieces are drawn without masks.
#[test]
fn an_unread_warp_image_does_not_mask_the_opaque_warp_pieces_above_it() {
    let (svg, _) = export_unread_and_opaque_warp_pieces(true);
    let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let href = ("http://www.w3.org/1999/xlink", "href");
    let masks_around_pieces = |file: &str| {
        let image = xml.descendants().find(|n| n.has_tag_name("image") && n.attribute(href) == Some(file)).unwrap();
        let reference = format!("#{}", image.attribute("id").unwrap());
        xml.descendants()
            .filter(|n| n.has_tag_name("use") && n.attribute(href) == Some(reference.as_str()))
            .map(|n| n.ancestors().any(|a| a.has_attribute("mask")))
            .collect::<Vec<_>>()
    };
    let opaque = masks_around_pieces("opaque.png");
    let unread = masks_around_pieces("unread.png");
    assert!(!opaque.is_empty() && opaque.iter().all(|&masked| !masked), "{svg}");
    assert!(!unread.is_empty() && unread.contains(&true), "{svg}");
    assert!(masks_around_the_fill(&svg) > 0, "{svg}");
}

/// Only unread warp pieces contribute triangles to the clipping path's fill mask.
#[test]
fn only_unread_warp_pieces_cut_triangles_out_of_the_fill() {
    let (svg, unread_pieces) = export_unread_and_opaque_warp_pieces(false);
    let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let fill = xml.descendants().find(|n| n.attribute("fill") == Some("#00a000")).unwrap();
    let mask = fill.ancestors().find_map(|n| n.attribute("mask")).unwrap();
    let id = mask.strip_prefix("url(#").unwrap().strip_suffix(')').unwrap();
    let mask = xml.descendants().find(|n| n.has_tag_name("mask") && n.attribute("id") == Some(id)).unwrap();
    let triangles = mask.children().filter(|n| n.has_attribute("clip-path")).count();
    assert_eq!(triangles, unread_pieces, "{svg}");
}

/// Stroked warp pieces knock out the clipping path's fill over their triangles, alone and beside
/// another object. Their magenta strokes appear in the artwork outside the mask definitions.
#[test]
fn strokes_on_warp_piece_clipping_paths_stay_out_of_knockout_masks() {
    for beside in [false, true] {
        let mut d = warped(&|p| p, false);
        clip_warp_pieces(&mut d, beside, |piece| {
            let clip = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[0]);
            clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 255)), 4.0).into();
        });
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        assert_eq!(masks_around_the_fill(&svg), 1, "beside {beside}: {svg}");
        let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
        let mut visible_stroke = false;
        for stroke in xml.descendants().filter(|n| n.attribute("stroke") == Some("#ff00ff")) {
            let in_mask_art = stroke
                .ancestors()
                .any(|n| n.has_tag_name("mask") || n.has_tag_name("g") && n.attribute("id").is_some_and(|id| id.starts_with("knockout-art")));
            assert!(!in_mask_art, "beside {beside}: {svg}");
            visible_stroke |= !stroke.ancestors().any(|n| n.has_tag_name("defs"));
        }
        assert!(visible_stroke, "beside {beside}: {svg}");
    }
}

/// The pieces of a half transparent image knock out the fill of the clipping path that they are in
/// over their whole triangles, on the canvas and in the file, also with another object beside them.
/// Pieces that paint as their shape composite over the fill by their alpha, even with Multiply.
/// Opaque pieces cover the fill and need no mask.
#[test]
fn warp_pieces_knock_out_the_fill_of_their_clipping_path() {
    let same = |p: Point| p;
    // The image's alpha, whether another object is beside the pieces, whether the pieces paint as
    // their shape, their blend mode, the color over the pieces, and the masks around the fill.
    for (alpha, beside, as_shape, blend, want, masks) in [
        (128, false, false, BlendMode::Normal, [255, 127, 127], 1),
        (128, true, false, BlendMode::Normal, [255, 127, 127], 1),
        (255, false, false, BlendMode::Normal, [255, 0, 0], 0),
        (255, true, false, BlendMode::Normal, [255, 0, 0], 0),
        (128, true, true, BlendMode::Normal, [128, 80, 0], 0),
        (255, false, true, BlendMode::Multiply, [255, 0, 0], 0),
        (255, true, true, BlendMode::Multiply, [255, 0, 0], 0),
        (128, false, true, BlendMode::Multiply, [128, 80, 0], 0),
        (128, true, true, BlendMode::Multiply, [128, 80, 0], 0),
    ] {
        let mut d = warped_pixels(&same, false, [255, 0, 0, alpha], |_| {});
        clip_warp_pieces(&mut d, beside, |piece| {
            piece.knockout_shape = as_shape;
            piece.blend = blend;
        });
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        let case = format!("alpha {alpha}, beside {beside}, shape {as_shape}, blend {blend:?}");
        assert_eq!(masks_around_the_fill(&svg), masks, "{case}: {svg}");
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(100, 100).unwrap();
        pixmap.fill(resvg::tiny_skia::Color::WHITE);
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
        let file = Image { width: 100, height: 100, rgba: pixmap.data().to_vec() };
        for (what, image) in [("file", &file), ("canvas", &render_artboard(&d))] {
            // Sample both triangles of the last cell, including the topmost piece.
            for (x, y, want) in [(36, 40, want), (74, 82, want), (86, 78, want), (5, 5, [0, 160, 0])] {
                let got = image.over_white(x, y);
                let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max();
                assert!(off <= Some(3), "{case}, {what} at {x},{y}: {got:?}, want {want:?}\n{svg}");
            }
        }
    }
}

/// One triangle of a 100 × 100 pt image in `rgba` cut into two (with `masked`, by an opacity mask): the
/// one below the diagonal from the top left, or with `mirrored` the one above the other diagonal.
fn half_piece(d: &mut Document, key: &str, rgba: [u8; 4], masked: bool, mirrored: bool) -> Node {
    let img = craft_image_codecs::Image::from_raw(4, 4, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba.repeat(16))
        .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    d.images.insert(key.into(), ImageBlob::png(png));
    let xf = Affine::scale(25.0);
    let im = ImageObject { key: key.into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    let place = |p: Point| if mirrored { Point::new(100.0 - p.x, p.y) } else { p };
    let pieces = mesh_warp_image(&n, &im, &place, 1, false, masked);
    (*pieces.children().unwrap()[usize::from(!mirrored)]).clone()
}

/// Where two pieces of mesh-warped images overlap, the lower one shows through the upper one's own
/// transparency when the upper one's opacity and mask define its knockout shape, and doesn't blend
/// with it. Otherwise the upper piece hides it over its whole triangle. The canvas and the file agree,
/// also with another object in the group.
#[test]
fn a_warp_piece_whose_opacity_defines_its_shape_knocks_out_by_its_own_alpha() {
    // The upper piece's alpha, whether its opacity and mask define its shape, its blend mode, and the
    // color where the pieces overlap.
    for (alpha, as_shape, blend, want) in [
        (0, false, BlendMode::Normal, [255, 255, 255]),
        (0, true, BlendMode::Normal, [0, 0, 200]),
        (128, false, BlendMode::Normal, [255, 127, 127]),
        (128, true, BlendMode::Normal, [128, 0, 100]),
        (128, true, BlendMode::Multiply, [128, 0, 100]),
        (255, true, BlendMode::Multiply, [255, 0, 0]),
        (128, false, BlendMode::Multiply, [255, 127, 127]),
        (255, false, BlendMode::Multiply, [255, 0, 0]),
    ] {
        for (masked, beside) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut d = Document::new(100.0, 100.0);
            let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], masked, false);
            let mut upper = half_piece(&mut d, "upper", [255, 0, 0, alpha], masked, true);
            (upper.knockout_shape, upper.blend) = (as_shape, blend);
            let mut children = vec![lower.into(), upper.into()];
            if beside {
                let green = Appearance::basic(Paint::solid(Color::rgb8(0, 160, 0)), Paint::None, 0.0);
                children.push(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(90.0, 40.0, 98.0, 48.0)), green).into());
            }
            let mut group = Node::group(d.alloc_id(), children);
            group.knockout = Knockout::On;
            d.insert(d.default_layer(), 0, group).unwrap();
            let svg = export_full(&d, &ExportOptions::default(), None).svg;
            let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
            let mut pixmap = resvg::tiny_skia::Pixmap::new(100, 100).unwrap();
            pixmap.fill(resvg::tiny_skia::Color::WHITE);
            resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
            let file = Image { width: 100, height: 100, rgba: pixmap.data().to_vec() };
            for (what, image) in [("file", &file), ("canvas", &render_artboard(&d))] {
                // Where the pieces overlap, and the lower piece alone.
                for (x, y, want) in [(15, 50, want), (50, 85, [0, 0, 200])] {
                    let got = image.over_white(x, y);
                    let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max();
                    let case = format!("alpha {alpha}, shape {as_shape}, blend {blend:?}, masked {masked}, beside {beside}");
                    assert!(off <= Some(3), "{case}, {what} at {x},{y}: {got:?}, want {want:?}\n{svg}");
                }
            }
        }
    }
}

/// `svg` drawn over white at 1 px a point on a 100 × 100 pt page.
fn drawn(svg: &str) -> Image {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(100, 100).unwrap();
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    Image { width: 100, height: 100, rgba: pixmap.data().to_vec() }
}

/// A document with a knockout group of `pieces`, and of a green square when `beside`.
fn knockout_page(mut d: Document, pieces: Vec<Node>, beside: bool) -> Document {
    let mut children: Vec<std::sync::Arc<Node>> = pieces.into_iter().map(Into::into).collect();
    if beside {
        let green = Appearance::basic(Paint::solid(Color::rgb8(0, 160, 0)), Paint::None, 0.0);
        children.push(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(90.0, 40.0, 98.0, 48.0)), green).into());
    }
    let mut group = Node::group(d.alloc_id(), children);
    group.knockout = Knockout::On;
    d.insert(d.default_layer(), 0, group).unwrap();
    d
}

/// An opaque piece with a blend mode over an opaque one leaves no light line along its edge.
#[test]
fn a_blending_warp_piece_leaves_no_seam_along_its_edge() {
    for masked in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], masked, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 255], masked, true);
        upper.blend = BlendMode::Multiply;
        let svg = export_full(&knockout_page(d, vec![lower, upper], false), &ExportOptions::default(), None).svg;
        let image = drawn(&svg);
        // Neither piece has green, so green along the edge from (100, 0) to (0, 100) is the paper.
        for (x, y) in [(30, 68), (30, 69), (30, 70), (30, 71), (20, 78), (20, 79), (20, 80), (20, 81)] {
            let got = image.over_white(x, y);
            assert!(got[1] <= 8, "masked {masked}, {x},{y}: {got:?}\n{svg}");
        }
    }
}

/// A piece whose image was moved off part of its triangle knocks out the piece below it over the whole
/// triangle, alone in the group and beside another object, on the canvas and in the file.
#[test]
fn a_warp_piece_with_a_moved_image_knocks_out_its_whole_triangle() {
    for (masked, beside) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], masked, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 255], masked, true);
        let image = if masked { &mut upper } else { std::sync::Arc::make_mut(&mut upper.children_mut().unwrap()[1]) };
        let NodeKind::Image(im) = &mut image.kind else { panic!("the image") };
        im.xf = Affine::translate((30.0, 0.0)) * im.xf;
        let d = knockout_page(d, vec![lower, upper], beside);
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        for (what, image) in [("file", drawn(&svg)), ("canvas", render_artboard(&d))] {
            // In the upper triangle left of its image and on it, and the lower piece alone.
            for (x, y, want) in [(15, 50, [255, 255, 255]), (40, 50, [255, 0, 0]), (50, 85, [0, 0, 200])] {
                let got = image.over_white(x, y);
                let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max();
                assert!(off <= Some(3), "masked {masked}, beside {beside}, {what} at {x},{y}: {got:?}, want {want:?}\n{svg}");
            }
        }
    }
}

/// A piece beside another, whose clipping path an Offset Path effect grows over it, knocks it out
/// there, alone in the group and beside another object, on the canvas and in the file.
#[test]
fn a_warp_piece_knocks_out_the_outline_its_effects_grow() {
    for beside in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], false, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 0], false, true);
        // 5 pt below the lower piece, and grown by 10 pt.
        upper.transform(Affine::translate((0.0, 105.0)), false);
        let clip = std::sync::Arc::make_mut(&mut upper.children_mut().unwrap()[0]);
        clip.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 10.0}), visible: true });
        let d = knockout_page(d, vec![lower, upper], beside);
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        for (what, image) in [("file", drawn(&svg)), ("canvas", render_artboard(&d))] {
            for (x, y, want) in [(20, 97, [255, 255, 255]), (20, 85, [0, 0, 200])] {
                let got = image.over_white(x, y);
                let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max();
                assert!(off <= Some(3), "beside {beside}, {what} at {x},{y}: {got:?}, want {want:?}\n{svg}");
            }
        }
    }
}

/// Pieces of a linked image that shows an opaque stand-in for its file are written through knockout
/// masks, as the file can have transparent pixels. Those of an opaque file that was read, and of an
/// embedded stand-in, need none.
#[test]
fn warp_pieces_of_a_linked_image_with_a_stand_in_take_knockout_masks() {
    use vectorcraft_svg::ImageMode;

    for (images, stand_in, masked) in [(ImageMode::Link, true, true), (ImageMode::Link, false, false), (ImageMode::Embed, true, false)] {
        let mut d = warped_pixels(&|p| p, false, [255, 0, 0, 255], |_| {});
        let blob = d.images.get_mut("pic").unwrap();
        if stand_in {
            blob.proxy = Some(blob.bytes.clone());
        }
        let group = std::sync::Arc::make_mut(&mut std::sync::Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
        for piece in group.children_mut().unwrap() {
            link_warp_piece(std::sync::Arc::make_mut(piece), Some("linked.png"));
        }
        let svg = export_full(&d, &ExportOptions { images, ..Default::default() }, None).svg;
        assert_eq!(svg.contains("id=\"knockout"), masked, "{images:?}, stand-in {stand_in}: {svg}");
    }
}

/// Two linked images of different opacity that show opaque stand-ins for their files take masks of
/// their own over the art below them, as images with transparent pixels do. Images whose opaque files
/// were read, and embedded stand-ins, share one mask.
#[test]
fn linked_images_with_stand_ins_count_as_partly_transparent_in_knockout_groups() {
    use vectorcraft_svg::ImageMode;

    for (images, stand_in, masks) in [(ImageMode::Link, true, 2), (ImageMode::Link, false, 1), (ImageMode::Embed, true, 1)] {
        let mut d = warped_pixels(&|p| p, false, [255, 0, 0, 255], |_| {});
        let blob = d.images.get_mut("pic").unwrap();
        if stand_in {
            blob.proxy = Some(blob.bytes.clone());
        }
        let green = Appearance::basic(Paint::solid(Color::rgb8(0, 160, 0)), Paint::None, 0.0);
        let square = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), green);
        let mut elements = vec![square];
        for opacity in [0.5, 0.75] {
            let im = ImageObject {
                key: "pic".into(),
                width: 4,
                height: 4,
                xf: Affine::scale(20.0),
                link: Some(vectorcraft_doc::LinkInfo::new("linked.png")),
                placement: Default::default(),
                pixels: None,
            };
            let mut image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
            image.opacity = opacity;
            elements.push(image);
        }
        let d = knockout_page(d, elements, false);
        let svg = export_full(&d, &ExportOptions { images, ..Default::default() }, None).svg;
        assert_eq!(masks_around_the_fill(&svg), masks, "{images:?}, stand-in {stand_in}: {svg}");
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

/// The pieces of an opaque distorted image that was expanded and then scaled up in proportion take no
/// knockout masks. They do when the image inside one of them was moved.
#[test]
fn scaled_pieces_of_an_opaque_distorted_image_take_no_knockout_masks() {
    let q = [(40.0, 10.0), (60.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| Point::new(x, y));
    for scale in [1.0, 2.0, 5.0] {
        for moved in [false, true] {
            let mut d = Document::new(500.0, 500.0);
            let n = distorted_image(&mut d, q, 64);
            let mut art = vectorcraft_doc::image_quad::distorted_art(&n).unwrap();
            art.transform(Affine::scale(scale), true);
            if moved {
                let mesh = std::sync::Arc::make_mut(&mut art.children_mut().unwrap()[1]);
                let piece = std::sync::Arc::make_mut(mesh.children_mut().unwrap().last_mut().unwrap());
                let image = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
                let NodeKind::Image(im) = &mut image.kind else { panic!("a piece clips its image") };
                im.xf = Affine::translate((-30.0 * scale, 0.0)) * im.xf;
            }
            d.insert(d.default_layer(), 0, art).unwrap();
            let svg = export_full(&d, &ExportOptions::default(), None).svg;
            assert_eq!(svg.contains("id=\"knockout"), moved, "scale {scale}");
        }
    }
}

/// The export writes one knockout mask per lower piece when the top piece knocks out by its outline.
/// A stack that knocks out entirely by its own alpha needs zero masks. Both stacks fit the comparison budget.
#[test]
fn overlapping_warp_pieces_with_at_most_one_outline_knockout_export_all_masks_without_an_overlap_warning() {
    for (count, top_by_outline, expected_masks) in [(8, true, 7), (1100, true, 1099), (1100, false, 0)] {
        let mut d = Document::new(100.0, 100.0);
        let mut piece = half_piece(&mut d, "pic", [255, 0, 0, 128], false, false);
        piece.knockout_shape = true;
        let mut pieces = vec![piece; count];
        pieces[count - 1].knockout_shape = !top_by_outline;
        let d = knockout_page(d, pieces, false);
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
        let warned = warnings.iter().any(|w| w.contains("pieces of warped images with too many overlapping neighbors"));
        assert!(!warned, "{count} pieces, top knocks out by outline: {top_by_outline}, warnings: {warnings:?}");
        let masks = svg.matches("<mask id=\"knockout").count();
        assert_eq!(masks, expected_masks, "{count} pieces, top knocks out by outline: {top_by_outline}");
        assert_eq!(svg.matches("data:image/png;base64,").count(), 1, "{count} pieces share one image");
    }
}

/// The lower reaches share grid cells with distant silhouettes, so direct scans exhaust the budget.
#[test]
fn too_many_overlapping_warp_pieces_are_written_with_a_warning() {
    let mut d = Document::new(1200.0, 1200.0);
    let mut lower = half_piece(&mut d, "pic", [255, 0, 0, 128], false, false);
    let mut upper = lower.clone();
    lower.knockout_shape = true;
    lower.transform(Affine::translate((110.0, 100.0)), false);
    upper.knockout_shape = false;
    upper.transform(Affine::scale(0.001), false);

    // The corner boxes make the cells about 25 pt wide. The cells each lower reach visits list
    // 1,098 silhouettes outside the reach, so scanning all 1,100 boxes costs less and exhausts the budget.
    let mut pieces = vec![lower; 1100];
    pieces.extend((0..1100).map(|i| {
        let mut piece = upper.clone();
        let at = match i {
            0 => (0.0, 0.0),
            1099 => (1150.0, 1150.0),
            _ => (218.0 + f64::from((i - 1) % 9) * 0.5, 101.0 + f64::from((i - 1) / 9) * 0.8),
        };
        piece.transform(Affine::translate(at), false);
        piece
    }));
    let d = knockout_page(d, pieces, false);
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert!(warnings.iter().any(|w| w.contains("pieces of warped images with too many overlapping neighbors")), "{warnings:?}");
    assert_eq!(svg.matches("<mask id=\"knockout").count(), 0);
}
