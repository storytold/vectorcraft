//! The pieces a raster mesh warp cuts an image into overlap their neighbors: in SVG a partly
//! transparent image keeps its own alpha where they do, and the pieces share one copy of the image.

use craft_geom::{Affine, Point, Shape};
use craft_svg::tree::draw::resvg;
use vectorcraft_doc::live::mesh_warp_image;
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_svg::{ExportOptions, export_full};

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

/// A 4 × 4 px image with every pixel `rgba` over (10.5, 10.5)–(90.5, 90.5), cut into 16 × 16 cells
/// of 5 pt that meet in the middle of pixels.
fn small_cells(masked: bool, rgba: [u8; 4]) -> Document {
    let mut d = warped_pixels(&|p| p, masked, rgba, |_| {});
    let im = ImageObject {
        key: "pic".into(),
        width: 4,
        height: 4,
        xf: Affine::translate((10.5, 10.5)) * Affine::scale(20.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    let id = d.layers[0].children().unwrap()[0].id;
    *d.node_mut(id).unwrap() = mesh_warp_image(&n, &im, &|p| p, 16, false, masked);
    d
}

/// `svg` drawn at a pixel a point over transparency.
fn drawn(svg: &str) -> resvg::tiny_skia::Pixmap {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(100, 100).unwrap();
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    pixmap
}

/// The first pixels inside (12, 12)–(88, 88) less opaque than `least`, each with its alpha.
fn light(pixmap: &resvg::tiny_skia::Pixmap, least: u8) -> Vec<(u32, u32, u8)> {
    let inside = (12..88).flat_map(|y| (12..88).map(move |x| (x, y)));
    inside.map(|(x, y)| (x, y, pixmap.pixel(x, y).unwrap().alpha())).filter(|(_, _, a)| *a < least).take(8).collect()
}

/// The pieces of a warped image cut into small cells show no seams in a viewer that draws the file
/// at a pixel a point: the overlap of a set size covers each pixel that a seam crosses, and the
/// alpha of a half transparent image does not add up in it. The image is still written once and
/// still ends at its own edges.
#[test]
fn small_warp_pieces_show_no_seams() {
    for masked in [false, true] {
        for (alpha, least, most) in [(255, 253, 255), (128, 104, 134)] {
            let svg = export_full(&small_cells(masked, [0, 0, 0, alpha]), &ExportOptions::default(), None).svg;
            assert_eq!(svg.matches("data:image/png;base64,").count(), 1, "masked {masked}, alpha {alpha}");
            let pixmap = drawn(&svg);
            assert_eq!(light(&pixmap, least), vec![], "masked {masked}, alpha {alpha}");
            let strongest = pixmap.pixels().iter().map(|p| p.alpha()).max();
            assert!(strongest <= Some(most), "masked {masked}, alpha {alpha}: {strongest:?}");
            let at = |x, y| pixmap.pixel(x, y).unwrap().alpha();
            for i in 12..88 {
                assert_eq!([at(i, 9), at(9, i), at(i, 91), at(91, i)], [0; 4], "masked {masked}, alpha {alpha}, {i}");
            }
        }
    }
}

/// The overlap keeps its size on the page where the pieces are drawn at another scale: in an
/// instance of a symbol, and in a pattern's tile. An SVG Tiny file's pieces have it too.
#[test]
fn small_warp_pieces_show_no_seams_at_the_scale_they_are_drawn_at() {
    let tiny = ExportOptions { profile: vectorcraft_svg::Profile::Tiny12, ..ExportOptions::default() };
    assert_eq!(light(&drawn(&export_full(&small_cells(false, [0, 0, 0, 255]), &tiny, None).svg), 253), vec![], "SVG Tiny");

    // A twentieth of the image, drawn at twenty times its size in a file with one decimal place: the
    // symbol's def keeps the overlap, a fortieth of a point in it.
    let mut d = small_cells(false, [0, 0, 0, 255]);
    let mut art = (*d.layers[0].children().unwrap()[0]).clone();
    art.transform(Affine::scale(0.05), false);
    let id = art.id;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Pic".into(), art: std::sync::Arc::new(art) });
    *d.node_mut(id).unwrap() = Node::new(id, NodeKind::SymbolInstance { symbol: "Pic".into(), xf: Affine::scale(20.0) });
    let coarse = ExportOptions { decimals: 1, ..ExportOptions::default() };
    assert_eq!(light(&drawn(&export_full(&d, &coarse, None).svg), 240), vec![], "an enlarged symbol");

    // The same art in a pattern's tile drawn at twenty times its size.
    let small = d.symbols[0].art.clone();
    let mut tile = vectorcraft_doc::PatternDef::new("Small", vec![small]);
    tile.tile = craft_geom::Rect::new(0.0, 0.0, 5.0, 5.0);
    let mut tiled = d.clone();
    tiled.patterns.push(tile);
    let paint = vectorcraft_doc::color::Paint::Pattern { pattern: "Small".into(), xf: Affine::scale(20.0) };
    let look = vectorcraft_doc::Appearance::basic(paint, vectorcraft_doc::color::Paint::None, 0.0);
    *tiled.node_mut(id).unwrap() = Node::path(id, craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), look);
    assert_eq!(light(&drawn(&export_full(&tiled, &coarse, None).svg), 240), vec![], "an enlarged pattern's tile");

    // And in the group of a live filter that moves nothing, in the enlarged instance.
    let xml = r#"<filter id="f" filterUnits="userSpaceOnUse" x="-10" y="-10" width="30" height="30"><feOffset dx="0" dy="0"/></filter>"#;
    let filter = vectorcraft_doc::Effect { id: "svg.filter".into(), params: serde_json::json!({ "xml": xml }), visible: true };
    std::sync::Arc::make_mut(&mut d.symbols[0].art).appearance.effects.push(filter);
    let svg = export_full(&d, &coarse, None).svg;
    assert!(svg.contains("<feOffset") && !svg.contains("<symbol "), "{svg}");
    assert_eq!(light(&drawn(&svg), 240), vec![], "an enlarged instance with a live filter");

    // The image ten times as large, for a tenth of its size.
    let mut d = small_cells(false, [0, 0, 0, 255]);
    let mut art = (*d.layers[0].children().unwrap()[0]).clone();
    art.transform(Affine::scale(10.0), false);
    let art = std::sync::Arc::new(art);
    let id = d.layers[0].children().unwrap()[0].id;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Pic".into(), art: art.clone() });
    *d.node_mut(id).unwrap() = Node::new(id, NodeKind::SymbolInstance { symbol: "Pic".into(), xf: Affine::scale(0.1) });
    assert_eq!(light(&drawn(&export_full(&d, &ExportOptions::default(), None).svg), 253), vec![], "a symbol's instance");

    let mut tile = vectorcraft_doc::PatternDef::new("Pic", vec![art]);
    tile.tile = craft_geom::Rect::new(0.0, 0.0, 1000.0, 1000.0);
    d.patterns.push(tile);
    let paint = vectorcraft_doc::color::Paint::Pattern { pattern: "Pic".into(), xf: Affine::scale(0.1) };
    let look = vectorcraft_doc::Appearance::basic(paint, vectorcraft_doc::color::Paint::None, 0.0);
    *d.node_mut(id).unwrap() = Node::path(id, craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), look);
    assert_eq!(light(&drawn(&export_full(&d, &ExportOptions::default(), None).svg), 253), vec![], "a pattern's tile");

    // The page shows the symbol at its own size too, right of the pixels read.
    let pic = |id, xf| Node::new(id, NodeKind::SymbolInstance { symbol: "Pic".into(), xf });
    let (inner, beside) = (d.alloc_id(), d.alloc_id());
    d.patterns.last_mut().unwrap().art = vec![std::sync::Arc::new(pic(inner, Affine::IDENTITY))];
    d.insert(d.default_layer(), 0, pic(beside, Affine::translate((-10.0, -200.0)))).unwrap();
    assert_eq!(light(&drawn(&export_full(&d, &ExportOptions::default(), None).svg), 253), vec![], "a symbol in a pattern's tile");
}

/// The longest side of the box round a clipping path in `svg`, read back, also in the instances of
/// symbols on the page.
fn longest_clip(svg: &str) -> f64 {
    let d = vectorcraft_svg::import(svg).unwrap();
    let mut longest = 0.0_f64;
    let mut measure = |n: &Node, placed: Affine| {
        if let NodeKind::Group { children, clip: true } = &n.kind
            && let Some(path) = children.first().and_then(|c| c.path_data())
        {
            let b = (placed * path.to_bezpath()).bounding_box();
            longest = longest.max(b.width()).max(b.height());
        }
    };
    let mut instances = vec![];
    d.walk(|n| {
        measure(n, Affine::IDENTITY);
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
            instances.push((symbol.clone(), *xf));
        }
    });
    for (name, xf) in instances {
        let symbol = d.symbols.iter().find(|s| s.name == name).unwrap();
        symbol.art.walk(&mut |n| measure(n, xf));
    }
    longest
}

/// The SVG source panel shows a warped image's pieces with the shapes the document holds.
#[test]
fn the_svg_source_keeps_the_shapes_of_warp_pieces() {
    let d = small_cells(false, [0, 0, 0, 255]);
    let longest = |editor_markers: bool| longest_clip(&export_full(&d, &ExportOptions { editor_markers, ..ExportOptions::default() }, None).svg);
    // The cells are 5 pt, and the document's triangles reach up to 0.15 pt past them.
    let (source, file) = (longest(true), longest(false));
    assert!(source > 4.9 && source < 5.3, "{source}");
    assert!(file > 5.9 && file < 6.3, "{file}");
}

/// The overlap runs along the page's axes in a turned instance of a symbol too: its pieces have the
/// shapes of the same image turned on the page. An instance at a quarter turn uses the def of one
/// that is not turned, and the SVG source, whose pieces are the document's own, has one def for any
/// turn.
#[test]
fn warp_pieces_in_a_turned_instance_overlap_along_the_axes_of_the_page() {
    let turn = |degrees: f64| Affine::translate((50.5, 50.5)) * Affine::rotate(degrees.to_radians()) * Affine::translate((-50.5, -50.5));
    let mut d = small_cells(false, [0, 0, 0, 255]);
    let art = d.layers[0].children().unwrap()[0].clone();
    let id = art.id;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Pic".into(), art });
    let export = |d: &Document, editor_markers: bool| export_full(d, &ExportOptions { editor_markers, ..ExportOptions::default() }, None).svg;

    let mut placed = d.clone();
    placed.node_mut(id).unwrap().transform(turn(45.0), false);
    *d.node_mut(id).unwrap() = Node::new(id, NodeKind::SymbolInstance { symbol: "Pic".into(), xf: turn(45.0) });
    let svg = export(&d, false);
    // The 5 pt cells' diagonals lie along the page's axes, 7.07 pt long. The document's triangles
    // reach up to 0.15 pt past each end, and the file's half a point more.
    let (turned, direct) = (longest_clip(&svg), longest_clip(&export(&placed, false)));
    assert!(direct > 8.0 && direct < 8.5, "{direct}");
    assert!((turned - direct).abs() < 0.05, "{turned} against {direct}");

    // A second instance, as the symbol is, beside one turned 45 or 90 degrees.
    let plain = d.alloc_id();
    d.insert(d.default_layer(), 0, Node::new(plain, NodeKind::SymbolInstance { symbol: "Pic".into(), xf: Affine::IDENTITY })).unwrap();
    assert_eq!(export(&d, false).matches("<symbol ").count(), 2);
    assert_eq!(export(&d, true).matches("<symbol ").count(), 1);
    *d.node_mut(id).unwrap() = Node::new(id, NodeKind::SymbolInstance { symbol: "Pic".into(), xf: turn(90.0) });
    assert_eq!(export(&d, false).matches("<symbol ").count(), 1);
}

/// A symbol that holds a bent image is written once for each size and turn its instances have on the
/// page, up to a limit. Instances at further ones share one def, and the export gives a warning.
#[test]
fn a_symbol_with_a_bent_image_is_written_once_for_each_turn_up_to_a_limit() {
    // The symbol definitions and the instances in the SVG of a page with an instance at each of
    // `turns`, and whether a warning names symbol instances.
    let written = |turns: &[f64]| {
        let mut d = warped_pixels(&|p| p, false, [0, 0, 0, 255], |_| {});
        let art = d.layers[0].children().unwrap()[0].clone();
        let id = art.id;
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bent".into(), art });
        let turned = |id, angle| Node::new(id, NodeKind::SymbolInstance { symbol: "Bent".into(), xf: Affine::rotate(angle) });
        *d.node_mut(id).unwrap() = turned(id, turns[0]);
        for angle in &turns[1..] {
            let id = d.alloc_id();
            d.insert(d.default_layer(), 0, turned(id, *angle)).unwrap();
        }
        let out = export_full(&d, &ExportOptions::default(), None);
        let warned = out.warnings.iter().any(|w| w.contains("symbol instances that hold bent images"));
        (out.svg.matches("<symbol ").count(), out.svg.matches("xlink:href=\"#Bent").count(), warned)
    };
    assert_eq!(written(&[0.5; 300]), (1, 300, false));
    let distinct: Vec<f64> = (0..260).map(|i| 0.1 + 0.001 * f64::from(i)).collect();
    assert_eq!(written(&distinct[..256]), (256, 256, false));
    assert_eq!(written(&distinct), (256 + 1, 260, true));
}

/// Instances whose heights differ have definitions of their own, however much wider they are than
/// high. A quarter turn's rounding remainder adds no definition.
#[test]
fn a_symbol_with_a_bent_image_is_written_for_each_height_of_very_wide_instances() {
    let written = |placements: [Affine; 2]| {
        let mut d = warped_pixels(&|p| p, false, [0, 0, 0, 255], |_| {});
        let art = d.layers[0].children().unwrap()[0].clone();
        let id = art.id;
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bent".into(), art });
        let placed = |id, xf| Node::new(id, NodeKind::SymbolInstance { symbol: "Bent".into(), xf });
        let second = d.alloc_id();
        *d.node_mut(id).unwrap() = placed(id, placements[0]);
        d.insert(d.default_layer(), 0, placed(second, placements[1])).unwrap();
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        (svg.matches("<symbol ").count(), svg.matches("xlink:href=\"#Bent").count())
    };
    let wide = |height: f64| Affine::scale_non_uniform(1e6, height);
    assert_eq!(written([wide(1e-4), wide(9e-4)]), (2, 2));
    assert_eq!(written([wide(1e-4), wide(1e-4)]), (1, 2));
    let turned = Affine::new([0.0, 2.0, -2.0, 0.0, 0.0, 0.0]);
    assert_eq!(written([turned, Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(2.0)]), (1, 2));
}

/// A pattern tile that shows another pattern is written once for each placement on the page, and
/// the pattern in it only once, unless it holds a bent image or one with moved corners: then once
/// for each size and turn it is drawn at, up to a limit that gives a warning.
#[test]
fn nested_patterns_are_written_again_only_for_bent_images_and_up_to_a_limit() {
    use vectorcraft_doc::{Appearance, PatternDef, color::Paint};

    /// A black square, a bent image or an image whose corners were moved.
    enum Art {
        Square,
        Bent,
        Distorted,
    }

    let tile = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
    let square = |id, r, paint| Node::path(id, craft_geom::shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0));
    // The pattern definitions in the SVG of a page of squares, each filled with pattern "Outer" at
    // one of `placements`, and whether a warning names pattern tiles. The tile of "Outer" is filled
    // with "Inner", which holds `art`.
    let written = |art: Art, placements: &[Affine], editor_markers: bool| {
        let mut d = warped_pixels(&|p| p, false, [0, 0, 0, 255], |_| {});
        let id = d.layers[0].children().unwrap()[0].id;
        let image = d.layers[0].children().unwrap()[0].clone();
        let (inner_id, outer_id) = (d.alloc_id(), d.alloc_id());
        let art = match art {
            Art::Square => std::sync::Arc::new(square(inner_id, tile.inset(-10.0), Paint::solid(vectorcraft_doc::color::Color::BLACK))),
            Art::Bent => image,
            Art::Distorted => {
                let xf = Affine::translate((10.0, 10.0)) * Affine::scale(20.0);
                let im = ImageObject { key: "pic".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
                let mut n = Node::new(inner_id, NodeKind::Image(Box::new(im)));
                n.set_image_corners([(30.0, 10.0), (70.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| Point::new(x, y))).unwrap();
                std::sync::Arc::new(n)
            }
        };
        let mut inner = PatternDef::new("Inner", vec![art]);
        let fill = Paint::Pattern { pattern: "Inner".into(), xf: Affine::IDENTITY };
        let mut outer = PatternDef::new("Outer", vec![std::sync::Arc::new(square(outer_id, tile, fill))]);
        (inner.tile, outer.tile) = (tile, tile);
        d.patterns.extend([inner, outer]);
        for (i, xf) in placements.iter().enumerate() {
            let paint = Paint::Pattern { pattern: "Outer".into(), xf: *xf };
            if i == 0 {
                *d.node_mut(id).unwrap() = square(id, tile, paint);
            } else {
                let id = d.alloc_id();
                d.insert(d.default_layer(), 0, square(id, tile, paint)).unwrap();
            }
        }
        let out = export_full(&d, &ExportOptions { editor_markers, ..ExportOptions::default() }, None);
        (out.svg.matches("<pattern ").count(), out.warnings.iter().any(|w| w.contains("pattern tiles")))
    };

    let three = [0.25, 0.5, 0.75].map(Affine::scale);
    assert_eq!(written(Art::Square, &three, false), (3 + 1, false));
    assert_eq!(written(Art::Bent, &three, false), (3 + 3, false));
    assert_eq!(written(Art::Distorted, &three, false), (3 + 3, false));
    // The source holds the document's own pieces at any size.
    assert_eq!(written(Art::Bent, &three, true), (3 + 1, false));
    // A quarter turn keeps the page's axes.
    let turns = [0.0_f64, 45.0, 90.0].map(|a| Affine::rotate(a.to_radians()));
    assert_eq!(written(Art::Bent, &turns, false), (3 + 2, false));

    // 256 placements have an inner tile of their own, and the others share one.
    let many: Vec<Affine> = (0..300).map(|i| Affine::scale(0.25 + 0.001 * f64::from(i))).collect();
    assert_eq!(written(Art::Square, &many, false), (300 + 1, false));
    assert_eq!(written(Art::Bent, &many, false), (300 + 256 + 1, true));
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

/// A warp piece can keep its clipping triangle above its image.
#[test]
fn warp_pieces_with_the_triangle_on_top_keep_their_alpha_and_share_the_image() {
    let same = |p: Point| p;
    let mut d = warped(&same, false);
    d.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    let mut on_top = 0;
    d.walk(|n| {
        if n.extras().warp_piece {
            assert_eq!(n.clipping_path_index(), Some(1));
            on_top += 1;
        }
    });
    assert_eq!(on_top, 32);
    let svg = export_full(&d, &ExportOptions::default(), None).svg;
    let (most, least) = alpha_range(&svg);
    assert!(most.2 <= 134, "{most:?}");
    assert!(least.2 >= 104, "{least:?}");
    assert_eq!(svg.matches("data:image/png;base64,").count(), 1);
}
