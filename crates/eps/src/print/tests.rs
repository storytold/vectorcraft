//! PostScript print jobs: DSC page comments, the setup of each sheet, and a file the PostScript
//! reader reads back.

use craft_geom::{Affine, Point, Rect, Vec2, shapes};
use vectorcraft_color::{
    Color, Freeform, FreeformPoint, Gradient, GradientGeom, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop, Paint, Swatch,
};
use vectorcraft_doc::separated::{InkPlate, Separated};
use vectorcraft_doc::{
    Appearance, CharStyle, Document, ImageBlob, ImageObject, Node, NodeId, NodeKind, PlacedDocument, StrokeGradientMode, TextObject,
};
use vectorcraft_testkit::raster::{Image, render_region};

use super::*;

/// A 200 × 100 pt document with a red rectangle.
fn doc() -> Document {
    let mut d = Document::new(200.0, 100.0);
    let layer = d.layers[0].id;
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 60.0)), look);
    d.insert(Some(layer), 0, n).unwrap();
    d
}

/// The document on a letter page, 36 pt in from its top-left corner.
fn page<'a>(d: &'a Document, marks: Option<&'a Node>) -> PrintPage<'a> {
    PrintPage {
        doc: d,
        size: (612.0, 792.0),
        view: Affine::IDENTITY,
        window: None,
        place: Affine::translate((36.0, 36.0)),
        copies: &[],
        area: d.artboards[0].rect,
        marks,
        negative: false,
        ink: None,
    }
}

fn text(out: &EpsOutput) -> String {
    String::from_utf8(out.bytes.clone()).unwrap()
}

/// Printed at a tenth of its size, a warped image's pieces still reach half a point past their
/// triangles on the paper.
#[test]
fn a_warped_images_pieces_overlap_as_far_on_a_sheet_printed_smaller() {
    use vectorcraft_doc::{ImageBlob, ImageObject};
    let mut d = Document::new(1000.0, 1000.0);
    let mut png = vec![];
    image::RgbImage::from_pixel(80, 80, image::Rgb([0, 0, 0])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    d.images.insert("pic".into(), ImageBlob::png(png));
    let xf = Affine::translate((100.0, 100.0)) * Affine::scale(10.0);
    let im = ImageObject { key: "pic".into(), width: 80, height: 80, xf, link: None, placement: Default::default(), pixels: None };
    let photo = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    let warped = vectorcraft_doc::live::mesh_warp_image(&photo, &im, &|p| p, 16, false, false);
    d.insert(d.default_layer(), 0, warped).unwrap();
    let sheet = PrintPage { place: Affine::scale(0.1), ..page(&d, None) };
    let out = print(&[sheet], &[0], &PrintJob::default()).unwrap();
    // The cells are 5 pt on the paper: a piece inside the image is 6 pt wide with its overlap.
    let mut wide = 0;
    crate::import(&out.bytes).unwrap().document.walk(|n| {
        if let NodeKind::Group { children, clip: true } = &n.kind
            && let Some(b) = children.first().and_then(|c| c.geometric_bounds())
            && b.width() > 5.9
            && b.width() < 6.3
        {
            wide += 1;
        }
    });
    assert_eq!(wide, 2 * 14 * 16, "the pieces that are not at the image's left and right edges");
}

#[test]
fn postscript_print_resolves_brushes_in_their_own_document() {
    use std::sync::Arc;
    use vectorcraft_brush::{BrushKind, find, store};
    use vectorcraft_doc::placed_document::{PageBox, PlacedDocument, prime};
    use vectorcraft_doc::{ImageBlob, LinkInfo};

    let name = "Shared nib";
    let mut d = Document::new(200.0, 100.0);
    let bounds = d.artboards[0].rect;
    let brush = |size| {
        let mut brush = find(&d, "3 pt. Round").unwrap();
        brush.name = name.into();
        let BrushKind::Calligraphic(nib) = &mut brush.kind else { panic!("expected a calligraphic nib") };
        nib.size = size;
        brush
    };
    let (host_brush, linked_brush) = (brush(6.0), brush(24.0));
    store(&mut d, &[host_brush]);
    let line = |id, y| {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0);
        look.stroke_mut().unwrap().brush = Some(name.into());
        Node::path(id, shapes::line((20.0, y).into(), (180.0, y).into()), look)
    };
    let host_stroke = line(d.alloc_id(), 20.0);
    d.insert(d.default_layer(), 0, host_stroke).unwrap();
    let placements = [("linked-nib", 50.0, std::slice::from_ref(&linked_brush)), ("missing-nib", 80.0, &[])];
    for (i, (key, y, brushes)) in placements.into_iter().enumerate() {
        let mut source = Document::new(200.0, 100.0);
        store(&mut source, brushes);
        let stroke = line(source.alloc_id(), y);
        let art = Node::group(NodeId(0), vec![Arc::new(stroke)]);
        let placed = PlacedDocument {
            link: LinkInfo::new("brush.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: bounds.width(),
            height: bounds.height(),
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        prime(&placed, blob.bytes.clone(), (source, art, bounds));
        d.images.insert(key.into(), blob);
        let node = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
        d.insert(d.default_layer(), i + 1, node).unwrap();
    }

    let plan = vectorcraft_pdf::plan(&d, &vectorcraft_pdf::PrintOptions { postscript: true, ..Default::default() }).unwrap();
    let sheet = PrintPage { size: (200.0, 100.0), place: Affine::IDENTITY, ..page(&plan.doc, None) };
    let composite = print(&[sheet], &[0], &PrintJob::default()).unwrap();
    let (_, black) = separation(&d, "Black", Level::Three);
    for (what, output) in [("composite", composite), ("Black plate", black)] {
        let back = crate::import(&output.bytes).unwrap().document;
        let pixels = render_region(&back, bounds, 1.0);
        let ink = |y| pixels.over_white(100, y)[0] < 200;
        assert!(ink(21) && !ink(26), "{what}: the host keeps its narrower nib");
        assert!(ink(56), "{what}: the linked stroke uses its wider nib");
        assert!(ink(80) && !ink(81), "{what}: an unresolved linked nib falls back to a plain stroke");
    }
}

#[test]
fn a_mounted_art_brush_writes_only_the_selected_postscript_ink() {
    use std::sync::Arc;
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, store};
    use vectorcraft_doc::placed_document::{PageBox, PlacedDocument, prime};
    use vectorcraft_doc::{ImageBlob, LinkInfo, Symbol};

    let mut d = Document::new(200.0, 100.0);
    let frame = d.artboards[0].rect;
    let mut linked = Document::new(200.0, 100.0);
    let tip = Node::path(
        linked.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 8.0)),
        Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let brush =
        Brush { name: "Cyan ribbon".into(), kind: BrushKind::Art(ArtBrush { art: tip, colorization: Colorization::None, ..Default::default() }) };
    store(&mut linked, std::slice::from_ref(&brush));
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 2.0);
    look.stroke_mut().unwrap().brush = Some(brush.name.clone());
    store(&mut d, &[brush]);
    let local = Node::path(d.alloc_id(), shapes::line((20.0, 75.0).into(), (180.0, 75.0).into()), look.clone());
    d.insert(d.default_layer(), 0, local).unwrap();
    let line = Node::path(linked.alloc_id(), shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), look);
    linked.symbols.push(Symbol { name: "Ribbon".into(), art: Arc::new(line), dynamic: false });
    let art = Node::new(linked.alloc_id(), NodeKind::SymbolInstance { symbol: "Ribbon".into(), xf: Affine::IDENTITY });
    let placed = PlacedDocument {
        link: LinkInfo::new("cyan-ribbon.vectorcraft"),
        key: "mounted-cyan-ribbon-eps".into(),
        bounding: false,
        page_box: PageBox::Crop,
        width: frame.width(),
        height: frame.height(),
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", vec![47]);
    prime(&placed, blob.bytes.clone(), (linked, art, frame));
    d.images.insert(placed.key.clone(), blob);
    let node = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
    d.insert(d.default_layer(), 1, node).unwrap();
    let (_, black) = separation(&d, "Black", Level::Three);
    let back = crate::import(&black.bytes).unwrap().document;
    let pixels = render_region(&back, frame, 1.0);
    assert!(pixels.over_white(100, 50)[0] > 240, "the cyan brush leaves the Black plate blank");
    assert!(pixels.over_white(100, 75)[0] > 240, "the local cyan brush also leaves the Black plate blank");
    let (_, cyan) = separation(&d, "Cyan", Level::Three);
    let back = crate::import(&cyan.bytes).unwrap().document;
    let pixels = render_region(&back, frame, 1.0);
    assert!(pixels.over_white(100, 50)[0] < 32, "the cyan brush deposits ink on Cyan");
    assert!(pixels.over_white(100, 75)[0] < 32, "the local cyan brush also deposits ink on Cyan");
}

#[test]
fn postscript_symbol_stamp_overprint_matches_direct_paint() {
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter, store};
    use vectorcraft_doc::Symbol;

    let bounds = Rect::new(0.0, 0.0, 200.0, 100.0);
    for discard in [false, true] {
        let mut d = Document::new(200.0, 100.0);
        d.setup.discard_white_overprint = discard;
        let rectangle = |id, rect, color| Node::path(id, shapes::rectangle(rect), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        let backdrop = rectangle(d.alloc_id(), bounds, black);
        d.insert(d.default_layer(), 0, backdrop).unwrap();
        let cyan = rectangle(d.alloc_id(), Rect::new(-10.0, -10.0, 10.0, 0.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let white = rectangle(d.alloc_id(), Rect::new(-10.0, 0.0, 10.0, 10.0), Color::WHITE);
        let direct = Node::group(d.alloc_id(), vec![Arc::new(cyan), Arc::new(white)]);
        d.symbols.push(Symbol { name: "Two inks".into(), art: Arc::new(direct.clone()), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Two inks".into(), xf: Affine::IDENTITY });
        let brushes = [("Direct", direct), ("Symbol", instance)].map(|(name, art)| Brush {
            name: name.into(),
            kind: BrushKind::Scatter(Scatter { art, size: (25.0, 25.0), colorization: Colorization::None, ..Default::default() }),
        });
        store(&mut d, &brushes);
        for (i, (brush, y)) in brushes.iter().zip([25.0, 65.0]).enumerate() {
            let mut appearance = Appearance::basic(Paint::None, Paint::solid(black), 4.0);
            let stroke = appearance.stroke_mut().unwrap();
            stroke.brush = Some(brush.name.clone());
            stroke.overprint = true;
            let line = Node::path(d.alloc_id(), shapes::line((20.0, y).into(), (180.0, y).into()), appearance);
            d.insert(d.default_layer(), i + 1, line).unwrap();
        }

        for ink in ["Cyan", "Black"] {
            let (_, output) = separation(&d, ink, Level::Three);
            let rendered = render_region(&crate::import(&output.bytes).unwrap().document, bounds, 1.0);
            for (kind, y) in [("direct", 25), ("symbol", 65)] {
                assert!((40..160).all(|x| rendered.over_white(x, y - 5)[0] < 32), "{kind} cyan paint at y={y}, {ink} plate");
                let white = ink == "Cyan" || discard;
                assert!(
                    (40..160).all(|x| (rendered.over_white(x, y + 5)[0] > 240) == white),
                    "{kind} white paint at y={y}, {ink} plate, discard={discard}",
                );
            }
        }
    }
}

#[test]
fn colorized_rgb_brush_tips_use_the_selected_postscript_ink() {
    use std::sync::Arc;

    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter, store};
    use vectorcraft_doc::{ImageBlob, ImageObject, Symbol};

    let mut doc = Document::new(200.0, 100.0);
    let bounds = doc.artboards[0].rect;
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let backdrop = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 100.0)), Appearance::basic(black, Paint::None, 0.0));
    doc.insert(doc.default_layer(), 0, backdrop).unwrap();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(20, 20, image::Rgb([255, 0, 0])))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    doc.images.insert("tip".into(), ImageBlob::png(png));
    let mut art = Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "tip".into(),
            width: 20,
            height: 20,
            xf: Affine::translate((-10.0, -10.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    art.extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
    doc.symbols.push(Symbol { name: "Image".into(), art: Arc::new(art.clone()), dynamic: false });
    let symbol = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Image".into(), xf: Affine::IDENTITY });
    let brushes = [("Direct", art), ("Symbol", symbol)].map(|(name, art)| Brush {
        name: name.into(),
        kind: BrushKind::Scatter(Scatter { art, size: (25.0, 25.0), colorization: Colorization::None, ..Default::default() }),
    });
    store(&mut doc, &brushes);
    for (index, (brush, y)) in brushes.iter().zip([25.0, 65.0]).enumerate() {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::gray(1.0)), 4.0);
        let stroke = look.stroke_mut().unwrap();
        stroke.brush = Some(brush.name.clone());
        stroke.overprint = true;
        let line = Node::path(doc.alloc_id(), shapes::line((20.0, y).into(), (180.0, y).into()), look);
        doc.insert(doc.default_layer(), index + 1, line).unwrap();
    }
    for level in [Level::Two, Level::Three] {
        for ink in ["Black", "Cyan"] {
            let (_, output) = separation(&doc, ink, level);
            let rendered = render_region(&crate::import(&output.bytes).unwrap().document, bounds, 1.0);
            for y in [25, 65] {
                let pixel = rendered.over_white(90, y);
                let over_black = rendered.over_white(50, y);
                if ink == "Cyan" {
                    assert!((20..100).contains(&pixel[0]), "red luminance gives partial coverage: {level:?} at y={y}: {pixel:?}");
                    assert_eq!(over_black, pixel, "the stamp gives the same coverage in the backdrop area: {level:?} at y={y}");
                } else {
                    assert_eq!(pixel[0], pixel[1], "{level:?} {ink} at y={y}: {pixel:?}");
                    assert_eq!(pixel[1], pixel[2], "{level:?} {ink} at y={y}: {pixel:?}");
                    assert!(pixel[0] > 240, "Cyan puts no ink on Black: {level:?} at y={y}: {pixel:?}");
                    assert!(over_black[0] < 32, "Cyan leaves the Black backdrop intact: {level:?} at y={y}: {over_black:?}");
                }
            }
            if ink == "Cyan" {
                // The importer previews the plate's single ink through CMYK, which can tint RGB gray.
                let space = if level == Level::Two { "[/Separation /Black /DeviceCMYK" } else { "[/DeviceN [/Black ] /DeviceCMYK" };
                assert!(text(&output).contains(space), "{level:?}: the image uses only the plate's ink");
            }
        }
    }
}

#[test]
fn postscript_stamp_draws_a_hidden_symbol_root() {
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter, store};
    use vectorcraft_doc::Symbol;

    let mut doc = Document::new(200.0, 100.0);
    let bounds = doc.artboards[0].rect;
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let rectangle = |id, rect| Node::path(id, shapes::rectangle(rect), Appearance::basic(black.clone(), Paint::None, 0.0));
    let shown = rectangle(doc.alloc_id(), Rect::new(-10.0, -10.0, 10.0, 0.0));
    let mut hidden = rectangle(doc.alloc_id(), Rect::new(-10.0, 0.0, 10.0, 10.0));
    hidden.visible = false;
    let mut root = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(hidden)]);
    root.visible = false;
    doc.symbols.push(Symbol { name: "Stamp".into(), art: Arc::new(root), dynamic: false });
    let art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    store(
        &mut doc,
        &[Brush {
            name: "Stamp".into(),
            kind: BrushKind::Scatter(Scatter { art, size: (25.0, 25.0), colorization: Colorization::None, ..Default::default() }),
        }],
    );
    for (i, (y, overprint)) in [(25.0, false), (65.0, true)].into_iter().enumerate() {
        let mut appearance = Appearance::basic(Paint::None, black.clone(), 4.0);
        let stroke = appearance.stroke_mut().unwrap();
        stroke.brush = Some("Stamp".into());
        stroke.overprint = overprint;
        let line = Node::path(doc.alloc_id(), shapes::line((20.0, y).into(), (180.0, y).into()), appearance);
        doc.insert(doc.default_layer(), i, line).unwrap();
    }
    let (_, output) = separation(&doc, "Black", Level::Three);
    let rendered = render_region(&crate::import(&output.bytes).unwrap().document, bounds, 1.0);
    for y in [25, 65] {
        assert!((40..160).any(|x| rendered.over_white(x, y - 5)[0] < 32), "the root draws at y={y}");
        assert!((40..160).all(|x| rendered.over_white(x, y + 5)[0] > 240), "the hidden child stays hidden at y={y}");
    }
}

#[test]
fn expanded_postscript_stamps_match_ordinary_stamp_nesting() {
    use std::sync::Arc;

    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter, store};
    use vectorcraft_doc::Symbol;

    let mut doc = Document::new(200.0, 100.0);
    let bounds = doc.artboards[0].rect;
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(-8.0, -8.0, 8.0, 8.0)), Appearance::basic(black.clone(), Paint::None, 0.0));
    let mut brushes = Vec::new();
    for depth in 1..=8 {
        let symbol = format!("Stamp {depth}");
        doc.symbols.push(Symbol { name: symbol.clone(), art: Arc::new(art), dynamic: false });
        art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
        // The brush itself occupies one of the eight levels.
        if depth >= 7 {
            let name = format!("Brush {depth}");
            brushes.push(Brush {
                name: name.clone(),
                kind: BrushKind::Scatter(Scatter { art: art.clone(), size: (25.0, 25.0), colorization: Colorization::None, ..Default::default() }),
            });
            for (row, overprint) in [false, true].into_iter().enumerate() {
                let y = (20 * (2 * (depth - 7) + row + 1)) as f64;
                let mut appearance = Appearance::basic(Paint::None, black.clone(), 4.0);
                let stroke = appearance.stroke_mut().unwrap();
                stroke.brush = Some(name.clone());
                stroke.overprint = overprint;
                let line = Node::path(doc.alloc_id(), shapes::line((20.0, y).into(), (180.0, y).into()), appearance);
                doc.insert(doc.default_layer(), 2 * (depth - 7) + row, line).unwrap();
            }
        }
    }
    store(&mut doc, &brushes);
    let (_, output) = separation(&doc, "Black", Level::Three);
    let rendered = render_region(&crate::import(&output.bytes).unwrap().document, bounds, 1.0);
    for y in [20, 40] {
        assert!((40..160).any(|x| rendered.over_white(x, y)[0] < 32), "a stamp within the limit draws at y={y}");
    }
    for y in [60, 80] {
        assert!((40..160).all(|x| rendered.over_white(x, y)[0] > 240), "a stamp past the limit leaves paper at y={y}");
    }
    let warnings = output.warnings.iter().filter(|w| w.contains("brush stamp artwork was left out"));
    assert_eq!(warnings.count(), 1, "{:?}", output.warnings);
}

#[test]
fn pages_follow_dsc_and_repeat_for_copies() {
    let d = doc();
    let mark =
        Node::path(NodeId(9999), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, Paint::registration(), 0.25));
    let pages = [page(&d, None), PrintPage { size: (792.0, 612.0), ..page(&d, Some(&mark)) }];
    let job = PrintJob { title: "Job".into(), created: Some(0), ..PrintJob::default() };
    let out = print(&pages, &[0, 1, 0, 1], &job).unwrap();
    let ps = text(&out);
    assert!(ps.starts_with("%!PS-Adobe-3.0\n") && ps.ends_with("%%EOF\n"));
    let dsc = |key: &str| ps.lines().filter_map(|l| l.strip_prefix(key)).map(str::trim).collect::<Vec<_>>();
    assert_eq!(dsc("%%Pages:"), ["4"]);
    assert_eq!(dsc("%%Page:"), ["1 1", "2 2", "3 3", "4 4"]);
    assert_eq!(dsc("%%PageBoundingBox:"), ["0 0 612 792", "0 0 792 612", "0 0 612 792", "0 0 792 612"]);
    assert_eq!(dsc("%%BoundingBox:"), ["0 0 792 792"]);
    assert_eq!(dsc("%%LanguageLevel:"), ["3"]);
    assert_eq!(ps.matches("showpage").count(), 4);
    assert!(ps.contains("<< /PageSize [792 612] >> setpagedevice"));
    // The marks are drawn in Registration on the pages that have them.
    assert_eq!(ps.matches("/All /DeviceCMYK").count(), 2, "{ps}");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    // The PostScript reader reads the first page back: the rectangle 36 pt in, clipped to the
    // artboard.
    let back = crate::import(&out.bytes).unwrap();
    let art = back.document.layers[0].children().unwrap().clone();
    let clipped = art[0].children().unwrap();
    assert_eq!(clipped[0].geometric_bounds().unwrap(), Rect::new(36.0, 36.0, 236.0, 136.0));
    assert_eq!(clipped[1].geometric_bounds().unwrap(), Rect::new(56.0, 56.0, 156.0, 96.0));
    assert!(back.warnings.iter().any(|w| w.contains("first of the file's 4 pages")), "{:?}", back.warnings);
}

/// A 200 × 100 pt document that places the same 64 × 64 RGB noise image at each x position.
fn image_doc(xs: &[f64]) -> Document {
    let mut d = Document::new(200.0, 100.0);
    let pixels: Vec<u8> = (0u32..64 * 64 * 3).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(64, 64, pixels).unwrap())
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    d.images.insert("noise".into(), vectorcraft_doc::ImageBlob::png(png));
    for (i, &x) in xs.iter().enumerate() {
        let im = vectorcraft_doc::ImageObject {
            key: "noise".into(),
            width: 64,
            height: 64,
            xf: Affine::translate((x, 10.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        d.insert(d.default_layer(), i, n).unwrap();
    }
    d
}

/// The bounds of the images the PostScript reader imports from `bytes`.
fn images_read_back(bytes: &[u8]) -> Vec<Rect> {
    let back = crate::import(bytes).unwrap();
    let mut bounds = Vec::new();
    back.document.walk(|n| {
        if matches!(&n.kind, NodeKind::Image(_)) {
            bounds.push(n.geometric_bounds().unwrap());
        }
    });
    bounds
}

#[test]
fn binary_data_sends_the_image_bytes_as_they_are() {
    let d = image_doc(&[10.0]);
    for level in [Level::Two, Level::Three] {
        let ascii = print(&[page(&d, None)], &[0, 0], &PrintJob { level, ..PrintJob::default() }).unwrap();
        let binary = print(&[page(&d, None)], &[0, 0], &PrintJob { level, data: DataFormat::Binary, ..PrintJob::default() }).unwrap();
        let a = text(&ascii);
        assert!(a.contains("%%DocumentData: Clean7Bit\n") && a.contains("/ASCII85Decode") && !a.contains("%%BeginData"));
        // Binary: no ASCII85, a counted block per page (the sheet repeats for its copy).
        let b = &binary.bytes;
        let count = |s: &str| b.windows(s.len()).filter(|w| *w == s.as_bytes()).count();
        assert_eq!(count("%%DocumentData: Binary\n"), 1, "level {level:?}");
        assert_eq!(count("/ASCII85Decode") + count("%%DocumentData: Clean7Bit"), 0, "level {level:?}");
        assert_eq!(count("%%EndData\n"), 2, "level {level:?}");
        assert_eq!(count("/SubFileDecode filter def\n"), 2, "level {level:?}");
        assert!(b.len() * 10 < ascii.bytes.len() * 9, "binary {} vs ASCII {}", b.len(), ascii.bytes.len());
        // The block holds exactly the bytes `%%BeginData:` counts, then `%%EndData`.
        let begin = b.windows(13).position(|w| w == b"%%BeginData: ").unwrap();
        let line_end = begin + b[begin..].iter().position(|c| *c == b'\n').unwrap();
        let n: usize = std::str::from_utf8(&b[begin + 13..line_end]).unwrap().split(' ').next().unwrap().parse().unwrap();
        assert_eq!(&b[line_end + 1 + n..line_end + 1 + n + 11], b"\n%%EndData\n", "level {level:?}");
        // The PostScript reader reads the binary file back as it reads the ASCII one.
        let images = images_read_back(&ascii.bytes);
        assert_eq!(images.len(), 1, "level {level:?}");
        assert_eq!(images_read_back(b), images, "level {level:?}");
    }
}

#[test]
fn binary_data_reports_reused_level_two_image_arrays() {
    let d = image_doc(&[10.0, 90.0]);
    let pages = [page(&d, None)];
    let job = PrintJob { level: Level::Two, data: DataFormat::Binary, ..PrintJob::default() };
    let binary = print(&pages, &[0, 0], &job).unwrap();
    assert_eq!(binary.setting_notes, ["Binary output sends Level 2 images placed more than once as ASCII85 text"]);
    assert!(text(&binary).contains("/VCim0 [\n<~"));

    let ascii = print(&pages, &[0, 0], &PrintJob { data: DataFormat::Ascii, ..job.clone() }).unwrap();
    assert!(ascii.setting_notes.is_empty());
    let images = images_read_back(&ascii.bytes);
    assert_eq!(images.len(), 2);
    assert_ne!(images[0], images[1]);
    assert_eq!(images_read_back(&binary.bytes), images);

    let level_three = print(&pages, &[0, 0], &PrintJob { level: Level::Three, ..job }).unwrap();
    assert!(level_three.setting_notes.is_empty());
}

#[test]
fn binary_data_adds_no_note_for_a_single_level_two_image_placement() {
    let d = image_doc(&[10.0]);
    let job = PrintJob { level: Level::Two, data: DataFormat::Binary, ..PrintJob::default() };
    let out = print(&[page(&d, None)], &[0], &job).unwrap();
    assert!(out.setting_notes.is_empty());
}

#[test]
fn binary_data_leaves_a_file_without_images_as_text() {
    let d = doc();
    let out = print(&[page(&d, None)], &[0], &PrintJob { data: DataFormat::Binary, ..PrintJob::default() }).unwrap();
    let ps = text(&out);
    assert!(ps.contains("%%DocumentData: Clean7Bit\n") && !ps.contains("%%BeginData"));
    assert_eq!(out.bytes, print(&[page(&d, None)], &[0], &PrintJob::default()).unwrap().bytes);
}

#[test]
fn copies_on_a_sheet_draw_the_art_and_marks_once_each() {
    let d = doc();
    let mark =
        Node::path(NodeId(9999), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, Paint::registration(), 0.25));
    let moves = [kurbo::Vec2::ZERO, kurbo::Vec2::new(218.0, 0.0), kurbo::Vec2::new(0.0, 118.0)];
    let sheet = PrintPage { copies: &moves, ..page(&d, Some(&mark)) };
    let ps = text(&print(&[sheet], &[0], &PrintJob::default()).unwrap());
    // The art is placed three times, the second 218 pt right and the third 118 pt down, and its
    // spot color space and the marks' are defined once.
    assert_eq!(ps.matches("[1 0 0 1 36 36] cm\n").count(), 1, "{ps}");
    assert!(ps.contains("[1 0 0 1 254 36] cm\n") && ps.contains("[1 0 0 1 36 154] cm\n"), "{ps}");
    assert_eq!(ps.matches("/All /DeviceCMYK").count(), 1, "{ps}");
    assert!(ps.contains("q\n[1 0 0 1 218 0] cm\n") && ps.contains("q\n[1 0 0 1 0 118] cm\n"), "{ps}");
    // A mark off the page around the first copy still prints around a later copy that has it on the page.
    let look = Appearance::basic(Paint::None, Paint::registration(), 0.25);
    let off = Node::path(NodeId(9998), shapes::rectangle(Rect::new(-100.0, -100.0, -90.0, -90.0)), look);
    let later = [kurbo::Vec2::ZERO, kurbo::Vec2::new(200.0, 200.0)];
    let ps = text(&print(&[PrintPage { copies: &later, ..page(&d, Some(&off)) }], &[0], &PrintJob::default()).unwrap());
    assert_eq!(ps.matches("/All /DeviceCMYK").count(), 1, "{ps}");
    // One copy unmoved is the page without copies.
    let one = [kurbo::Vec2::ZERO];
    let single = text(&print(&[PrintPage { copies: &one, ..page(&d, Some(&mark)) }], &[0], &PrintJob::default()).unwrap());
    assert_eq!(single, text(&print(&[page(&d, Some(&mark))], &[0], &PrintJob::default()).unwrap()));
}

/// The sheets of one document share its prepared copy, which is dropped before the next document is
/// prepared, and the pages keep the order of the job.
#[test]
fn documents_are_prepared_one_at_a_time() {
    let [cyan, black, unprinted] = [doc(), doc(), doc()];
    let wide = |d| PrintPage { size: (792.0, 612.0), ..page(d, None) };
    let pages = [page(&cyan, None), page(&black, None), wide(&cyan), page(&unprinted, None), wide(&black)];
    let order = [0, 1, 2, 4, 0];
    let prepared = |first: usize| {
        let mut d = doc();
        let look = Appearance::basic(Paint::solid(Color::gray(if first == 0 { 0.25 } else { 0.75 })), Paint::None, 0.0);
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), look);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        d
    };
    let job = PrintJob::default();
    let (mut firsts, mut last) = (vec![], std::sync::Weak::new());
    let out = print_preparing(&pages, &order, &job, |first| {
        assert!(last.upgrade().is_none(), "the document prepared before sheet {first} is still held");
        firsts.push(first);
        let d = prepared(first);
        last = std::sync::Arc::downgrade(&d.layers[0]);
        Ok(Some(d))
    })
    .unwrap();
    assert_eq!(firsts, [0, 1]);
    let [cyan, black] = [prepared(0), prepared(1)];
    let whole = print(&[page(&cyan, None), page(&black, None), wide(&cyan), page(&unprinted, None), wide(&black)], &order, &job).unwrap();
    assert_eq!(text(&out), text(&whole));
    let failed = print_preparing(&pages, &order, &job, |_| Err("no room".into()));
    assert_eq!(failed.err().as_deref(), Some("no room"));
}

#[test]
fn separations_screens_flatness_negatives_and_tiles() {
    let d = doc();
    let sheet = PrintPage { negative: true, ink: Some(("Cyan", 85.0, 15.0)), window: Some(Rect::new(0.0, 0.0, 100.0, 100.0)), ..page(&d, None) };
    let job = PrintJob { level: Level::Two, flatness: Some(3.0), ..PrintJob::default() };
    let ps = text(&print(&[sheet], &[0], &job).unwrap());
    assert!(ps.contains("%%PlateColor: Cyan\n"));
    assert!(ps.contains("85 15 {dup mul exch dup mul add 1 exch sub} setscreen"));
    assert!(ps.contains("{1 exch sub} settransfer 1 g 0 0 612 792 rectfill"));
    assert!(ps.contains("3 setflat"));
    assert!(ps.contains("%%LanguageLevel: 2"));
    // The tile clips the page.
    assert!(ps.contains("0 0 m\n100 0 l\n100 100 l\n0 100 l\n"), "{ps}");
    assert!(print(&[], &[], &job).is_err());
    assert!(print(&[PrintPage { size: (f64::NAN, 1.0), ..page(&d, None) }], &[0], &job).is_err());
}

/// A composite job of an RGB document shows both ends of a gradient from a spot ink defined in RGB
/// to an RGB color as RGB colors, with a warning. One from the ink to a CMYK color keeps the ink.
/// The gradient is in the art, then in the page's marks.
#[test]
fn composite_jobs_show_the_rgb_colors_of_spot_gradients() {
    let orange = Color::rgb(1.0, 0.5, 0.0);
    let (rgb, cmyk) = (Color::rgb(0.2, 0.7, 0.4), Color::cmyk(0.6, 0.0, 0.0, 0.0));
    for (other, keeps, in_marks) in [(rgb, false, false), (cmyk, true, false), (rgb, false, true), (cmyk, true, true)] {
        let mut d = Document::new(200.0, 100.0);
        d.swatches.push(Swatch { name: "Job Ink".into(), paint: Paint::solid(orange), global: true, spot: true });
        let ink = GradientStop { swatch: Some("Job Ink".into()), ..GradientStop::new(0.0, orange) };
        let g = Gradient::new(GradientKind::Linear, vec![ink, GradientStop::new(1.0, other)]);
        let look = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0);
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 60.0)), look);
        if !in_marks {
            d.insert(Some(d.layers[0].id), 0, n.clone()).unwrap();
        }
        let out = print(&[page(&d, in_marks.then_some(&n))], &[0], &PrintJob { level: Level::Three, ..PrintJob::default() }).unwrap();
        let ps = text(&out);
        let what = format!("{other:?}, in the marks: {in_marks}: {:?}\n{ps}", out.warnings);
        assert_eq!(ps.contains("/DeviceN [/Cyan (Job Ink) cvn ]"), keeps, "{what}");
        assert_eq!(ps.contains("/ColorSpace /DeviceRGB") && ps.contains("/C0 [1 0.5 0] /C1 [0.2 0.7 0.4]"), !keeps, "{what}");
        assert_eq!(out.warnings.iter().any(|w| w.contains("without the spot ink") && w.contains("composite print jobs")), !keeps, "{what}");
        assert!(!out.warnings.iter().any(|w| w.contains("written in CMYK")), "{what}");
    }
}

/// A linear gradient across the page from 100% of a spot swatch named Cyan to `last`.
fn from_cyan_swatch(last: GradientStop) -> Paint {
    let first = GradientStop { swatch: Some("Cyan".into()), ..GradientStop::new(0.0, Color::rgb(1.0, 0.5, 0.0)) };
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![first, last]));
    g.geom = Some(GradientGeom { start: Point::new(30.0, 50.0), end: Point::new(170.0, 50.0), aspect: 1.0, focal: None });
    Paint::Gradient(Box::new(g))
}

/// Make the document's swatch named Cyan an orange spot swatch.
fn name_a_spot_cyan(d: &mut Document) {
    d.swatches.retain(|s| s.name != "Cyan");
    d.swatches.push(Swatch { name: "Cyan".into(), paint: Paint::solid(Color::rgb(1.0, 0.5, 0.0)), global: true, spot: true });
}

/// A composite job shows a gradient that mixes a spot ink named Cyan with another color in the
/// colors of its stops, with a warning.
#[test]
fn composite_jobs_show_the_colors_of_a_spot_ink_named_for_a_process_plate() {
    let mut d = Document::new(200.0, 100.0);
    name_a_spot_cyan(&mut d);
    let blue = Color::rgb(0.2, 0.4, 0.8);
    d.swatches.push(Swatch { name: "Job Ink".into(), paint: Paint::solid(blue), global: true, spot: true });
    let last = GradientStop { swatch: Some("Job Ink".into()), ..GradientStop::new(1.0, blue) };
    let look = Appearance::basic(from_cyan_swatch(last), Paint::None, 0.0);
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), look);
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let out = print(&[page(&d, None)], &[0], &PrintJob::default()).unwrap();
    let ps = text(&out);
    assert!(!ps.contains("/DeviceN") && !ps.contains("/Separation"), "{ps}");
    assert!(ps.contains("/ColorSpace /DeviceRGB") && ps.contains("/C0 [1 0.5 0] /C1 [0.2 0.4 0.8]"), "{ps}");
    let warned = out.warnings.iter().filter(|w| *w == crate::scene::SPOT_GRADIENTS_RGB).count();
    assert_eq!(warned, 1, "{:?}", out.warnings);
}

/// A zero-coverage stop linked to a spot swatch named Cyan adds no ink to a composite gradient.
#[test]
fn composite_jobs_keep_spot_ink_beside_a_zero_coverage_cyan_stop() {
    for tint in [0.0, f32::INFINITY] {
        let mut d = Document::new(200.0, 100.0);
        name_a_spot_cyan(&mut d);
        let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
        d.swatches.push(Swatch { name: "Gold Ink".into(), paint: Paint::solid(gold), global: true, spot: true });
        let ink = GradientStop { swatch: Some("Gold Ink".into()), ..GradientStop::new(0.0, gold) };
        let cyan = GradientStop { swatch: Some("Cyan".into()), tint, plates: Some([0.0; 4]), ..GradientStop::new(0.5, Color::rgb(1.0, 1.0, 1.0)) };
        let magenta = GradientStop::new(1.0, Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let g = Gradient::new(GradientKind::Linear, vec![ink, cyan, magenta]);
        let look = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0);
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), look);
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let out = print(&[page(&d, None)], &[0], &PrintJob::default()).unwrap();
        let ps = text(&out);
        assert!(ps.contains("/DeviceN [/Magenta (Gold Ink) cvn ]"), "tint {tint}: {ps}");
        assert!(!out.warnings.iter().any(|w| w.contains("spot")), "tint {tint}: {:?}", out.warnings);
    }
}

/// Beside an RGB color alone, that stop leaves the gradient in the RGB colors its stops store.
#[test]
fn composite_jobs_keep_stored_colors_beside_a_zero_coverage_cyan_stop() {
    let mut d = Document::new(200.0, 100.0);
    name_a_spot_cyan(&mut d);
    let cyan = GradientStop { swatch: Some("Cyan".into()), tint: 0.0, plates: Some([0.0; 4]), ..GradientStop::new(0.0, Color::rgb(1.0, 1.0, 1.0)) };
    let g = Gradient::new(GradientKind::Linear, vec![cyan, GradientStop::new(1.0, Color::rgb(0.2, 0.7, 0.4))]);
    let look = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0);
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), look);
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let out = print(&[page(&d, None)], &[0], &PrintJob { level: Level::Three, ..PrintJob::default() }).unwrap();
    let ps = text(&out);
    assert!(ps.contains("/ColorSpace /DeviceRGB") && ps.contains("/C0 [1 1 1] /C1 [0.2 0.7 0.4]"), "{ps}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);
}

/// On a page that the output device separates, a spot ink named Cyan is the process ink in a
/// gradient with another spot ink, which keeps its plate. Overprinting, each ink is drawn alone.
#[test]
fn a_spot_ink_named_for_a_process_plate_joins_that_plate_on_an_in_rip_page() {
    let ink = GradientStop { swatch: Some("Ink".into()), ..GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 1.0)) };
    let rect = shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0));
    let plain = Node::path(NodeId(0), rect, Appearance::basic(from_cyan_swatch(ink.clone()), Paint::None, 0.0));
    let mut d = over(None, &[plain]);
    name_a_spot_cyan(&mut d);
    let out = in_rip(&d, serde_json::json!({}), Level::Three);
    let ps = text(&out);
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan (Ink) cvn ] /DeviceCMYK") && ps.contains("/C0 [1 0] /C1 [0 1]"), "{ps}");
    assert!(ps.contains("/SeparationColorNames [(Ink) cvn]\n"), "the swatch has no plate of its own: {ps}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);

    let mut d = over_cyan(from_cyan_swatch(ink));
    name_a_spot_cyan(&mut d);
    let ps = text(&in_rip(&d, serde_json::json!({}), Level::Three));
    let art = overprinted(&ps);
    assert!(ps.contains("/VCdn1 [/Separation /Cyan "), "{ps}");
    assert_eq!(art.matches("shfill").count(), 2, "{art}");
    assert!(art.contains("VCdn1") && art.contains("VCsp0") && !art.contains("VCdn0"), "{art}");
}

/// On such a page, a stop without ink linked to the swatch named Cyan is written with no ink beside
/// a Registration stop, whatever color it stores.
#[test]
fn registration_keeps_all_process_plates_beside_a_zero_coverage_cyan_stop() {
    let registration = GradientStop { swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), ..GradientStop::new(0.0, Color::BLACK) };
    let stored = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let cyan = GradientStop { swatch: Some("Cyan".into()), tint: 0.0, plates: Some([0.0; 4]), ..GradientStop::new(1.0, stored) };
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![registration, cyan]));
    g.geom = Some(GradientGeom { start: Point::new(30.0, 50.0), end: Point::new(170.0, 50.0), aspect: 1.0, focal: None });
    let mut d = Document::new(200.0, 100.0);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    name_a_spot_cyan(&mut d);
    let rect = shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0));
    let art = Node::path(d.alloc_id(), rect, Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0));
    d.insert(Some(d.layers[0].id), 0, art).unwrap();
    let ps = text(&in_rip(&d, serde_json::json!({}), Level::Three));
    assert!(ps.contains("/ColorSpace /DeviceCMYK") && ps.contains("/C0 [1 1 1 1] /C1 [0 0 0 0]"), "{ps}");
}

/// A 200 × 100 pt CMYK document with spot swatch `Ink` (100% K): a rectangle over the whole page
/// painted `under`, when there is one, then `art`.
fn over(under: Option<Paint>, art: &[Node]) -> Document {
    let mut d = Document::new(200.0, 100.0);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), global: true, spot: true });
    let layer = d.layers[0].id;
    let under = under.map(|p| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Appearance::basic(p, Paint::None, 0.0)));
    for mut n in under.into_iter().chain(art.iter().cloned()) {
        n.id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

/// Ink `ink`'s plate of `d` as the print plan separates it for PostScript, and as a PostScript
/// separation at `level` read back, both drawn at 1 px a point.
fn plate_of(d: &Document, ink: &str, level: Level) -> (Image, Image) {
    let area = Rect::new(0.0, 0.0, 200.0, 100.0);
    let (plate, out) = separation(d, ink, level);
    let back = crate::import(&out.bytes).unwrap().document;
    (render_region(&plate, area, 1.0), render_region(&back, area, 1.0))
}

/// Ink `ink`'s plate of `d` as the print plan separates it for PostScript, and that plate written
/// as a PostScript separation at `level`.
fn separation(d: &Document, ink: &str, level: Level) -> (Document, EpsOutput) {
    let area = Rect::new(0.0, 0.0, 200.0, 100.0);
    let settings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
    let plan = vectorcraft_pdf::plan(d, &vectorcraft_pdf::PrintOptions { settings, postscript: true, ..Default::default() }).unwrap();
    let i = plan.sheets.iter().find(|s| s.ink.as_ref().is_some_and(|p| p.name == ink)).and_then(|s| s.plate).unwrap();
    let plate = &plan.plates[i];
    let page = PrintPage {
        doc: plate,
        size: (200.0, 100.0),
        view: Affine::IDENTITY,
        window: None,
        place: Affine::IDENTITY,
        copies: &[],
        area,
        marks: None,
        negative: false,
        ink: Some((ink, 85.0, 15.0)),
    };
    let out = print(&[page], &[0], &PrintJob { level, ..PrintJob::default() }).unwrap();
    assert!(level == Level::Three || !text(&out).contains("shfill"), "Level 2 has no smooth shadings");
    (plate.clone(), out)
}

/// Ink `ink`'s PostScript plate of `art` over a page of 100% `ink` (`under`), checked against the
/// plate of `art` alone (drawn from the print plan, or with `postscript` from its PostScript
/// plate): where `art` puts none of the ink down, the ink under it prints, and where it puts ink
/// down, its own amount prints. The pixels of the page where `art` alone puts no ink, those of
/// them where the ink under it does not print, and the pixels where `art` puts ink down that do
/// not print its amount.
fn keeps_the_ink_below(art: &[Node], under: &Paint, ink: &str, level: Level, postscript: bool) -> (usize, usize, usize) {
    let (plan, own) = plate_of(&over(None, art), ink, level);
    let alone = if postscript { own } else { plan };
    let (_, printed) = plate_of(&over(Some(under.clone()), art), ink, level);
    // Pixels whose neighbors all have paper (or all have ink) on the plate of `art` alone: an
    // edge falls on either side of a pixel's center, and the edge of the inked part is lightest.
    let around = |x: u32, y: u32, paper: bool| {
        (x.saturating_sub(1)..=(x + 1).min(alone.width - 1))
            .all(|i| (y.saturating_sub(1)..=(y + 1).min(alone.height - 1)).all(|j| (alone.over_white(i, j)[0] >= 254) == paper))
    };
    let (mut paper, mut knocked_out, mut wrong) = (0, 0, 0);
    for y in 0..alone.height {
        for x in 0..alone.width {
            let (a, p) = (alone.over_white(x, y)[0], printed.over_white(x, y)[0]);
            if around(x, y, true) {
                paper += 1;
                knocked_out += usize::from(p > 60);
            } else if around(x, y, false) {
                wrong += usize::from(a.abs_diff(p) > 48);
            }
        }
    }
    (paper, knocked_out, wrong)
}

/// A rectangle from (20, 10) to (180, 90) with `fill` and `stroke` (16 pt), each set to
/// overprint.
fn overprinting(fill: Paint, stroke: Paint) -> Node {
    let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), Appearance::basic(fill, stroke, 16.0));
    for it in &mut n.appearance.items {
        *it.overprint_mut() = true;
    }
    n
}

/// `stops` (offset, color) as a `kind` gradient placed at `geom`, spreading as `spread`.
fn gradient(kind: GradientKind, stops: &[(f32, Color)], geom: GradientGeom, spread: GradientSpread) -> Paint {
    let stops = stops.iter().map(|(o, c)| GradientStop::new(*o, *c)).collect();
    let mut g = GradientPaint::new(Gradient { spread, repeats: 2, ..Gradient::new(kind, stops) });
    g.geom = Some(geom);
    Paint::Gradient(Box::new(g))
}

#[test]
fn an_overprinting_gradient_keeps_the_ink_below_where_it_puts_none_on_a_postscript_plate() {
    // Cyan in the outer stops, none from 0.3 to 0.6 (magenta only there).
    let (inked, none) = (Color::cmyk(0.6, 0.3, 0.0, 0.0), Color::cmyk(0.0, 0.3, 0.0, 0.0));
    let stops = [(0.0, inked), (0.3, none), (0.6, none), (1.0, inked)];
    let c = Point::new(100.0, 50.0);
    let around = GradientGeom { start: c, end: c + Vec2::new(70.0, -20.0), aspect: 0.7, focal: None };
    let across = GradientGeom { start: Point::new(30.0, 40.0), end: Point::new(170.0, 60.0), aspect: 1.0, focal: None };
    let pad = GradientSpread::Pad;
    let fills = [
        ("linear", gradient(GradientKind::Linear, &stops, across, pad)),
        ("radial", gradient(GradientKind::Radial, &stops, around, pad)),
        ("off-center radial", gradient(GradientKind::Radial, &stops, GradientGeom { focal: Some(c + Vec2::new(-20.0, 10.0)), ..around }, pad)),
        ("conic", gradient(GradientKind::Conic, &stops, around, pad)),
        ("diamond", gradient(GradientKind::Diamond, &stops, around, pad)),
        ("repeating linear", gradient(GradientKind::Linear, &stops, across, GradientSpread::Repeat)),
        ("reflecting radial", gradient(GradientKind::Radial, &stops, around, GradientSpread::Reflect)),
        // A hard edge: two stops at 0.5, the inked half first.
        ("hard edge", gradient(GradientKind::Linear, &[(0.0, inked), (0.5, inked), (0.5, none), (1.0, none)], across, pad)),
        // Starting and ending with no cyan, padding past both ends.
        ("none at the ends", gradient(GradientKind::Linear, &[(0.2, none), (0.4, none), (0.5, inked), (0.8, none)], across, pad)),
    ];
    // Many stretches with no cyan.
    let many: Vec<(f32, Color)> = (0..16).map(|i| (i as f32 / 15.0, if i % 4 < 2 { inked } else { none })).collect();
    let fills = fills.into_iter().chain([("many stops", gradient(GradientKind::Linear, &many, across, pad))]);
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let cases: Vec<_> = fills.map(|(name, fill)| (name, overprinting(fill, Paint::None), cyan.clone(), "Cyan")).collect();
    assert_keeps_the_ink_below(&cases);
}

/// With Discard White Overprint, a process white fill or stroke marked to overprint knocks out the
/// cyan below it on the Cyan plate and is written without overprinting, as in composite output.
/// Without the setting, and for a white linked to a spot swatch with a color at a tint above 0%,
/// the cyan below it prints.
#[test]
fn white_overprints_knock_out_on_postscript_plates_with_discard_white_overprint() {
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let spot_white = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 0.0), swatch: Some("White Ink".into()), tint: 1.0 };
    // The fill is sampled in the rectangle's middle, the stroke on its top edge.
    let (fill_at, stroke_at) = ((100, 50), (100, 10));
    let cases = [
        ("process white fill", overprinting(white.clone(), Paint::None), fill_at, true, true),
        ("process white stroke", overprinting(Paint::None, white.clone()), stroke_at, true, true),
        ("process white fill without the setting", overprinting(white.clone(), Paint::None), fill_at, false, false),
        ("process white stroke without the setting", overprinting(Paint::None, white), stroke_at, false, false),
        ("spot white fill", overprinting(spot_white.clone(), Paint::None), fill_at, true, false),
        ("spot white stroke", overprinting(Paint::None, spot_white), stroke_at, true, false),
    ];
    let mut failed = vec![];
    for (name, art, (x, y), discard, knocks_out) in cases {
        let mut d = over(Some(cyan.clone()), &[art]);
        d.swatches.push(Swatch { name: "White Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), global: true, spot: true });
        d.setup.discard_white_overprint = discard;
        for level in [Level::Three, Level::Two] {
            let (_, printed) = plate_of(&d, "Cyan", level);
            let paper = printed.over_white(x, y)[0] >= 254;
            if paper != knocks_out {
                failed.push(format!("{name} at level {level:?}: knocked out {paper}, expected {knocks_out}"));
            }
            if text(&separation(&d, "Cyan", level).1).contains("true op") {
                failed.push(format!("{name} at level {level:?}: overprints on the plate"));
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn an_overprinting_gradient_with_a_hard_stop_at_an_end_keeps_the_ink_below_on_a_postscript_plate() {
    // Two stops at an end, one with cyan and one without: a linear or radial gradient pads with the
    // end stop at both levels. So do the bands of a diamond at Level 2, but its shadings at Level 3
    // pad with the stretch next to it, so each level is checked against its own plate of the
    // gradient alone.
    let (inked, none) = (Color::cmyk(0.6, 0.3, 0.0, 0.0), Color::cmyk(0.0, 0.3, 0.0, 0.0));
    // Each with where it puts cyan, as a diamond at Level 3 and otherwise: halfway along its vector,
    // before its start and past its end.
    let ends = [
        ("none then cyan at 0", [(0.0, none), (0.0, inked), (1.0, inked)], [[true, true, true], [true, false, true]]),
        ("cyan then none at 1", [(0.0, inked), (1.0, inked), (1.0, none)], [[true, true, true], [true, true, false]]),
        ("cyan then none at 0", [(0.0, inked), (0.0, none), (1.0, none)], [[false, false, false], [false, true, false]]),
        ("none then cyan at 1", [(0.0, none), (1.0, none), (1.0, inked)], [[false, false, false], [false, false, true]]),
    ];
    let c = Point::new(100.0, 50.0);
    let around = GradientGeom { start: c, end: c + Vec2::new(50.0, -10.0), aspect: 0.7, focal: None };
    let across = GradientGeom { start: Point::new(40.0, 40.0), end: Point::new(160.0, 60.0), aspect: 1.0, focal: None };
    let pad = GradientSpread::Pad;
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    // The points probed: halfway along the vector, before its start (a linear gradient only) and
    // past its end, all inside the art.
    let at = |g: GradientGeom, t: f64| g.start + (g.end - g.start) * t;
    let shapes = [
        (GradientKind::Linear, across, "linear", [Some(at(across, 0.5)), Some(at(across, -0.125)), Some(at(across, 1.125))]),
        (GradientKind::Radial, around, "radial", [Some(at(around, 0.5)), None, Some(at(around, 1.2))]),
        (GradientKind::Diamond, around, "diamond", [Some(at(around, 0.5)), None, Some(at(around, 1.2))]),
    ];
    let mut cases = vec![];
    let mut wrong = vec![];
    for (name, stops, [stretch, end_stop]) in &ends {
        for (kind, geom, shape, probes) in shapes {
            let smooth = if kind == GradientKind::Diamond { stretch } else { end_stop };
            let fill = gradient(kind, stops, geom, pad);
            let art = overprinting(fill, Paint::None);
            // The gradient's own cyan prints at the probes where it puts some down, alone and over
            // the cyan below; elsewhere the plate is paper alone and the cyan below prints.
            for (level, inks) in [(Level::Three, smooth), (Level::Two, end_stop)] {
                let (_, alone) = plate_of(&over(None, std::slice::from_ref(&art)), "Cyan", level);
                let (_, printed) = plate_of(&over(Some(cyan.clone()), std::slice::from_ref(&art)), "Cyan", level);
                for (p, ink) in probes.iter().zip(inks).filter_map(|(p, ink)| p.map(|p| (p, *ink))) {
                    let (a, b) = (alone.over_white(p.x as u32, p.y as u32)[0], printed.over_white(p.x as u32, p.y as u32)[0]);
                    let ok = if ink { (60..=150).contains(&a) && (60..=150).contains(&b) } else { a >= 250 && b <= 10 };
                    if !ok {
                        wrong.push(format!("{shape}, {name} at level {level:?} at {p:?}: {a} alone, {b} over the cyan, cyan expected: {ink}"));
                    }
                }
            }
            cases.push((format!("{shape}, {name}"), art, cyan.clone(), "Cyan"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let cases: Vec<_> = cases.iter().map(|(name, art, under, ink)| (name.as_str(), art.clone(), under.clone(), *ink)).collect();
    assert_keeps_the_ink_below_of(&cases, true);
}

#[test]
fn an_overprinting_diamond_gradient_without_a_frame_keeps_the_ink_below_on_a_postscript_plate() {
    // A vector of no length: the diamond is its color at 1 everywhere. With two stops at 1, that is
    // the first of them, which ends the stretch before it, not the last stop.
    let (inked, none) = (Color::cmyk(0.6, 0.3, 0.0, 0.0), Color::cmyk(0.0, 0.3, 0.0, 0.0));
    let c = Point::new(100.0, 50.0);
    let flat = GradientGeom { start: c, end: c, aspect: 0.7, focal: None };
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let cases = [
        ("none last", [(0.0, inked), (1.0, inked), (1.0, none)]),
        ("cyan last", [(0.0, none), (1.0, none), (1.0, inked)]),
        ("none throughout", [(0.0, none), (0.5, none), (1.0, none)]),
        ("cyan throughout", [(0.0, inked), (0.5, inked), (1.0, inked)]),
    ];
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, stops)| {
            (*name, overprinting(gradient(GradientKind::Diamond, stops, flat, GradientSpread::Pad), Paint::None), cyan.clone(), "Cyan")
        })
        .collect();
    assert_keeps_the_ink_below(&cases);
}

#[test]
fn an_overprinting_gradient_with_stops_written_between_its_stops_keeps_the_ink_below_on_a_postscript_plate() {
    // None of the cyan from 0.3 to 0.6: the stops written between those two stops (along a
    // Perceptual or hue mix, or at a Classic gradient's off-centre midpoint) are paper white too.
    let (inked, none) = (Color::cmyk(0.6, 0.3, 0.0, 0.0), Color::cmyk(0.0, 0.3, 0.0, 0.0));
    let stops = [(0.0, inked), (0.3, none), (0.6, none), (1.0, inked)];
    let c = Point::new(100.0, 50.0);
    let around = GradientGeom { start: c, end: c + Vec2::new(70.0, -20.0), aspect: 0.7, focal: None };
    let across = GradientGeom { start: Point::new(30.0, 40.0), end: Point::new(170.0, 60.0), aspect: 1.0, focal: None };
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let shapes = [(GradientKind::Linear, across, "linear"), (GradientKind::Radial, around, "radial"), (GradientKind::Diamond, around, "diamond")];
    let mut cases = vec![];
    for method in [GradientMethod::Classic, GradientMethod::Perceptual, GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise] {
        for (kind, geom, shape) in shapes {
            let mut fill = gradient(kind, &stops, geom, GradientSpread::Pad);
            if let Paint::Gradient(g) = &mut fill {
                g.gradient.method = method;
                g.gradient.stops[1].midpoint = 0.3;
            }
            cases.push((format!("{shape}, {}", method.label()), overprinting(fill, Paint::None), cyan.clone(), "Cyan"));
        }
    }
    let cases: Vec<_> = cases.iter().map(|(name, art, under, ink)| (name.as_str(), art.clone(), under.clone(), *ink)).collect();
    assert_keeps_the_ink_below(&cases);
}

/// [`keeps_the_ink_below`] for each of `cases` (a name, the art, the paint under it and the ink
/// of the plate) at Level 3 and Level 2, with every case that fails named.
fn assert_keeps_the_ink_below(cases: &[(&str, Node, Paint, &str)]) {
    assert_keeps_the_ink_below_of(cases, false);
}

/// [`assert_keeps_the_ink_below`], checked against the PostScript plate of each case's art alone
/// with `postscript`.
fn assert_keeps_the_ink_below_of(cases: &[(&str, Node, Paint, &str)], postscript: bool) {
    let mut failed = vec![];
    for (name, art, under, ink) in cases {
        for level in [Level::Three, Level::Two] {
            let (paper, knocked_out, wrong) = keeps_the_ink_below(std::slice::from_ref(art), under, ink, level, postscript);
            if knocked_out + wrong >= 100 {
                failed.push(format!("{name} at level {level:?}: {knocked_out} of {paper} knocked out, {wrong} of the others differ"));
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn overprinting_gradient_strokes_type_freeforms_and_spot_inks_keep_the_ink_below_on_postscript_plates() {
    let (inked, none) = (Color::cmyk(0.6, 0.3, 0.0, 0.0), Color::cmyk(0.0, 0.3, 0.0, 0.0));
    let stops = [(0.0, inked), (0.3, none), (0.6, none), (1.0, inked)];
    let across = GradientGeom { start: Point::new(30.0, 40.0), end: Point::new(170.0, 60.0), aspect: 1.0, focal: None };
    let linear = gradient(GradientKind::Linear, &stops, across, GradientSpread::Pad);
    let stroked = |mode: StrokeGradientMode| {
        let mut n = overprinting(Paint::None, linear.clone());
        if let Some(st) = n.appearance.stroke_mut() {
            st.gradient_mode = mode;
        }
        n
    };
    // Type: a gradient placed on the characters' bounds.
    let on_type = GradientPaint::new(Gradient::new(GradientKind::Linear, stops.iter().map(|(o, c)| GradientStop::new(*o, *c)).collect()));
    let style = CharStyle { fill: Paint::Gradient(Box::new(on_type)), overprint_fill: true, size: 80.0, ..Default::default() };
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 85.0), "HIM", style))));
    // A freeform gradient with wide spreads of pure color around its points: none of the cyan
    // around the left one.
    let mut freeform = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![GradientStop::new(0.0, none), GradientStop::new(1.0, inked)]));
    let pure = |at: Point, c: Color| FreeformPoint { spread: 0.9, ..FreeformPoint::new(at, c) };
    let points = vec![pure(Point::new(50.0, 50.0), none), pure(Point::new(150.0, 50.0), inked)];
    freeform.freeform = Some(Freeform { points, ..Default::default() });
    // A spot ink's own plate: its tints in the outer stops, none of it from 0.3 to 0.6.
    let tint = |t: f32| GradientStop { swatch: Some("Ink".into()), tint: t, ..GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.0, t)) };
    let spot = [
        GradientStop { offset: 0.0, ..tint(0.8) },
        GradientStop::new(0.3, none),
        GradientStop::new(0.6, none),
        GradientStop { offset: 1.0, ..tint(0.5) },
    ];
    let mut on_spot = GradientPaint::new(Gradient::new(GradientKind::Linear, spot.to_vec()));
    on_spot.geom = Some(across);
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let full = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some("Ink".into()), tint: 1.0 };
    let cases = [
        ("stroke within", stroked(StrokeGradientMode::Within), cyan.clone(), "Cyan"),
        ("stroke along", stroked(StrokeGradientMode::Along), cyan.clone(), "Cyan"),
        ("stroke across", stroked(StrokeGradientMode::Across), cyan.clone(), "Cyan"),
        ("type", text, cyan.clone(), "Cyan"),
        ("freeform", overprinting(Paint::Gradient(Box::new(freeform)), Paint::None), cyan, "Cyan"),
        ("spot", overprinting(Paint::Gradient(Box::new(on_spot)), Paint::None), full, "Ink"),
    ];
    assert_keeps_the_ink_below(&cases);
}

#[test]
fn an_overprinting_freeform_gradient_leaves_out_the_cells_its_samples_write_without_ink_on_a_postscript_plate() {
    // 0.1% cyan around the left point: not paper white, but the plate's 8-bit samples write it as
    // none of the ink, so the cyan below prints there.
    let (faint, inked) = (Color::cmyk(0.001, 0.3, 0.0, 0.0), Color::cmyk(0.6, 0.3, 0.0, 0.0));
    let mut freeform = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![GradientStop::new(0.0, faint), GradientStop::new(1.0, inked)]));
    let pure = |at: Point, c: Color| FreeformPoint { spread: 0.9, ..FreeformPoint::new(at, c) };
    freeform.freeform =
        Some(Freeform { points: vec![pure(Point::new(50.0, 50.0), faint), pure(Point::new(150.0, 50.0), inked)], ..Default::default() });
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    assert_keeps_the_ink_below(&[("faint", overprinting(Paint::Gradient(Box::new(freeform)), Paint::None), cyan, "Cyan")]);
}

/// A 200 × 100 pt document with `words` at 24 pt in black, in family `family`.
fn typed(words: &str, family: &str) -> Document {
    let mut d = Document::new(200.0, 100.0);
    let layer = d.layers[0].id;
    let style = CharStyle { font_family: family.into(), size: 24.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), words, style))));
    d.insert(Some(layer), 0, n).unwrap();
    d
}

/// The regular face of `family`.
fn face_of(family: &str) -> std::sync::Arc<vectorcraft_text::FontFace> {
    vectorcraft_text::FontDb::global().face(family, "Regular").unwrap()
}

/// The bundled fallback face as another family `family` (13 characters, like the bundled name),
/// whose license flags (OS/2 `fsType`) are `fs`.
fn licensed(family: &str, fs: u16) -> String {
    let fallback = vectorcraft_text::FALLBACK_FAMILY;
    let mut bytes = face_of(fallback).file_data().to_vec();
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(utf16(fallback), utf16(family)), (fallback.as_bytes().to_vec(), family.as_bytes().to_vec())] {
        assert_eq!(from.len(), to.len());
        let mut at = 0;
        while let Some(i) = bytes[at..].windows(from.len()).position(|w| w == from) {
            bytes[at + i..at + i + from.len()].copy_from_slice(&to);
            at += i + from.len();
        }
    }
    let tables = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let os2 = (0..tables).map(|i| 12 + 16 * i).find(|r| &bytes[*r..*r + 4] == b"OS/2").unwrap();
    let off = u32::from_be_bytes(bytes[os2 + 8..os2 + 12].try_into().unwrap()) as usize;
    bytes[off + 8..off + 10].copy_from_slice(&fs.to_be_bytes());
    vectorcraft_text::FontDb::global().add_font(bytes);
    assert!(vectorcraft_text::FontDb::global().has_family(family));
    family.into()
}

/// The job's setup and each page's program.
fn sections(ps: &str) -> (&str, Vec<&str>) {
    let setup = ps.split_once("%%BeginSetup\n").and_then(|(_, rest)| rest.split_once("%%EndSetup")).map_or("", |(setup, _)| setup);
    (setup, ps.split("%%Page: ").skip(1).collect())
}

/// How many glyph procedures the Type 3 fonts in `ps` define.
fn procs(ps: &str) -> usize {
    ps.lines().filter(|l| l.starts_with("/g") && l.ends_with("setcachedevice")).count()
}

fn fonts_job(fonts: PrintFonts) -> PrintJob {
    PrintJob { fonts, ..PrintJob::default() }
}

#[test]
fn type_prints_as_outlines_unless_the_job_sends_fonts() {
    assert_eq!(PrintJob::default().fonts, PrintFonts::Outlines);
    let d = typed("AAB", vectorcraft_text::FALLBACK_FAMILY);
    let ps = text(&print(&[page(&d, None)], &[0], &PrintJob::default()).unwrap());
    assert!(!ps.contains("FontType") && !ps.contains("> show") && !ps.contains("Resources:"), "{ps}");
}

#[test]
fn subset_downloads_used_glyphs_once_per_page() {
    let d = typed("AAB", vectorcraft_text::FALLBACK_FAMILY);
    let sheets = [page(&d, None), PrintPage { ink: Some(("Black", 60.0, 45.0)), ..page(&d, None) }];
    for level in [Level::Two, Level::Three] {
        let out = print(&sheets, &[0, 1, 0], &PrintJob { level, ..fonts_job(PrintFonts::Subset) }).unwrap();
        let ps = text(&out);
        assert!(ps.contains("%%DocumentSuppliedResources: font VCft0.0\n"), "{ps}");
        let (setup, pages) = sections(&ps);
        assert!(!setup.contains("FontType"), "{setup}");
        assert_eq!(pages.len(), 3);
        for p in pages {
            // Each printed page, copies and plates included, defines the font with A and B alone.
            let (page_setup, body) = p.split_once("%%EndPageSetup").unwrap();
            assert_eq!(page_setup.matches("/FontType 3 def").count(), 1, "{page_setup}");
            assert_eq!(procs(page_setup), 2, "{page_setup}");
            assert_eq!(body.matches("> show").count(), 3, "{body}");
            assert!(body.contains("/VCft0.0 findfont"), "{body}");
            assert_eq!(procs(body), 0);
        }
        assert!(out.warnings.is_empty() && out.setting_notes.is_empty(), "{:?} {:?}", out.warnings, out.setting_notes);
    }
    // Read back, the type the font shows draws where its outlines do.
    let area = Rect::new(36.0, 36.0, 236.0, 136.0);
    let drawn = |fonts| {
        let out = print(&sheets[..1], &[0], &fonts_job(fonts)).unwrap();
        render_region(&crate::import(&out.bytes).unwrap().document, area, 2.0)
    };
    let (outlined, shown) = (drawn(PrintFonts::Outlines), drawn(PrintFonts::Subset));
    assert!(outlined.ink() > 200, "{}", outlined.ink());
    let (a, b) = (outlined.ink() as f64, shown.ink() as f64);
    assert!((a - b).abs() < a * 0.05, "outlines {a} px, fonts {b} px");
    vectorcraft_testkit::raster::assert_similar(&outlined, &shown, 24.0, 0.002);
}

#[test]
fn complete_downloads_whole_font_once_before_pages() {
    let d = typed("AAB", vectorcraft_text::FALLBACK_FAMILY);
    let glyphs = face_of(vectorcraft_text::FALLBACK_FAMILY).glyph_count() as usize;
    assert!(glyphs > 256, "{glyphs}");
    let out = print(&[page(&d, None)], &[0, 0], &fonts_job(PrintFonts::Complete)).unwrap();
    let ps = text(&out);
    let (setup, pages) = sections(&ps);
    // Every glyph of the face, in fonts of 256 glyphs, before the first page.
    assert_eq!(procs(setup), glyphs);
    assert_eq!(setup.matches("/FontType 3 def").count(), glyphs.div_ceil(256));
    let header = ps.split_once("%%EndComments").unwrap().0;
    let supplied = header.lines().filter(|l| l.starts_with("%%DocumentSuppliedResources: font ") || l.starts_with("%%+ font VCft")).count();
    assert_eq!(supplied, glyphs.div_ceil(256), "{header}");
    assert_eq!(pages.len(), 2);
    for p in pages {
        assert!(!p.contains("FontType") && procs(p) == 0, "{p}");
        assert_eq!(p.matches("> show").count(), 3);
    }
    assert!(out.warnings.is_empty() && out.setting_notes.is_empty(), "{:?} {:?}", out.warnings, out.setting_notes);
    // A sheet the order doesn't print sends no font, in any mode.
    let plain = doc();
    for fonts in [PrintFonts::Complete, PrintFonts::Subset, PrintFonts::Resident] {
        let out = print(&[page(&plain, None), page(&d, None)], &[0], &fonts_job(fonts)).unwrap();
        let ps = text(&out);
        assert!(!ps.contains("FontType") && !ps.contains("Resources:") && !ps.contains("findfont"), "{fonts:?}: {ps}");
        assert!(out.setting_notes.is_empty(), "{fonts:?}: {:?}", out.setting_notes);
    }
}

#[test]
fn none_references_font_without_downloading_it() {
    let face = face_of(vectorcraft_text::FALLBACK_FAMILY);
    let name = face.postscript_name();
    let d = typed("AAB", vectorcraft_text::FALLBACK_FAMILY);
    let out = print(&[page(&d, None)], &[0, 0], &fonts_job(PrintFonts::Resident)).unwrap();
    let ps = text(&out);
    assert!(!ps.contains("FontType") && !ps.contains("setcachedevice") && !ps.contains("%%BeginResource"), "{ps}");
    assert!(ps.contains(&format!("%%DocumentNeededResources: font {name}\n")), "{ps}");
    let (_, pages) = sections(&ps);
    assert_eq!(pages.len(), 2);
    for p in pages {
        let (page_setup, body) = p.split_once("%%EndPageSetup").unwrap();
        assert!(page_setup.contains(&format!("%%IncludeResource: font {name}\n")), "{page_setup}");
        // The printer's font, re-encoded with the names of the glyphs the page shows.
        assert!(page_setup.contains(&format!("/{name} findfont dup length dict begin")), "{page_setup}");
        assert!(page_setup.contains(" /A put\n") && page_setup.contains(" /B put\n"), "{page_setup}");
        assert_eq!(body.matches("> show").count(), 3, "{body}");
    }
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.setting_notes.len(), 1, "{:?}", out.setting_notes);
    assert!(out.setting_notes[0].contains(&name), "{:?}", out.setting_notes);
}

#[test]
fn forbidden_font_stays_art_with_a_note() {
    let locked = licensed("Locked Sans 3", 0x0002);
    let whole = licensed("Entire Sans 3", 0x0100);
    let fonts_of = |family: &str, fonts| {
        let d = typed("AB", family);
        let out = print(&[page(&d, None)], &[0], &fonts_job(fonts)).unwrap();
        (text(&out), out.warnings)
    };
    for fonts in [PrintFonts::Subset, PrintFonts::Complete] {
        let (ps, warnings) = fonts_of(&locked, fonts);
        assert!(!ps.contains("FontType") && !ps.contains("> show"), "{ps}");
        assert!(warnings.iter().any(|w| w.contains(&locked) && w.contains("doesn't allow")), "{warnings:?}");
    }
    // A font that may only be sent whole prints as outlines in a subset job and is sent complete.
    let (ps, warnings) = fonts_of(&whole, PrintFonts::Subset);
    assert!(!ps.contains("FontType") && !ps.contains("> show"), "{ps}");
    assert!(warnings.iter().any(|w| w.contains(&whole) && w.contains("whole")), "{warnings:?}");
    let (ps, warnings) = fonts_of(&whole, PrintFonts::Complete);
    assert!(sections(&ps).0.contains("/FontType 3 def") && ps.contains("> show"), "{ps}");
    assert!(warnings.is_empty(), "{warnings:?}");
    // None sends no font program, so the license doesn't keep it from naming the font.
    let (ps, warnings) = fonts_of(&locked, PrintFonts::Resident);
    assert!(ps.contains("> show") && !ps.contains("FontType"), "{ps}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A font kept with the document has only the glyphs its file shows: a complete job sends it when it
/// may be embedded as a subset, and prints its type as outlines when it may be embedded whole only.
#[test]
fn a_kept_font_that_may_only_be_sent_whole_prints_as_outlines() {
    use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts};
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let family = "Printed Kept Blocks";
    for (fs_type, sent) in [(0x0008, true), (0x0108, false)] {
        let info = FileFontInfo { family: family.into(), style: "Regular".into(), fs_type: Some(fs_type), ..Default::default() };
        let outline = shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 700.0)).to_bezpath();
        let font = build_file_font(&info, &[FileGlyph { ch: 'A', outline, advance: 500.0 }]).unwrap();
        let mut d = Document::new(200.0, 100.0);
        d.images.insert("kept".into(), ImageBlob::new(FILE_FONT_MIME, font));
        let style = CharStyle { font_family: family.into(), size: 24.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(20.0, 60.0), "A", style);
        t.file_fonts = Some(Box::new(FileFonts::new(vec![FileFont { family: family.into(), style: "Regular".into(), key: "kept".into() }], "A")));
        let (id, layer) = (d.alloc_id(), d.layers[0].id);
        d.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        assert_eq!(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut d), Vec::<String>::new());

        let out = print(&[page(&d, None)], &[0], &fonts_job(PrintFonts::Complete)).unwrap();
        let ps = text(&out);
        assert_eq!(ps.contains("> show"), sent, "{fs_type:#06x}: {ps}");
        let warned = out.warnings.iter().any(|w| w.contains(family) && w.contains("doesn't allow"));
        assert_eq!(warned, !sent, "{fs_type:#06x}: {:?}", out.warnings);
        // Either way the page shows the block, about 10 × 17 pt.
        let back = crate::import(&out.bytes).unwrap().document;
        let ink = render_region(&back, Rect::new(36.0, 36.0, 236.0, 136.0), 2.0).ink();
        assert!(ink > 200, "{fs_type:#06x}: {ink}");
    }
}

#[test]
fn complete_large_font_fails_before_partial_output() {
    let face = face_of(vectorcraft_text::FALLBACK_FAMILY);
    let gid = face.glyph_for('A');
    let elements = vectorcraft_text::FontDb::global().outline(&face, gid).elements().len();
    let mut job = fonts::FontJob::new(PrintFonts::Complete);
    let (i, _) = job.glyph(face.id(), gid, elements).unwrap();
    let used = job.every_glyph(&fonts::UsedGlyphs::from([(i, std::collections::BTreeSet::from([gid]))]));
    job.max = 64 << 10;
    let mut s = String::from("before\n");
    let e = job.define(&used, &mut s).unwrap_err();
    assert!(e.contains("64 KB") && e.contains("Subset"), "{e}");
    assert_eq!(s, "before\n");
    // With room, every glyph is defined.
    job.max = fonts::MAX_FONTS;
    job.define(&used, &mut s).unwrap();
    assert_eq!(procs(&s), face.glyph_count() as usize);
}

#[test]
fn type_left_out_for_the_page_limit_sends_none_of_its_glyphs() {
    let family = vectorcraft_text::FALLBACK_FAMILY;
    let face = face_of(family);
    let kept = typed("A", family);
    let mut both = kept.clone();
    let layer = both.layers[0].id;
    let style = CharStyle { font_family: family.into(), size: 24.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let n = Node::new(both.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 90.0), "BCDEFGH", style))));
    both.insert(Some(layer), 1, n).unwrap();
    let o = EpsOptions { region: kept.artboards[0].rect, ..EpsOptions::default() };
    let walk = |d: &Document, max: usize| {
        let job = RefCell::new(fonts::FontJob::new(PrintFonts::Subset));
        crate::scene::Scene::new(d, &o).with_fonts(Some(&job)).with_max_body(max).run()
    };
    let alone = walk(&kept, usize::MAX);
    assert_eq!(alone.fonts.values().map(|g| g.len()).sum::<usize>(), 1, "{:?}", alone.fonts);
    // The second object passes the limit and is left out: only the glyph of the first is used.
    let page = walk(&both, alone.body.len() + 10);
    assert!(page.warnings.iter().any(|w| w.contains("too large")), "{:?}", page.warnings);
    assert_eq!(page.body, alone.body);
    assert_eq!(page.fonts, alone.fonts);
    assert!(page.fonts.values().all(|g| g.contains(&face.glyph_for('A'))), "{:?}", page.fonts);
}

#[test]
fn ruby_prints_as_outlines_where_the_canvas_draws_it() {
    let family = vectorcraft_text::FALLBACK_FAMILY;
    let mut d = Document::new(200.0, 100.0);
    let layer = d.layers[0].id;
    let style = CharStyle { font_family: family.into(), size: 24.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(20.0, 60.0), "AB", style);
    t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 2, "xy")];
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.insert(Some(layer), 0, n).unwrap();
    let area = Rect::new(36.0, 36.0, 236.0, 136.0);
    let drawn = |fonts| {
        let out = print(&[page(&d, None)], &[0], &fonts_job(fonts)).unwrap();
        (text(&out), render_region(&crate::import(&out.bytes).unwrap().document, area, 2.0))
    };
    let (_, outlined) = drawn(PrintFonts::Outlines);
    for fonts in [PrintFonts::Subset, PrintFonts::Complete] {
        let (ps, shown) = drawn(fonts);
        // The base text shows through the font; its reading is drawn as outlines, in place.
        assert_eq!(ps.matches("> show").count(), 2, "{fonts:?}: {ps}");
        if fonts == PrintFonts::Subset {
            assert_eq!(procs(&ps), 2, "{ps}");
        }
        vectorcraft_testkit::raster::assert_similar(&outlined, &shown, 24.0, 0.002);
    }
}

/// Type shown through the job's fonts prints its underline and strikethrough bars as paths, where
/// type printed as outlines has them.
#[test]
fn underline_and_strikethrough_print_with_the_jobs_fonts() {
    let style = CharStyle {
        font_family: vectorcraft_text::FALLBACK_FAMILY.into(),
        size: 24.0,
        fill: Paint::solid(Color::BLACK),
        underline: true,
        strikethrough: true,
        ..CharStyle::default()
    };
    // Wide spaces: the middle of a bar is clear of the letters.
    let t = TextObject::point(Point::new(20.0, 60.0), "I        I", style);
    let middles = crate::tests::bar_middles(&t);
    assert_eq!(middles.len(), 2, "an underline and a strikethrough");
    let mut d = Document::new(200.0, 100.0);
    let layer = d.layers[0].id;
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.insert(Some(layer), 0, n).unwrap();
    for fonts in [PrintFonts::Outlines, PrintFonts::Subset, PrintFonts::Complete] {
        let out = print(&[page(&d, None)], &[0], &fonts_job(fonts)).unwrap();
        assert_eq!(text(&out).contains("> show"), fonts != PrintFonts::Outlines, "{fonts:?}: the letters show through the font");
        // The artboard's corner is 36 pt into the sheet.
        let img = render_region(&crate::import(&out.bytes).unwrap().document, Rect::new(36.0, 36.0, 236.0, 136.0), 4.0);
        for p in &middles {
            let got = img.over_white((p.x * 4.0) as u32, (p.y * 4.0) as u32);
            let lightest = got.into_iter().max().unwrap();
            assert!(lightest < 64, "{fonts:?}: a bar's middle is black: {got:?}");
        }
    }
}

/// `d` as the print plan lays it out for In-RIP Separations with the output settings `output`,
/// written at `level` on a page of its artboard's size.
fn in_rip(d: &Document, output: serde_json::Value, level: Level) -> EpsOutput {
    let mut settings = serde_json::json!({"output": {"mode": "inRipSeparations"}});
    for (key, value) in output.as_object().unwrap() {
        settings["output"][key] = value.clone();
    }
    planned_postscript(d, serde_json::from_value(settings).unwrap(), level)
}

fn planned_postscript(d: &Document, settings: vectorcraft_pdf::PrintSettings, level: Level) -> EpsOutput {
    let plan = vectorcraft_pdf::plan(d, &vectorcraft_pdf::PrintOptions { settings, postscript: true, ..Default::default() }).unwrap();
    let ink =
        |i: &vectorcraft_pdf::PrintInk| DeviceInk { name: i.name.clone(), spot: i.spot, print: i.print, frequency: i.frequency, angle: i.angle };
    let sheet = PrintPage {
        size: (200.0, 100.0),
        place: Affine::IDENTITY,
        negative: plan.sheets[0].negative,
        ..page(&plan.doc, plan.sheets[0].marks.as_ref())
    };
    let job = PrintJob { level, device_inks: plan.device_inks.iter().map(ink).collect(), ..PrintJob::default() };
    print(&[sheet], &[0], &job).unwrap()
}

#[test]
fn a_printed_mesh_with_a_geometry_effect_warns_about_lost_registration_in_rip_only() {
    use crate::tests::{REGISTRATION_MESH_WARNING, mesh_doc};

    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let d = mesh_doc(&Paint::registration(), &cyan, true, true);
    let separated = in_rip(&d, serde_json::json!({}), Level::Three);
    let composite = planned_postscript(&d, Default::default(), Level::Three);
    for (out, expected) in [(separated, 1), (composite, 0)] {
        assert!(text(&out).contains("\nf\n"), "the mesh is drawn");
        assert_eq!(out.warnings.iter().filter(|w| w.contains(REGISTRATION_MESH_WARNING)).count(), expected, "{:?}", out.warnings);
    }
}

/// What `ps` writes between its only `true op` and the `false op` after it.
fn overprinted(ps: &str) -> &str {
    assert_eq!(ps.matches("true op\n").count(), 1, "{ps}");
    ps.split_once("true op\n").and_then(|(_, rest)| rest.split_once("false op\n")).unwrap().0
}

#[test]
fn brush_art_inherits_overprint_in_eps_and_composite_postscript() {
    let mut d = doc();
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    for (y, overprint) in [(40.0, false), (85.0, true)] {
        let line = shapes::line(Point::new(10.0, y), Point::new(130.0, y));
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), 1.0);
        let stroke = look.stroke_mut().unwrap();
        stroke.brush = Some("3 pt. Round".into());
        stroke.overprint = overprint;
        let n = Node::path(d.alloc_id(), line, look);
        d.insert(d.default_layer(), usize::MAX, n).unwrap();
    }
    let opts = EpsOptions { region: d.artboards[0].rect, ..Default::default() };
    let eps = crate::export(&d, &opts, None, None).unwrap();
    let composite = print(&[page(&d, None)], &[0], &PrintJob::default()).unwrap();
    for out in [eps, composite] {
        let ps = text(&out);
        let marked = overprinted(&ps);
        let row = *fill_heights(marked).first().expect("the brush fill of the marked stroke overprints");
        // The strokes are 45 pt apart, and the corners of the red rectangle 25 and 65 pt from the marked one.
        let plain = |y: &f64| ((y - row).abs() - 45.0).abs() < 5.0;
        let marked_plain = fill_heights(marked).iter().filter(|y| plain(y)).count();
        let others = fill_heights(&ps.replacen(marked, "", 1)).iter().filter(|y| plain(y)).count();
        assert_eq!((marked_plain, others > 0), (0, true), "the brush fill of the other stroke is outside the marks: {ps}");
    }
}

/// Where each path that `ps` fills last starts, up the page.
fn fill_heights(ps: &str) -> Vec<f64> {
    let filled = ps.rsplit_once("\nf\n").map_or("", |(filled, _)| filled);
    let start = |path: &str| path.lines().rev().find_map(|l| l.strip_suffix(" m")?.split_whitespace().last()?.parse().ok());
    filled.split("\nf\n").filter_map(start).collect()
}

/// Fill `fill` set to overprint, over a page of 100% cyan.
fn over_cyan(fill: Paint) -> Document {
    let mut art = overprinting(fill, Paint::None);
    art.appearance.items.retain(|it| !matches!(it.paint(), Paint::None));
    over(Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), &[art])
}

#[test]
fn an_in_rip_page_asks_the_device_for_its_plates_and_screens() {
    let d = over(Some(Paint::solid(Color::cmyk(0.5, 0.0, 0.0, 0.0))), &[]);
    let output = serde_json::json!({"inks": [{"name": "Magenta", "print": false}, {"name": "Ink", "frequency": 120.0, "angle": 30.0}]});
    let out = in_rip(&d, output.clone(), Level::Three);
    let ps = text(&out);
    let request = "/PageSize [200 100]\n/Separations true /ProcessColorModel /DeviceCMYK\n/SeparationColorNames [(Ink) cvn]\n\
                   /SeparationOrder [/Cyan\n/Yellow\n/Black\n(Ink) cvn]\n >> setpagedevice";
    assert!(ps.contains(request), "{ps}");
    assert!(ps.contains(&format!("<< /HalftoneType 5\n/Cyan << /HalftoneType 1 /Frequency 60 /Angle 15 /SpotFunction {SPOT_FUNCTION} >>\n")), "{ps}");
    let spot = format!("(Ink) cvn << /HalftoneType 1 /Frequency 120 /Angle 30 /SpotFunction {SPOT_FUNCTION} /TransferFunction {{}} >>\n");
    let default = format!("/Default << /HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction {SPOT_FUNCTION} /TransferFunction {{}} >>\n");
    assert!(ps.contains(&spot) && ps.contains(&format!("{default}>> sethalftone\n")), "{ps}");
    assert!(!ps.contains("%%PlateColor") && !ps.contains("setscreen"), "one composite page: {ps}");
    let written = ["\n%%Page: ", "\nshowpage\n", "\n0.5 0 0 0 k\n"].map(|part| ps.matches(part).count());
    assert_eq!(written, [1, 1, 1], "one page paints the art once: {ps}");
    assert!(out.setting_notes.is_empty(), "{:?}", out.setting_notes);
    // A Level 2 device can lack the list of the plates to make.
    let notes = in_rip(&d, output, Level::Two).setting_notes;
    assert!(notes.iter().any(|n| n.contains("might separate the inks set not to print")), "{notes:?}");
    assert!(in_rip(&d, serde_json::json!({}), Level::Two).setting_notes.is_empty(), "every ink prints");
    // A composite job asks for nothing.
    let plain = text(&print(&[page(&d, None)], &[0], &PrintJob::default()).unwrap());
    assert!(!plain.contains("/Separations") && !plain.contains("sethalftone"), "{plain}");
}

#[test]
fn a_spot_ink_named_all_has_a_name_of_its_own_in_an_in_rip_request() {
    let mut d = Document::new(200.0, 100.0);
    d.swatches.push(Swatch { name: "All".into(), paint: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), global: true, spot: true });
    let ps = text(&in_rip(&d, serde_json::json!({}), Level::Three));
    assert!(ps.contains("/SeparationColorNames [(All Spot) cvn]") && ps.contains("\n(All Spot) cvn << /HalftoneType 1"), "{ps}");
}

/// The screen of an ink whose name takes 200 characters goes on in a second line.
#[test]
fn an_in_rip_page_with_a_long_ink_name_is_in_lines_of_255_characters() {
    let name = "é".repeat(25);
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let mut d = over(Some(Paint::Solid { color: black, swatch: Some(name.clone()), tint: 1.0 }), &[]);
    d.swatches.clear();
    d.swatches.push(Swatch { name, paint: Paint::solid(black), global: true, spot: true });
    let ps = text(&in_rip(&d, serde_json::json!({}), Level::Three));
    let long: Vec<&str> = ps.lines().filter(|l| l.len() > 255).collect();
    assert_eq!(long, Vec::<&str>::new());
    let escaped = r"\303\251".repeat(25);
    let one_line = ps.replace('\n', " ");
    for part in ["<< /HalftoneType 1 /Frequency ", "/DeviceCMYK {"] {
        assert!(one_line.contains(&format!("({escaped}) cvn {part}")), "{part}: {ps}");
    }
}

/// Spot inks whose names share their first 127 bytes have the same shortened names in an in-RIP
/// page's request, halftone dictionary, art and header.
#[test]
fn spot_inks_with_long_names_have_one_shortened_name_each_on_an_in_rip_page() {
    let stem = "v".repeat(127);
    let paint = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let long = [format!("{stem}A"), format!("{stem}B")];
    let fill = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some(long[1].clone()), tint: 1.0 };
    let mut d = over(Some(fill), &[]);
    d.swatches.clear();
    d.swatches.extend(long.each_ref().map(|name| Swatch { name: name.clone(), paint: paint.clone(), global: true, spot: true }));
    let out = in_rip(&d, serde_json::json!({}), Level::Three);
    let ps = text(&out);
    let numbered = format!("{} 2", "v".repeat(115));
    let inks = format!("({stem}) cvn\n({numbered}) cvn]\n");
    assert!(ps.contains(&format!("/SeparationColorNames [{inks}")) && ps.contains(&format!("/Black\n{inks}")), "{ps}");
    for name in [&stem, &numbered] {
        assert!(ps.contains(&format!("\n({name}) cvn << /HalftoneType 1 ")), "{ps}");
    }
    assert!(ps.contains(&format!("[/Separation ({numbered}) cvn")), "the art is in the ink the request names: {ps}");
    assert!(ps.contains(&format!("%%DocumentCustomColors: ({numbered})\n")), "{ps}");
    let shortened: Vec<&String> = out.warnings.iter().filter(|w| w.contains("127 bytes")).collect();
    assert_eq!(shortened.len(), 2, "one warning an ink: {shortened:?}");
    assert!(shortened[0].contains(&format!("`{stem}`")) && shortened[1].contains(&format!("`{numbered}`")), "{shortened:?}");
}

/// A sheet's art and marks share one list of shortened ink names: an ink of both has one warning,
/// and the inks past the listed ones are counted together.
#[test]
fn the_art_and_marks_of_a_sheet_list_their_shortened_ink_names_together() {
    let paint = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let long: Vec<String> = (0..21).map(|i| format!("{i:02}{}", "v".repeat(126))).collect();
    let filled = |name: &String| {
        let fill = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some(name.clone()), tint: 1.0 };
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0))
    };
    let mut d = over(None, &[filled(&long[20])]);
    d.swatches.clear();
    d.swatches.extend(long.iter().map(|name| Swatch { name: name.clone(), paint: paint.clone(), global: true, spot: true }));
    let bars = Node::group(NodeId(9999), long.iter().map(|name| filled(name).into()).collect());
    let out = print(&[page(&d, Some(&bars))], &[0], &PrintJob::default()).unwrap();
    let shortened: Vec<&String> = out.warnings.iter().filter(|w| w.contains("127 bytes") || w.contains("more spot inks")).collect();
    assert_eq!(shortened.len(), 21, "20 inks and a count: {shortened:?}");
    let of = |name: &String| shortened.iter().filter(|w| w.contains(&format!("`{}`", &name[..127]))).count();
    assert_eq!(long.iter().map(of).collect::<Vec<_>>(), [vec![1; 19], vec![0, 1]].concat(), "the art's ink first, then the marks'");
    assert!(shortened[20].starts_with("1 more spot inks"), "{shortened:?}");
}

/// The warnings list 20 inks of a whole print job and count the others, not those of each page.
#[test]
fn shortened_inks_of_all_pages_are_counted_together() {
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let names: Vec<String> = (10..32).map(|i| format!("{i}{}", "v".repeat(126))).collect();
    let fill = |name: &String| {
        let ink = Paint::Solid { color: gold, swatch: Some(name.clone()), tint: 1.0 };
        Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)), Appearance::basic(ink, Paint::None, 0.0))
    };
    // Each page has the first 20 inks and one of the last two.
    let docs = [&names[20], &names[21]].map(|last| {
        let art: Vec<Node> = names[..20].iter().chain([last]).map(fill).collect();
        let mut d = over(None, &art);
        d.swatches.extend(names.iter().map(|n| Swatch { name: n.clone(), paint: Paint::solid(gold), global: true, spot: true }));
        d
    });
    let sheets = docs.each_ref().map(|d| page(d, None));
    let out = print(&sheets, &[0, 1], &PrintJob::default()).unwrap();
    assert_eq!(out.warnings.iter().filter(|w| w.contains("PostScript's 127 bytes")).count(), 20, "{:?}", out.warnings);
    let more: Vec<&String> = out.warnings.iter().filter(|w| w.contains("more spot inks")).collect();
    assert_eq!(more, ["2 more spot inks have names too long for PostScript, which are shortened"]);
}

/// A plate's comment names its ink as it is while that is a 7-bit line of up to 255 characters, and
/// as a string cut to such a line otherwise.
#[test]
fn a_plate_color_comment_is_a_7_bit_line_of_255_characters() {
    let e = r"\303\251";
    for (name, written) in [
        ("Gold (matte)".to_string(), "Gold (matte)".to_string()),
        ("Two\r\nlines".to_string(), r"(Two\015\012lines)".to_string()),
        ("v".repeat(241), "v".repeat(241)),
        ("v".repeat(242), format!("({})", "v".repeat(239))),
        ("(Gold)".to_string(), r"(\(Gold\))".to_string()),
        ("é".to_string(), format!("({e})")),
        ("é".repeat(100), format!("({})", e.repeat(29))),
    ] {
        let d = doc();
        let sheet = PrintPage { ink: Some((name.as_str(), 60.0, 45.0)), ..page(&d, None) };
        let ps = text(&print(&[sheet], &[0], &PrintJob::default()).unwrap());
        let line = ps.lines().find(|l| l.starts_with("%%PlateColor: ")).unwrap();
        assert_eq!(line, format!("%%PlateColor: {written}"));
        assert!(line.len() <= 255, "{line}");
    }
    // Inks whose names are shortened to the same string are told apart.
    let d = doc();
    let accents = "é".repeat(30);
    let names = [format!("{accents}A"), format!("{accents}B")];
    let sheets = names.each_ref().map(|name| PrintPage { ink: Some((name.as_str(), 60.0, 45.0)), ..page(&d, None) });
    let out = print(&sheets, &[0, 1], &PrintJob::default()).unwrap();
    let ps = text(&out);
    let lines: Vec<&str> = ps.lines().filter_map(|l| l.strip_prefix("%%PlateColor: ")).collect();
    assert_eq!(lines, [format!("({})", e.repeat(29)), format!("({} 2)", e.repeat(28))]);
    let comments = "PostScript's plate comments";
    let warning = |end: &str, short: &str| {
        format!("the spot ink name ending in `{end}` is longer than a line of {comments} holds and is shortened to `{short}`")
    };
    let end = "é".repeat(11);
    let expected = [warning(&format!("{end}A"), &"é".repeat(29)), warning(&format!("{end}B"), &format!("{} 2", "é".repeat(28)))];
    let plate_warnings: Vec<_> = out.warnings.iter().filter(|w| w.contains(comments)).cloned().collect();
    assert_eq!(plate_warnings, expected);
    assert_eq!(print(&sheets, &[0, 1, 0, 1], &PrintJob::default()).unwrap().warnings, out.warnings);
    // So is one shortened to the name of an ink that is written as it is.
    let names = ["v".repeat(242), "v".repeat(239)];
    let sheets = names.each_ref().map(|name| PrintPage { ink: Some((name.as_str(), 60.0, 45.0)), ..page(&d, None) });
    let out = print(&sheets, &[0, 1], &PrintJob::default()).unwrap();
    let ps = text(&out);
    let lines: Vec<&str> = ps.lines().filter_map(|l| l.strip_prefix("%%PlateColor: ")).collect();
    assert_eq!(lines, [format!("({} 2)", "v".repeat(227)), names[1].clone()]);
    let plate_warnings: Vec<_> = out.warnings.iter().filter(|w| w.contains(comments)).cloned().collect();
    assert_eq!(plate_warnings, [warning(&"v".repeat(24), &format!("{} 2", "v".repeat(227)))]);
    let out = print(&sheets, &[1], &PrintJob::default()).unwrap();
    assert!(out.warnings.iter().all(|w| !w.contains(comments)), "{:?}", out.warnings);
}

#[test]
fn spot_inks_named_like_halftone_keys_keep_their_screens_on_an_in_rip_page() {
    let paint = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let named = |name: &str| Swatch { name: name.into(), paint: paint.clone(), global: true, spot: true };
    let fill = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some("Default".into()), tint: 1.0 };
    let mut d = over(Some(fill), &[]);
    d.swatches.clear();
    d.swatches.extend(["Default", "HalftoneType", "HalftoneName", "HalftoneName Spot"].map(named));
    let output = serde_json::json!({"inks": [{"name": "Default", "frequency": 120.0, "angle": 30.0}]});
    let ps = text(&in_rip(&d, output, Level::Three));
    let names = "/SeparationColorNames [(Default Spot) cvn\n(HalftoneType Spot) cvn\n(HalftoneName Spot 2) cvn\n(HalftoneName Spot) cvn]";
    assert!(ps.contains(names), "{ps}");
    let screens = [("Default Spot", 120, 30), ("HalftoneType Spot", 60, 45), ("HalftoneName Spot 2", 60, 45)];
    for (name, frequency, angle) in screens {
        assert!(ps.contains(&format!("\n({name}) cvn << /HalftoneType 1 /Frequency {frequency} /Angle {angle} ")), "{name}: {ps}");
    }
    assert!(ps.contains("[/Separation (Default Spot) cvn"), "the art is in the ink the request names: {ps}");
    // A composite page has no halftone dictionary, so the ink keeps its name.
    let plain = text(&print(&[page(&d, None)], &[0], &PrintJob::default()).unwrap());
    assert!(plain.contains("[/Separation (Default) cvn"), "{plain}");
}

#[test]
fn a_canceled_in_rip_page_stops_between_the_plates_of_its_images() {
    use std::{cell::RefCell, rc::Rc};
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::separated::{InkPlate, Separated};
    use vectorcraft_doc::{ImageBlob, ImageObject};

    let mut d = over(None, &[]);
    for (key, amount) in [("first", 11), ("second", 97)] {
        let plate = |name: &str, cmyk| InkPlate { name: name.into(), cmyk, data: vec![amount, 192] };
        let plates = vec![plate("Cyan", [1.0, 0.0, 0.0, 0.0]), plate("Black", [0.0, 0.0, 0.0, 1.0])];
        d.images.insert(key.into(), ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap());
        let im = ImageObject {
            key: key.into(),
            width: 2,
            height: 1,
            xf: Affine::translate((10.0, 10.0)) * Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        d.insert(d.default_layer(), 0, n).unwrap();
    }
    let black = DeviceInk { name: "Black".into(), spot: false, print: true, frequency: 60.0, angle: 45.0 };
    let job = PrintJob { device_inks: vec![black], ..PrintJob::default() };
    let (token, steps) = (CancelToken::new(), Rc::new(RefCell::new(Vec::new())));
    let sink: ProgressSink = {
        let (token, steps) = (token.clone(), steps.clone());
        Rc::new(move |_, _, what| {
            steps.borrow_mut().push(what.to_string());
            token.cancel();
        })
    };
    let out = scope(&token, Some(sink), || print(&[page(&d, None)], &[0], &job));
    assert!(out.is_err(), "a canceled job writes no file");
    assert_eq!(*steps.borrow(), ["Reading image plates"], "no plate is read after the first");
}

#[test]
fn an_in_rip_negative_inverts_every_ink() {
    let ps = text(&in_rip(&over(None, &[]), serde_json::json!({"image": "negative"}), Level::Three));
    let paper = "{1 exch sub} settransfer [/Separation /All /DeviceCMYK {dup dup dup}] setcolorspace 0 setcolor\n0 0 200 100 rectfill\n";
    assert!(ps.contains(paper), "{ps}");
    // Cyan, Magenta, Yellow, Black, Ink and the default screen.
    assert_eq!(ps.matches("/TransferFunction {1 exch sub} >>").count(), 6, "{ps}");
    assert!(!ps.contains("settransfer 1 g"), "{ps}");
}

#[test]
fn an_in_rip_page_writes_process_colors_in_cmyk_and_keeps_spot_inks() {
    let fill = |x: f64, paint: Paint| {
        Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0))
    };
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 0.5), swatch: Some("Ink".into()), tint: 0.5 };
    let d = over(None, &[fill(10.0, Paint::solid(Color::Gray { k: 0.25 })), fill(40.0, spot)]);
    let ps = text(&in_rip(&d, serde_json::json!({}), Level::Three));
    assert!(ps.contains("\n0 0 0 0.25 k\n") && ps.contains("\nVCsp0 setcolorspace 0.5 setcolor\n"), "{ps}");
    // As process, the spot ink prints its tint of black and has no plate.
    let ps = text(&in_rip(&d, serde_json::json!({"spotsToProcess": true}), Level::Three));
    assert!(ps.contains("\n0 0 0 0.5 k\n") && !ps.contains("VCsp0"), "{ps}");
    assert!(ps.contains("/SeparationColorNames []"), "{ps}");
    // Marks in gray go to the Black plate too.
    let marks = fill(70.0, Paint::solid(Color::Gray { k: 0.75 }));
    let job = PrintJob {
        device_inks: vec![DeviceInk { name: "Black".into(), spot: false, print: true, frequency: 60.0, angle: 45.0 }],
        ..PrintJob::default()
    };
    let ps = text(&print(&[page(&over(None, &[]), Some(&marks))], &[0], &job).unwrap());
    assert!(ps.contains("\n0 0 0 0.75 k\n"), "{ps}");
}

#[test]
fn overprinting_process_art_on_an_in_rip_page_paints_only_its_inks() {
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for (level, space) in [(Level::Three, "/VCdn0 [/DeviceN [/Black ] /DeviceCMYK"), (Level::Two, "/VCdn0 [/Separation /Black /DeviceCMYK")] {
        let ps = text(&in_rip(&over_cyan(black.clone()), serde_json::json!({}), level));
        assert!(ps.contains(space), "{ps}");
        let art = overprinted(&ps);
        assert!(art.starts_with("VCdn0 setcolorspace 1 setcolor\n") && !art.contains(" k\n"), "{art}");
        assert!(ps.contains("\n1 0 0 0 k\n"), "art that knocks out stays in DeviceCMYK: {ps}");
    }
    // Two inks at Level 2: one drawing in each.
    let ps = text(&in_rip(&over_cyan(Paint::solid(Color::cmyk(0.0, 0.5, 0.25, 0.0))), serde_json::json!({}), Level::Two));
    let art = overprinted(&ps);
    assert!(art.contains("VCdn0 setcolorspace 0.5 setcolor\n") && art.contains("VCdn1 setcolorspace 0.25 setcolor\n"), "{art}");
    // White knocks out with Discard White Overprint, on by default. Without it, white puts no ink down.
    let mut white = over_cyan(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)));
    let ps = text(&in_rip(&white, serde_json::json!({}), Level::Three));
    assert!(ps.contains("\n0 0 0 0 k\n") && !ps.contains("true op"), "{ps}");
    white.setup.discard_white_overprint = false;
    let ps = text(&in_rip(&white, serde_json::json!({}), Level::Three));
    assert_eq!(overprinted(&ps), "", "{ps}");
    assert!(!ps.contains("\n0 0 0 0 k\n"), "{ps}");
    // Overprint Black marks black fills in the printed copy.
    let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), Appearance::basic(black, Paint::None, 0.0));
    let d = over(Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), &[art]);
    assert!(!text(&in_rip(&d, serde_json::json!({}), Level::Three)).contains("true op"));
    let ps = text(&in_rip(&d, serde_json::json!({"overprintBlack": true}), Level::Three));
    assert!(overprinted(&ps).starts_with("VCdn0 setcolorspace 1 setcolor\n"), "{ps}");
}

#[test]
fn an_overprinting_gradient_on_an_in_rip_page_paints_each_of_its_inks_alone() {
    let across = GradientGeom { start: Point::new(30.0, 50.0), end: Point::new(170.0, 50.0), aspect: 1.0, focal: None };
    let stops = [(0.0, Color::cmyk(0.6, 0.3, 0.0, 0.0)), (1.0, Color::cmyk(0.0, 0.3, 0.0, 0.0))];
    let ps = text(&in_rip(&over_cyan(gradient(GradientKind::Linear, &stops, across, GradientSpread::Pad)), serde_json::json!({}), Level::Three));
    let art = overprinted(&ps);
    assert_eq!(art.matches("shfill").count(), 2, "Cyan and Magenta: {art}");
    assert!(art.contains("VCdn0") && art.contains("VCdn1") && !art.contains("/DeviceCMYK"), "{art}");
    assert!(ps.contains("/VCdn0 [/Separation /Cyan ") && ps.contains("/VCdn1 [/Separation /Magenta "), "{ps}");
    // A gradient of white puts no ink down.
    let white = [(0.0, Color::cmyk(0.0, 0.0, 0.0, 0.0)), (1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))];
    let ps = text(&in_rip(&over_cyan(gradient(GradientKind::Linear, &white, across, GradientSpread::Pad)), serde_json::json!({}), Level::Three));
    assert!(!overprinted(&ps).contains("shfill"), "{ps}");
    // Cyan to a spot ink: in the process ink, then in the spot ink, not in the DeviceN space of both.
    let spot = GradientStop { swatch: Some("Ink".into()), ..GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 1.0)) };
    let mut mixed = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::cmyk(0.6, 0.0, 0.0, 0.0)), spot]));
    mixed.geom = Some(across);
    let ps = text(&in_rip(&over_cyan(Paint::Gradient(Box::new(mixed))), serde_json::json!({}), Level::Three));
    let art = overprinted(&ps);
    assert!(ps.contains("/VCdn0 [/DeviceN ") && ps.contains("/VCdn1 [/Separation /Cyan "), "{ps}");
    assert_eq!(art.matches("shfill").count(), 2, "{art}");
    assert!(art.contains("VCdn1") && art.contains("VCsp0") && !art.contains("VCdn0"), "{art}");
}

/// A contour gradient from magenta through white to black over cyan is an image in Magenta and one in
/// Black. Each leaves out the pixels without its ink: as clear pixels at Level 3, outside a clip at Level 2.
/// None is in DeviceCMYK, which would replace the cyan. The noise of a dithered one adds no other ink.
#[test]
fn an_overprinting_contour_gradient_on_an_in_rip_page_is_an_image_for_each_of_its_inks() {
    let stops = vec![
        GradientStop::new(0.0, Color::cmyk(0.0, 1.0, 0.0, 0.0)),
        GradientStop::new(0.5, Color::cmyk(0.0, 0.0, 0.0, 0.0)),
        GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 1.0)),
    ];
    let (masked, clipped) = ((Level::Three, "<< /ImageType 4 "), (Level::Two, "<< /ImageType 1 "));
    for ((level, image), dither) in [(masked, false), (clipped, false), (masked, true), (clipped, true)] {
        let gradient = Gradient { dither, ..Gradient::new(GradientKind::Contour, stops.clone()) };
        let d = over_cyan(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
        let ps = text(&in_rip(&d, serde_json::json!({}), level));
        assert!(ps.contains("/VCdn0 [/Separation /Magenta ") && ps.contains("/VCdn1 [/Separation /Black "), "{ps}");
        let art = overprinted(&ps);
        assert_eq!([art.matches("VCdn0 setcolorspace").count(), art.matches("VCdn1 setcolorspace").count()], [1, 1], "{art}");
        assert_eq!(art.matches("setcolorspace").count(), 2, "{art}");
        assert_eq!(art.matches(image).count(), 2, "{art}");
        assert_eq!(art.matches("/MaskColor [0 0]").count(), if level == Level::Three { 2 } else { 0 }, "{art}");
        if level == Level::Two {
            let (before, _) = art.split_once("VCdn0 setcolorspace").unwrap();
            assert!(before.contains(ps::clip_op(craft_geom::FillRule::NonZero)), "{art}");
        }
    }
}

/// A freeform gradient overprints in the inks it puts down, in a CMYK document and in an RGB one, whose
/// colors are converted. One that overprints on nothing but white puts no ink down.
#[test]
fn an_overprinting_freeform_gradient_on_an_in_rip_page_keeps_the_inks_below() {
    let freeform = |a: Color, b: Color| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        let points = vec![FreeformPoint::new(Point::new(40.0, 50.0), a), FreeformPoint::new(Point::new(160.0, 50.0), b)];
        g.freeform = Some(Freeform { points, ..Default::default() });
        over_cyan(Paint::Gradient(Box::new(g)))
    };
    let d = freeform(Color::cmyk(0.0, 1.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
    for level in [Level::Three, Level::Two] {
        let out = in_rip(&d, serde_json::json!({}), level);
        let ps = text(&out);
        assert!(ps.contains("/VCdn0 [/Separation /Magenta ") && ps.contains("/VCdn1 [/Separation /Yellow "), "{ps}");
        let art = overprinted(&ps);
        assert_eq!(art.matches("setcolorspace").count(), 2, "{art}");
        assert!(art.contains("VCdn0 setcolorspace") && art.contains("VCdn1 setcolorspace"), "{art}");
        assert!(!out.warnings.iter().any(|w| w.contains("knock out")), "{:?}", out.warnings);
    }
    let mut rgb = freeform(Color::rgb(1.0, 0.0, 0.0), Color::rgb(1.0, 1.0, 0.0));
    rgb.color_mode = vectorcraft_doc::ColorMode::Rgb;
    let ps = text(&in_rip(&rgb, serde_json::json!({}), Level::Three));
    let art = overprinted(&ps);
    assert!(art.contains("VCdn0 setcolorspace") && !art.contains("/DeviceCMYK setcolorspace"), "{art}");
    let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let ps = text(&in_rip(&freeform(white, white), serde_json::json!({}), Level::Three));
    assert!(!overprinted(&ps).contains("setcolorspace"), "{ps}");
}

/// An overprinting gradient never prints with only some of its inks. On an in-RIP page with room for the
/// image of its first ink and not for that of its second, a freeform gradient is left out, and a contour
/// gradient has coarser images of both.
#[test]
fn an_overprinting_image_gradient_without_room_for_all_its_inks_has_no_image_of_one_alone() {
    let (magenta, yellow) = (Color::cmyk(0.0, 1.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let points = vec![FreeformPoint::new(Point::new(40.0, 50.0), magenta), FreeformPoint::new(Point::new(160.0, 50.0), yellow)];
    let mut freeform = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    freeform.freeform = Some(Freeform { points, ..Default::default() });
    let stops = vec![GradientStop::new(0.0, magenta), GradientStop::new(1.0, yellow)];
    let mut contour = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
    contour.contour = Some(vectorcraft_color::ContourGradient { distance: 40.0, ..Default::default() });
    for (gradient, kept) in [(freeform, 0), (contour, 1)] {
        let mut d = over_cyan(Paint::Gradient(Box::new(gradient)));
        d.raster_effects_ppi = 288.0;
        for level in [Level::Three, Level::Two] {
            let o = EpsOptions { region: d.artboards[0].rect, level, ..EpsOptions::default() };
            let page = |max: usize| crate::scene::Scene::new(&d, &o).in_rip(true).with_max_body(max).run().body;
            let images = |body: &str| ["VCdn0 setcolorspace", "VCdn1 setcolorspace"].map(|space| body.matches(space).count());
            let whole = page(1 << 28);
            assert_eq!(images(&whole), [1, 1], "{level:?}");
            let second = whole.find("VCdn1 setcolorspace").unwrap();
            let limit = second + (whole.len() - second) / 2;
            let body = page(limit);
            assert_eq!(images(&body), [kept, kept], "{level:?}");
            assert!(body.len() <= limit, "{level:?}: {} of {limit} bytes", body.len());
        }
    }
}

/// The samples of the one image of `out`, a page written at Level 3, as CMYK pixels.
fn cmyk_pixels(out: &EpsOutput) -> Vec<[u8; 4]> {
    let ps = text(out);
    assert!(ps.contains("/DeviceCMYK setcolorspace"), "{ps}");
    let samples = ps::inflate(&crate::tests::image_data(&ps), 1 << 28).unwrap();
    let (pixels, rest) = samples.as_chunks::<4>();
    assert!(!pixels.is_empty() && rest.is_empty());
    pixels.to_vec()
}

#[test]
fn a_black_contour_gradient_on_an_in_rip_page_is_an_image_in_black_ink() {
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.0, 1.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))];
    let mut art = overprinting(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops)))), Paint::None);
    art.appearance.items.retain_mut(|it| {
        *it.overprint_mut() = false;
        !matches!(it.paint(), Paint::None)
    });
    let pixels = cmyk_pixels(&in_rip(&over(None, &[art]), serde_json::json!({}), Level::Three));
    // The samples of clear pixels are the key color of the mask.
    let drawn: Vec<_> = pixels.into_iter().filter(|p| *p != [255, 0, 255, 0]).collect();
    assert!(drawn.iter().any(|p| p[3] > 200) && drawn.iter().any(|p| p[3] < 55), "{} pixels", drawn.len());
    for p in &drawn {
        assert_eq!(p[..3], [0, 0, 0]);
    }
}

/// Every ink of the image of a contour gradient between two spot inks, black included, is that of
/// the two printed over each other; the inks mix evenly once both print in process colors.
#[test]
fn a_contour_gradient_between_two_spot_inks_on_an_in_rip_page_prints_them_over_each_other() {
    let (ochre, moss) = ([0.0, 0.2, 0.8, 0.8], [1.0, 0.0, 1.0, 1.0]);
    let color = |[c, m, y, k]: [f32; 4]| Color::cmyk(c, m, y, k);
    let stop = |offset, name: &str, ink| GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, color(ink)) };
    let paint = GradientPaint::new(Gradient::new(GradientKind::Contour, vec![stop(0.0, "Ochre", ochre), stop(1.0, "Moss", moss)]));
    let rect = shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0));
    let art = Node::path(NodeId(0), rect, Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0));
    let mut d = over(None, &[art]);
    d.raster_effects_ppi = 144.0;
    for (name, ink) in [("Ochre", ochre), ("Moss", moss)] {
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color(ink)), global: true, spot: true });
    }
    for (mode, to_process) in
        [(vectorcraft_doc::ColorMode::Cmyk, false), (vectorcraft_doc::ColorMode::Rgb, false), (vectorcraft_doc::ColorMode::Cmyk, true)]
    {
        d.color_mode = mode;
        let pixels = cmyk_pixels(&in_rip(&d, serde_json::json!({"spotsToProcess": to_process}), Level::Three));
        assert!(pixels.iter().any(|p| (100..=155).contains(&p[0])), "samples halfway between the inks");
        for p in pixels {
            // Only the second ink has cyan, all of it: its amount is the mix position.
            let v = f32::from(p[0]) / 255.0;
            let want = [0, 1, 2, 3].map(|i| {
                let (a, b) = (ochre[i] * (1.0 - v), moss[i] * v);
                let amount = if to_process { a + b } else { 1.0 - (1.0 - a) * (1.0 - b) };
                (amount * 255.0).round() as u8
            });
            assert!(p.iter().zip(&want).all(|(p, w)| p.abs_diff(*w) <= 4), "{mode:?}, to process {to_process}: {p:?}, not {want:?}");
        }
    }
}

/// Ink `name`'s plate of a placed DCS file of two pixels, with its CMYK equivalent.
fn dcs_plate(name: &str, cmyk: [f32; 4], data: [u8; 2]) -> InkPlate {
    InkPlate { name: name.into(), cmyk, data: data.to_vec() }
}

/// A page with the placed DCS file of `plates`, each two pixels, the spot swatch Ink, and a spot
/// swatch in 100% yellow of each of `spots`.
fn placed_dcs(plates: Vec<InkPlate>, spots: &[&str]) -> Document {
    let mut d = over(None, &[]);
    for name in spots {
        let paint = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
        d.swatches.push(Swatch { name: (*name).into(), paint, global: true, spot: true });
    }
    d.images.insert("dcs".into(), ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap());
    let im = ImageObject {
        key: "dcs".into(),
        width: 2,
        height: 1,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(10.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    d.insert(d.default_layer(), 0, n).unwrap();
    d
}

/// Whether `out` warns that the spot plates of a DCS file print in process colors.
fn warns_of_dcs_spots(out: &EpsOutput) -> bool {
    out.warnings.iter().any(|w| w.contains("spot plates of placed DCS files"))
}

/// The color space of the one image of `out`, a page written at Level 3, and its samples.
fn image_samples(out: &EpsOutput) -> (String, Vec<u8>) {
    let ps = text(out);
    let at = ps.find(" setcolorspace\n").unwrap();
    let name = ps[..at].rsplit(char::is_whitespace).next().unwrap();
    (name.to_string(), ps::inflate(&crate::tests::image_data(&ps), 1 << 28).unwrap())
}

/// The color of an image's plates on a device without its spot ink is the image's composite: the
/// inks print over one another. The stops of a gradient add up.
#[test]
fn the_process_colors_of_image_plates_print_over_one_another() {
    let plate = |name: &str| InkPlate { name: name.into(), cmyk: [0.0, 0.0, 0.0, 1.0], data: vec![128, 128] };
    // Without the line ends that keep a long definition within 255 characters a line.
    let composite = |d: &Document| text(&print(&[page(d, None)], &[0], &PrintJob::default()).unwrap()).replace('\n', " ");
    let ps = composite(&placed_dcs(vec![plate("Black"), plate("Ink")], &[]));
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black (Ink) cvn ] /DeviceCMYK {5 array astore"), "{ps}");
    assert!(ps.contains(" 1 4 index 3 get 1 mul 1 exch sub mul 4 index 4 get 1 mul 1 exch sub mul 1 exch sub 5 -1 roll pop}]"), "{ps}");

    let stop = |offset, color, swatch: Option<&str>| GradientStop { swatch: swatch.map(Into::into), ..GradientStop::new(offset, color) };
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let stops = vec![stop(0.0, Color::cmyk(0.0, 0.0, 0.0, 0.5), None), stop(1.0, black, Some("Ink"))];
    let ps = composite(&over(Some(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))), &[]));
    assert!(ps.contains(" 0 4 index 0 get 1 mul add 4 index 1 get 1 mul add 5 -1 roll pop}]"), "{ps}");
}

/// A composite page keeps the spot plates of an image that share a color space, and warns of spot
/// swatches that lose theirs. A plate without a swatch has none to lose.
#[test]
fn a_composite_page_warns_of_image_plates_in_process_colors() {
    let plate = |name: String| InkPlate { name, cmyk: [0.0, 0.0, 0.0, 1.0], data: vec![0, 255] };
    let written = |d: &Document, level| {
        let out = print(&[page(d, None)], &[0], &PrintJob { level, ..PrintJob::default() }).unwrap();
        // The names of a space go on over several lines when they are past 255 characters.
        let text = text(&out);
        let names = text.split_once("[/DeviceN [").and_then(|(_, rest)| rest.split_once(']')).map_or("", |(names, _)| names);
        let kept = names.split_whitespace().filter(|word| *word == "cvn").count();
        (kept, out.warnings.iter().any(|w| w.contains("spot plates of images print in process colors")))
    };
    for (count, blank, kept) in [(28, false, 28), (29, false, 0), (29, true, 28)] {
        let name = |i: usize| format!("Ink {i}");
        let mut plates: Vec<_> = (0..count).map(|i| plate(name(i))).collect();
        if blank {
            plates.last_mut().unwrap().data.fill(0);
        }
        let mut d = placed_dcs(plates, &[]);
        let ink = d.swatch("Ink").unwrap().clone();
        d.swatches.extend((0..count).map(|i| Swatch { name: name(i), ..ink.clone() }));
        assert_eq!(written(&d, Level::Three), (kept, kept == 0), "{count} spot plates, blank last plate: {blank}");
    }
    let mut d = placed_dcs(vec![plate("Ink".into())], &[]);
    assert_eq!(written(&d, Level::Three), (1, false));
    assert_eq!(written(&d, Level::Two), (0, true));
    d.color_mode = vectorcraft_doc::ColorMode::Rgb;
    assert_eq!(written(&d, Level::Three), (0, true), "RGB output");
    assert_eq!(written(&placed_dcs(vec![plate("Gold".into())], &[]), Level::Three), (0, false), "no spot swatch");
}

/// The preview of composite PostScript names the incomplete profile of an image with spot plates exactly
/// when the page reads the image through it, because the spot inks get no DeviceN space.
#[test]
fn composite_postscript_names_the_profile_of_image_plates_in_process_colors() {
    use vectorcraft_color::cms;

    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let icc = vectorcraft_testkit::icc::without_tables(&full, &[b"A2B1"]);
    let profile = cms::IccProfile::from_bytes(None, &icc).unwrap().name;
    let inks = |count: usize| (0..count).map(|i| format!("Spot {i}")).collect::<Vec<_>>();
    let registration = vec![vectorcraft_color::swatch::REGISTRATION.to_string()];
    for (names, blank, kept) in
        [(inks(28), false, true), (inks(29), false, false), (inks(29), true, true), (inks(1), true, false), (registration, false, false)]
    {
        let case = format!("{} spot plates from {}, blank last plate: {blank}", names.len(), names[0]);
        let mut plates: Vec<_> = names.iter().map(|name| dcs_plate(name, [0.0, 0.0, 1.0, 0.0], [0, 255])).collect();
        if blank {
            plates.last_mut().unwrap().data.fill(0);
        }
        let image = ImageBlob::psd_separated_tiff(&Separated::new(2, 1, plates.clone()).unwrap(), None, None, Some(&icc)).unwrap();
        let mut d = placed_dcs(plates, &names.iter().map(String::as_str).collect::<Vec<_>>());
        d.images.insert("dcs".into(), image);
        let settings: vectorcraft_pdf::PrintSettings =
            serde_json::from_value(serde_json::json!({"output": {"mode": "composite"}, "graphics": {"postscript": "3"}})).unwrap();
        let preview = vectorcraft_pdf::preview_for_output(&d, &settings, true).unwrap();
        let out = planned_postscript(&d, settings, Level::Three);
        assert_eq!(text(&out).contains("/DeviceN ["), kept, "{case}");
        assert_eq!(preview.warnings.iter().filter(|w| w.contains(&profile)).count(), usize::from(!kept), "{case}: {:?}", preview.warnings);
    }
}

#[test]
fn a_placed_dcs_image_on_an_in_rip_page_keeps_its_process_plates() {
    let black = dcs_plate("Black", [0.0, 0.0, 0.0, 1.0], [64, 192]);
    let gold = dcs_plate("Gold", [0.0, 0.2, 1.0, 0.0], [0, 255]);
    let written = |plates| {
        let out = in_rip(&placed_dcs(plates, &[]), serde_json::json!({}), Level::Three);
        (cmyk_pixels(&out), warns_of_dcs_spots(&out))
    };
    assert_eq!(written(vec![black.clone()]), (vec![[0, 0, 0, 64], [0, 0, 0, 192]], false));
    // The document has no ink for a spot plate without a swatch: it prints in process colors over them.
    assert_eq!(written(vec![black.clone(), gold.clone()]), (vec![[0, 0, 0, 64], [0, 51, 255, 192]], false));
    // One with a spot swatch beside it keeps its own ink in Level 3 PostScript.
    let ink = dcs_plate("Ink", [0.0, 0.0, 0.0, 1.0], [0, 255]);
    let d = placed_dcs(vec![black.clone(), gold, ink.clone()], &[]);
    let out = in_rip(&d, serde_json::json!({}), Level::Three);
    let ps = text(&out);
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black (Ink) cvn ]"), "{ps}");
    assert!(ps.contains("VCdn0 setcolorspace"), "{ps}");
    let samples = ps::inflate(&crate::tests::image_data(&ps), 1 << 28).unwrap();
    assert_eq!(samples, [[0, 0, 0, 64, 0], [0, 51, 255, 192, 255]].concat());
    assert!(!warns_of_dcs_spots(&out), "the document has no ink for Gold: {:?}", out.warnings);
    let two = in_rip(&d, serde_json::json!({}), Level::Two);
    assert!(!text(&two).contains("/DeviceN") && warns_of_dcs_spots(&two), "{:?}", two.warnings);
    // One with a process swatch prints in the color the document's conversion gives the swatch.
    let mut d = placed_dcs(vec![black, ink], &[]);
    d.swatches.iter_mut().find(|s| s.name == "Ink").unwrap().spot = false;
    let cyan = |n: &mut Node| n.appearance.set_fill(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    d.brush_plate = Some(vectorcraft_doc::BrushPlate::new(cyan, None));
    let device = DeviceInk { name: "Black".into(), spot: false, print: true, frequency: 60.0, angle: 45.0 };
    let out = print(&[page(&d, None)], &[0], &PrintJob { device_inks: vec![device], ..PrintJob::default() }).unwrap();
    assert_eq!(cmyk_pixels(&out), [[0, 0, 0, 64], [255, 0, 0, 192]]);
}

#[test]
fn the_spot_plates_of_a_placed_dcs_image_on_an_in_rip_page_print_on_their_own_inks() {
    let black = dcs_plate("Black", [0.0, 0.0, 0.0, 1.0], [64, 192]);
    let gold = dcs_plate("Gold", [0.0, 0.2, 1.0, 0.0], [10, 255]);
    let moss = dcs_plate("Moss", [1.0, 0.0, 0.5, 0.0], [128, 0]);
    let out = in_rip(&placed_dcs(vec![gold.clone(), black, moss], &["Gold", "Moss"]), serde_json::json!({}), Level::Three);
    let ps = text(&out);
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black (Gold) cvn (Moss) cvn ] /DeviceCMYK"), "{ps}");
    assert!(ps.contains("/BitsPerComponent 8 /Decode [0 1 0 1 0 1 0 1 0 1 0 1] /ImageMatrix [2 0 0 1 0 0]"), "{ps}");
    assert!(ps.contains("/SeparationColorNames [(Ink) cvn\n(Gold) cvn\n(Moss) cvn]"), "the device has the inks the image names: {ps}");
    assert_eq!(image_samples(&out), ("VCdn0".to_string(), vec![0, 0, 0, 64, 10, 128, 0, 0, 0, 192, 255, 0]));
    assert!(!warns_of_dcs_spots(&out), "{:?}", out.warnings);
    // A file without process plates puts no process ink down.
    let out = in_rip(&placed_dcs(vec![gold], &["Gold"]), serde_json::json!({}), Level::Three);
    assert!(text(&out).contains("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black (Gold) cvn ] /DeviceCMYK"), "{}", text(&out));
    assert_eq!(image_samples(&out), ("VCdn0".to_string(), vec![0, 0, 0, 0, 10, 0, 0, 0, 0, 255]));
}

#[test]
fn a_placed_dcs_image_on_an_in_rip_page_follows_the_settings_of_its_spot_inks() {
    let black = dcs_plate("Black", [0.0, 0.0, 0.0, 1.0], [64, 192]);
    let gold = dcs_plate("Gold", [0.0, 0.2, 1.0, 0.0], [0, 255]);
    let moss = dcs_plate("Moss", [1.0, 0.0, 0.5, 0.0], [128, 0]);
    let d = placed_dcs(vec![black, gold, moss], &["Gold", "Moss"]);
    // An ink that is turned off keeps its samples, and the page asks for no plate of it.
    let out = in_rip(&d, serde_json::json!({"inks": [{"name": "Gold", "print": false}]}), Level::Three);
    assert!(text(&out).contains("/SeparationOrder [/Cyan\n/Magenta\n/Yellow\n/Black\n(Ink) cvn\n(Moss) cvn]"), "{}", text(&out));
    assert_eq!(image_samples(&out), ("VCdn0".to_string(), vec![0, 0, 0, 64, 0, 128, 0, 0, 0, 192, 255, 0]));
    // One converted to process prints in its swatch's yellow, beside the other's own ink.
    let out = in_rip(&d, serde_json::json!({"inks": [{"name": "Gold", "convertToProcess": true}]}), Level::Three);
    assert!(text(&out).contains("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black (Moss) cvn ] /DeviceCMYK"), "{}", text(&out));
    assert_eq!(image_samples(&out), ("VCdn0".to_string(), vec![0, 0, 0, 64, 128, 0, 0, 255, 192, 0]));
    assert!(!warns_of_dcs_spots(&out), "the settings ask for process colors: {:?}", out.warnings);
    // With every spot ink converted the image is in CMYK.
    let out = in_rip(&d, serde_json::json!({"spotsToProcess": true}), Level::Three);
    assert_eq!(cmyk_pixels(&out), [[0, 0, 128, 64], [0, 0, 255, 192]]);
    assert!(!warns_of_dcs_spots(&out), "{:?}", out.warnings);
}

#[test]
fn the_spot_plates_of_a_placed_dcs_image_print_in_process_colors_without_a_devicen_space() {
    let placed = |spots: usize| {
        let names: Vec<String> = (1..=spots).map(|i| format!("Spot {i}")).collect();
        let plates = names.iter().map(|name| dcs_plate(name, [0.0, 0.0, 1.0, 0.0], [0, 255])).collect();
        placed_dcs(plates, &names.iter().map(String::as_str).collect::<Vec<_>>())
    };
    // Level 2 has no DeviceN spaces.
    let out = in_rip(&placed(1), serde_json::json!({}), Level::Two);
    assert!(text(&out).contains("/DeviceCMYK setcolorspace\n") && !text(&out).contains("/DeviceN"), "{}", text(&out));
    assert!(warns_of_dcs_spots(&out), "{:?}", out.warnings);
    let out = in_rip(&placed(1), serde_json::json!({"spotsToProcess": true}), Level::Two);
    assert!(!warns_of_dcs_spots(&out), "no spot ink prints: {:?}", out.warnings);
    // A space of 32 inks holds the process inks and 28 spot inks.
    let out = in_rip(&placed(28), serde_json::json!({}), Level::Three);
    assert_eq!(image_samples(&out), ("VCdn0".to_string(), [vec![0; 36], vec![255; 28]].concat()));
    assert!(!warns_of_dcs_spots(&out), "{:?}", out.warnings);
    let out = in_rip(&placed(29), serde_json::json!({}), Level::Three);
    assert_eq!(cmyk_pixels(&out), [[0, 0, 0, 0], [0, 0, 255, 0]]);
    assert!(warns_of_dcs_spots(&out), "{:?}", out.warnings);
    // Nor may one name the colorant All, which a swatch with Registration's name gets.
    let name = vectorcraft_color::swatch::REGISTRATION;
    let d = placed_dcs(vec![dcs_plate(name, [0.0, 0.0, 1.0, 0.0], [0, 255])], &[name]);
    let out = in_rip(&d, serde_json::json!({}), Level::Three);
    assert_eq!(cmyk_pixels(&out), [[0, 0, 0, 0], [0, 0, 255, 0]]);
    assert!(warns_of_dcs_spots(&out), "{:?}", out.warnings);
}

#[test]
fn a_placed_dcs_image_whose_plates_cannot_be_read_warns_of_its_spot_inks() {
    let plates = ["Gold", "Golf"].map(|name| dcs_plate(name, [0.0, 0.0, 1.0, 0.0], [0, 255])).to_vec();
    for (spots, warned) in [(&["Gold"][..], true), (&[][..], false)] {
        let mut d = placed_dcs(plates.clone(), spots);
        // Golf's name in hexadecimal becomes Gold's. Two plates of one ink can't be read.
        let mut bytes = d.images["dcs"].bytes.to_vec();
        let at = bytes.windows(8).position(|w| w == b"476f6c66").unwrap();
        bytes[at + 7] = b'4';
        d.images.insert("dcs".into(), vectorcraft_doc::ImageBlob::new("image/tiff", bytes));
        assert!(d.images["dcs"].separated().is_none() && d.images["dcs"].spot_plates().len() == 2);
        let out = in_rip(&d, serde_json::json!({}), Level::Three);
        assert_eq!(cmyk_pixels(&out), [[0, 0, 0, 0], [0, 0, 255, 0]]);
        assert_eq!(warns_of_dcs_spots(&out), warned, "{:?}", out.warnings);
    }
}

/// An image that is left out, because its composite can't be read either, has only the warning for that.
#[test]
fn a_placed_dcs_image_that_is_left_out_has_no_warning_about_its_spot_inks() {
    use crate::scene::{DCS_SPOTS, IMAGE_SPOTS, UNDECODED};
    let whole = placed_dcs(vec![dcs_plate("Gold", [0.0, 0.0, 1.0, 0.0], [0, 255])], &["Gold"]);
    // The composite comes first in the file, then the plate.
    for (damaged, left_out) in [(&[1][..], false), (&[0, 1][..], true)] {
        let mut d = whole.clone();
        let bytes = vectorcraft_testkit::tiff::with_damaged_strips(&d.images["dcs"].bytes, damaged);
        d.images.insert("dcs".into(), ImageBlob::new("image/tiff", bytes));
        let warning = |spots| if left_out { UNDECODED } else { spots };
        assert_eq!(in_rip(&d, serde_json::json!({}), Level::Three).warnings, [warning(DCS_SPOTS)]);
        let composite = print(&[page(&d, None)], &[0], &PrintJob { level: Level::Three, ..PrintJob::default() }).unwrap();
        assert_eq!(composite.warnings, [warning(IMAGE_SPOTS)]);
    }
}

#[test]
fn a_placed_dcs_image_whose_spot_inks_do_not_fit_the_page_prints_in_process_colors() {
    let plates = ["Gold", "Moss"].map(|name| dcs_plate(name, [0.0, 0.0, 1.0, 0.0], [0, 255])).to_vec();
    let mut d = placed_dcs(plates, &["Gold", "Moss"]);
    let o = EpsOptions { region: d.artboards[0].rect, level: Level::Three, ..EpsOptions::default() };
    let drawn = |d: &Document, max: usize| {
        let page = crate::scene::Scene::new(d, &o).in_rip(true).with_max_body(max).run();
        (page.body, page.warnings)
    };
    let (own, warnings) = drawn(&d, 1 << 20);
    assert!(own.contains("VCdn0 setcolorspace\n") && warnings.is_empty(), "{warnings:?}: {own}");
    let printed = d.clone();
    d.swatches.iter_mut().for_each(|s| s.spot = false);
    let (process, _) = drawn(&d, 1 << 20);
    assert!(process.contains("/DeviceCMYK setcolorspace\n"), "{process}");
    let (body, warnings) = drawn(&printed, process.len() + 64);
    assert_eq!(body, process);
    assert_eq!(warnings, ["the spot plates of placed DCS files print in process colors when the output device separates the page"]);
}

#[test]
fn the_spot_inks_of_a_placed_dcs_image_on_an_in_rip_page_are_escaped_and_named_as_the_request_names_them() {
    let names = ["Or(an)ge \\", "a/b [c] {d} %", "Gr\u{fc}n", "All", "None"];
    let plates = names.iter().map(|name| dcs_plate(name, [0.0, 0.0, 1.0, 0.0], [7, 9])).collect();
    let out = in_rip(&placed_dcs(plates, &names), serde_json::json!({}), Level::Three);
    let ps = text(&out);
    let written = ["(Or\\(an\\)ge \\\\) cvn", "(a/b [c] {d} %) cvn", "(Gr\\303\\274n) cvn", "(All Spot) cvn", "(None Spot) cvn"];
    assert!(ps.contains(&format!("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black {} ] /DeviceCMYK", written.join(" "))), "{ps}");
    assert!(ps.contains(&format!("/SeparationColorNames [(Ink) cvn\n{}]", written.join("\n"))), "{ps}");
    assert_eq!(image_samples(&out), ("VCdn0".to_string(), vec![0, 0, 0, 0, 7, 7, 7, 7, 7, 0, 0, 0, 0, 9, 9, 9, 9, 9]));
}

/// Without Preserve CMYK Numbers the image is separated again into the inks of a fill of its color.
#[test]
fn a_cmyk_image_on_an_in_rip_page_keeps_its_ink_amounts() {
    use vectorcraft_doc::cmyk::Inks;
    use vectorcraft_doc::{ImageBlob, ImageObject};

    let ink = [200u8, 30, 90, 40];
    let color = ink.map(|v| f32::from(v) / 255.0);
    let fill = Appearance::basic(Paint::solid(Color::cmyk(color[0], color[1], color[2], color[3])), Paint::None, 0.0);
    let mut d = over(None, &[Node::path(NodeId(0), shapes::rectangle(Rect::new(100.0, 10.0, 120.0, 20.0)), fill)]);
    let fill = d.layers[0].children().unwrap()[0].id;
    let samples = [ink, [0, 0, 0, 255]].concat();
    d.images.insert("photo".into(), ImageBlob::cmyk_tiff(&Inks::new(2, 1, samples).unwrap()).unwrap());
    let im = ImageObject {
        key: "photo".into(),
        width: 2,
        height: 1,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(10.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    d.insert(d.default_layer(), 0, n).unwrap();

    let written = |preserve: bool| {
        let color = serde_json::json!({"profile": vectorcraft_color::cms::GENERIC_CMYK, "preserveNumbers": preserve});
        let settings: vectorcraft_pdf::PrintSettings =
            serde_json::from_value(serde_json::json!({"color": color, "output": {"mode": "inRipSeparations"}})).unwrap();
        let options = vectorcraft_pdf::PrintOptions { settings: settings.clone(), postscript: true, ..Default::default() };
        let plan = vectorcraft_pdf::plan(&d, &options).unwrap();
        let Some(Color::Cmyk { c, m, y, k }) = plan.doc.node(fill).unwrap().appearance.fill_paint().color() else { panic!("a CMYK fill") };
        let black = DeviceInk { name: "Black".into(), spot: false, print: true, frequency: 60.0, angle: 45.0 };
        let job = PrintJob { device_inks: vec![black], separate_cmyk_images: !preserve, ..PrintJob::default() };
        let out = vectorcraft_pdf::in_separation_spaces(&plan.doc, &settings, || print(&[page(&plan.doc, None)], &[0], &job)).unwrap();
        (cmyk_pixels(&out), [c, m, y, k].map(|v| (v * 255.0).round() as u8))
    };
    assert_eq!(written(true), (vec![ink, [0, 0, 0, 255]], ink));
    let (pixels, fill) = written(false);
    assert_ne!(fill, ink, "the fill is separated again");
    assert_eq!((pixels.len(), pixels[0].len()), (2, 4));
    // The image is converted through a table.
    assert!(pixels[0].iter().zip(fill).all(|(a, b)| a.abs_diff(b) <= 2), "{pixels:?} vs {fill:?}");
}

/// A page that no output device separates writes a CMYK image's ink amounts too, whatever the job
/// says of separating CMYK images again. An RGB document's page writes it in RGB.
#[test]
fn a_cmyk_image_on_a_composite_page_keeps_its_ink_amounts() {
    use vectorcraft_doc::cmyk::Inks;
    use vectorcraft_doc::{ImageBlob, ImageObject};

    let samples = [[200, 30, 90, 40], [0, 0, 0, 255]];
    let mut d = over(None, &[]);
    d.images.insert("photo".into(), ImageBlob::cmyk_tiff(&Inks::new(2, 1, samples.concat()).unwrap()).unwrap());
    let xf = Affine::translate((10.0, 10.0)) * Affine::scale(10.0);
    let im = ImageObject { key: "photo".into(), width: 2, height: 1, xf, link: None, placement: Default::default(), pixels: None };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    d.insert(d.default_layer(), 0, n).unwrap();
    for separate_cmyk_images in [false, true] {
        let out = print(&[page(&d, None)], &[0], &PrintJob { separate_cmyk_images, ..PrintJob::default() }).unwrap();
        assert_eq!(cmyk_pixels(&out), samples, "separate again: {separate_cmyk_images}");
    }
    d.color_mode = vectorcraft_doc::ColorMode::Rgb;
    let ps = text(&print(&[page(&d, None)], &[0], &PrintJob::default()).unwrap());
    assert!(ps.contains("/DeviceRGB setcolorspace") && !ps.contains("/DeviceCMYK setcolorspace"), "{ps}");
}

/// An in-RIP page isn't printed without an image there isn't enough memory for the inks of: the job
/// is refused with the reason, for a CMYK image and for one that holds the plates of its file.
#[test]
fn an_in_rip_page_without_the_memory_for_an_images_inks_is_refused() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    use vectorcraft_doc::separated::{InkPlate, Separated};
    use vectorcraft_doc::{ImageBlob, ImageObject};

    let photo = ImageBlob::cmyk_tiff(&Inks::new(2, 1, [[200, 30, 90, 40], [0, 0, 0, 255]].concat()).unwrap()).unwrap();
    let plate = InkPlate { name: "Black".into(), cmyk: [0.0, 0.0, 0.0, 1.0], data: vec![70, 180] };
    let plates = ImageBlob::separated_tiff(&Separated::new(2, 1, vec![plate]).unwrap(), None, &[]).unwrap();
    for (what, image) in [("photo", photo), ("plates", plates)] {
        let mut d = over(None, &[]);
        d.images.insert("pic".into(), image);
        let im = ImageObject {
            key: "pic".into(),
            width: 2,
            height: 1,
            xf: Affine::translate((10.0, 10.0)) * Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        d.insert(d.default_layer(), 0, n).unwrap();
        let black = DeviceInk { name: "Black".into(), spot: false, print: true, frequency: 60.0, angle: 45.0 };
        let job = PrintJob { device_inks: vec![black], ..PrintJob::default() };
        let printed = |room| with_image_room(room, || print(&[page(&d, None)], &[0], &job));
        assert_eq!(printed(1).err().as_deref(), Some("there isn't enough memory for the ink plates of an image"), "{what}");
        assert_eq!(cmyk_pixels(&printed(usize::MAX).unwrap()).len(), 2, "{what}");
    }
}

#[test]
fn a_registration_gradient_stop_on_an_in_rip_page_prints_on_every_plate() {
    let registration = GradientStop {
        swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()),
        tint: 0.5,
        ..GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.0, 1.0))
    };
    let stops = vec![registration, GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    g.geom = Some(GradientGeom { start: Point::new(30.0, 50.0), end: Point::new(170.0, 50.0), aspect: 1.0, focal: None });
    let rect = shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0));
    let art = Node::path(NodeId(0), rect, Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0));
    let mut d = over(None, &[art]);
    let ps = text(&in_rip(&d, serde_json::json!({}), Level::Three));
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black (Ink) cvn ]") && ps.contains("0.5 0.5 0.5 0.5 0.5"), "{ps}");
    // A spot ink named like a process ink has no plate of its own: the four process plates.
    d.swatches.retain(|s| s.name != "Cyan");
    d.swatches.iter_mut().find(|s| s.name == "Ink").unwrap().name = "Cyan".into();
    let ps = text(&in_rip(&d, serde_json::json!({}), Level::Three));
    assert!(!ps.contains("/DeviceN") && ps.contains("0.5 0.5 0.5 0.5"), "{ps}");
}

#[test]
fn brush_art_on_an_in_rip_page_is_converted_from_the_paint_the_stroke_was_given() {
    let mut d = over(None, &[]);
    let brush = vectorcraft_brush::find(&d, "3 pt. Round").unwrap();
    let (cyan, magenta) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let mut look = Appearance::basic(Paint::None, Paint::solid(magenta), 1.0);
    let stroke = look.stroke_mut().unwrap();
    stroke.brush = Some(brush.name.clone());
    stroke.plate_source = Some(Box::new(Paint::solid(cyan)));
    vectorcraft_brush::store(&mut d, &[brush]);
    let line = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), look);
    d.insert(d.default_layer(), 0, line).unwrap();
    d.brush_plate = Some(vectorcraft_doc::BrushPlate::new(|_| {}, None));
    let black = DeviceInk { name: "Black".into(), spot: false, print: true, frequency: 60.0, angle: 45.0 };
    let job = PrintJob { device_inks: vec![black], ..PrintJob::default() };
    let ps = text(&print(&[page(&d, None)], &[0], &job).unwrap());
    assert!(ps.contains("\n1 0 0 0 k\n") && !ps.contains("0 1 0 0 k"), "{ps}");
}

#[test]
fn an_overprinting_brushed_stroke_on_an_in_rip_page_overprints_with_its_art() {
    let brushed = |color: Color| {
        let mut d = over(Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), &[]);
        let brush = vectorcraft_brush::find(&d, "3 pt. Round").unwrap();
        let mut look = Appearance::basic(Paint::None, Paint::solid(color), 1.0);
        let stroke = look.stroke_mut().unwrap();
        stroke.brush = Some(brush.name.clone());
        stroke.overprint = true;
        vectorcraft_brush::store(&mut d, &[brush]);
        let line = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), look);
        d.insert(d.default_layer(), usize::MAX, line).unwrap();
        text(&in_rip(&d, serde_json::json!({}), Level::Three))
    };
    let ps = brushed(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    assert!(ps.contains("true op\nVCdn0 setcolorspace 1 setcolor\n") && !ps.contains("\n0 0 0 1 k\n"), "{ps}");
    // White art knocks out with Discard White Overprint, on by default.
    let ps = brushed(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    assert!(ps.contains("\n0 0 0 0 k\n") && !ps.contains("true op"), "{ps}");
}

#[test]
fn white_art_in_an_overprinting_pattern_on_an_in_rip_page_knocks_out_with_discard_white_overprint() {
    let square = |size: f64, color: Color| {
        let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        std::sync::Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), look))
    };
    let tile = vec![square(10.0, Color::cmyk(0.0, 1.0, 0.0, 0.0)), square(4.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))];
    let mut d = over_cyan(Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY });
    d.patterns.push(vectorcraft_doc::PatternDef::new("Dots", tile));
    let magenta = "VCdn0 setcolorspace 1 setcolor\n";
    let ps = text(&in_rip(&d, serde_json::json!({}), Level::Three));
    assert!(ps.contains(magenta) && ps.contains("false op\n0 0 0 0 k\n"), "{ps}");
    // Each fill with its color and whether it overprints. `q` and `Q`, around each tile, save and
    // restore both.
    let (mut state, mut saved, mut fills) = (("", false), vec![], vec![]);
    for line in ps.lines() {
        match line {
            "q" => saved.push(state),
            "Q" => state = saved.pop().unwrap(),
            "true op" => state.1 = true,
            "false op" => state.1 = false,
            "f" => fills.push(state),
            l if l.ends_with(" k") || l.ends_with(" setcolor") => state.0 = l,
            _ => {}
        }
    }
    // The page's cyan, then the two squares of each tile: overprinting is on again for the next one.
    assert_eq!(fills.first(), Some(&("1 0 0 0 k", false)), "{ps}");
    let tiles = &fills[1..];
    assert!(tiles.len() > 2 && tiles.chunks(2).all(|t| t == [(magenta.trim_end(), true), ("0 0 0 0 k", false)]), "{fills:?}");
    d.setup.discard_white_overprint = false;
    let ps = text(&in_rip(&d, serde_json::json!({}), Level::Three));
    assert!(overprinted(&ps).contains(magenta) && !ps.contains("\n0 0 0 0 k\n"), "{ps}");
}

/// An overprinting pattern keeps the cyan below it on the Cyan plate where its tiles have no cyan.
/// Art without cyan still covers the cyan art below it in its own tile. White knocks out the cyan
/// below the pattern with Discard White Overprint, as on an In-RIP page, and a pattern that doesn't
/// overprint knocks out with all of its art.
#[test]
fn an_overprinting_pattern_keeps_the_ink_below_on_postscript_plates() {
    use std::sync::Arc;
    use vectorcraft_doc::{PatternDef, Symbol};

    let square = |size: f64, paint: Paint| {
        let look = Appearance::basic(paint, Paint::None, 0.0);
        Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), look))
    };
    let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
    let cmyk = |c, m| Paint::solid(Color::cmyk(c, m, 0.0, 0.0));
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let tile = Rect::new(0.0, 0.0, 40.0, 40.0);
    let document = |art: Node, discard: bool| {
        let mut d = over(Some(cmyk(1.0, 0.0)), &[art]);
        d.setup.discard_white_overprint = discard;
        d.symbols.push(Symbol { name: "Square".into(), art: square(40.0, cmyk(0.0, 1.0)), dynamic: false });
        // Magenta over the tile, with a light cyan and a white square in its corner.
        d.patterns.push(PatternDef::new("Art", vec![square(40.0, cmyk(0.0, 1.0)), square(20.0, cmyk(0.5, 0.0)), square(10.0, cmyk(0.0, 0.0))]));
        d.patterns.push(PatternDef::new("Nested", vec![square(40.0, pattern("Art"))]));
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Symbol", vec![Arc::new(instance.clone())]) });
        // White over the tile, with a magenta square over the white.
        let look = Appearance::basic(cmyk(0.0, 1.0), Paint::None, 0.0);
        let corner = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), look);
        d.patterns.push(PatternDef::new("White", vec![square(40.0, cmyk(0.0, 0.0)), Arc::new(corner)]));
        // Up to half a percent of cyan beside a 100% black counts as none.
        d.patterns.push(PatternDef::new("Black", vec![square(40.0, Paint::solid(Color::cmyk(0.004, 0.0, 0.0, 1.0)))]));
        let mesh =
            vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &|u, v| Point::new(40.0 * u, 40.0 * v), &|_, _| Color::cmyk(0.0, 1.0, 0.0, 0.0));
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Mesh", vec![Arc::new(Node::new(NodeId(0), NodeKind::Mesh(mesh)))]) });
        d
    };
    // In the tile that starts at (80, 40): magenta alone, the light cyan and the white.
    let (magenta, light, white) = ((110, 70), (95, 55), (85, 45));
    let stroked = |paint: Paint| {
        let mut n = overprinting(Paint::None, paint);
        n.appearance.stroke_mut().unwrap().width = 200.0;
        n
    };
    // A character whose stroke covers the area.
    let style =
        CharStyle { fill: Paint::None, stroke: pattern("Art"), stroke_width: 300.0, overprint_stroke: true, size: 40.0, ..Default::default() };
    let type_ = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(80.0, 80.0), "I", style))));
    let cases = [
        ("fill", overprinting(pattern("Art"), Paint::None), true),
        ("stroke", stroked(pattern("Art")), true),
        ("nested", overprinting(pattern("Nested"), Paint::None), true),
        ("type", type_, true),
        ("symbol", overprinting(pattern("Symbol"), Paint::None), false),
        ("white", overprinting(pattern("White"), Paint::None), false),
        ("black", overprinting(pattern("Black"), Paint::None), false),
        ("mesh", overprinting(pattern("Mesh"), Paint::None), false),
    ];
    let mut wrong = vec![];
    for (name, art, squares) in &cases {
        for (overprint, discard) in [(true, true), (true, false), (false, true)] {
            let mut art = art.clone();
            if !overprint {
                for it in &mut art.appearance.items {
                    *it.overprint_mut() = false;
                }
                if let NodeKind::Text(t) = &mut art.kind {
                    t.runs.iter_mut().for_each(|r| r.style.overprint_stroke = false);
                }
            }
            let d = document(art, discard);
            for level in [Level::Three, Level::Two] {
                let (_, printed) = plate_of(&d, "Cyan", level);
                let at = |(x, y): (u32, u32)| printed.over_white(x, y)[0];
                let mut check = |part: &str, got: u8, expected: std::ops::RangeInclusive<u8>| {
                    if !expected.contains(&got) {
                        wrong.push(format!("{name}, {part}, overprint {overprint}, discard {discard}, {level:?}: {got}, not {expected:?}"));
                    }
                };
                let below = if overprint { 0..=2 } else { 253..=255 };
                check("magenta", at(magenta), below);
                if *squares {
                    check("light cyan", at(light), 120..=135);
                }
                if *squares || *name == "white" {
                    // The white covers the light cyan, so what is below the pattern shows without the setting.
                    check("white", at(white), if overprint && !discard { 0..=2 } else { 253..=255 });
                }
                // The tile's own ink prints with and without overprint.
                let (_, own) = plate_of(&d, if *name == "black" { "Black" } else { "Magenta" }, level);
                check("its own ink", own.over_white(magenta.0, magenta.1)[0], 0..=2);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The share of the pixels in columns 60 to 140 of row `y` that ink `ink`'s plate of `d` covers.
fn inked(d: &Document, ink: &str, level: Level, y: u32) -> f64 {
    let (_, printed) = plate_of(d, ink, level);
    (60..140).filter(|&x| printed.over_white(x, y)[0] < 32).count() as f64 / 80.0
}

/// A magenta square of 40 points, as the only art of pattern `name`.
fn magenta_pattern(name: &str) -> vectorcraft_doc::PatternDef {
    let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
    vectorcraft_doc::PatternDef::new(name, vec![std::sync::Arc::new(square)])
}

fn tile_placement(key: &str, frame: Rect) -> PlacedDocument {
    PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("tiles.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: vectorcraft_doc::placed_document::PageBox::Crop,
        width: frame.width(),
        height: frame.height(),
        xf: Affine::IDENTITY,
        placement: Default::default(),
    }
}

fn place(d: &mut Document, key: &str, linked: Document, art: Node) -> Node {
    let frame = linked.artboards[0].rect;
    let placed = tile_placement(key, frame);
    let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
    vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), (linked, art, frame));
    d.images.insert(key.into(), blob);
    Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)))
}

/// An overprinting magenta pattern in a placed file, and a placed file in the tiles of one, keep the
/// page's cyan below them. Without overprint they knock it out.
#[test]
fn an_overprinting_pattern_keeps_the_ink_below_in_placed_files() {
    use std::sync::Arc;
    use vectorcraft_doc::PatternDef;

    let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
    let filled = |name: &str, overprint: bool| {
        let mut n = overprinting(pattern(name), Paint::None);
        n.appearance.items.iter_mut().for_each(|it| *it.overprint_mut() = overprint);
        n
    };
    let cyan = || Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    for overprint in [true, false] {
        let mut in_file = over(cyan(), &[]);
        let mut linked = Document::new(200.0, 100.0);
        linked.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        linked.patterns.push(magenta_pattern("Art"));
        let node = place(&mut in_file, &format!("file-with-a-pattern-{overprint}"), linked, filled("Art", overprint));
        in_file.insert(in_file.default_layer(), usize::MAX, node).unwrap();

        let mut in_tile = over(cyan(), &[filled("Placed", overprint)]);
        let mut linked = Document::new(40.0, 40.0);
        linked.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let square = Node::group(NodeId(0), magenta_pattern("Art").art);
        let node = place(&mut in_tile, &format!("file-in-a-tile-{overprint}"), linked, square);
        let tile = Rect::new(0.0, 0.0, 40.0, 40.0);
        in_tile.patterns.push(PatternDef { tile, ..PatternDef::new("Placed", vec![Arc::new(node)]) });

        for (case, d) in [("in a file", &in_file), ("file in a tile", &in_tile)] {
            for level in [Level::Three, Level::Two] {
                let (below, own) = (inked(d, "Cyan", level, 50), inked(d, "Magenta", level, 50));
                assert!(if overprint { below > 0.9 } else { below < 0.1 }, "{case}, overprint {overprint}, {level:?}: {below} of the cyan");
                assert!(own > 0.9, "{case}, overprint {overprint}, {level:?}: {own} of the magenta");
            }
        }
    }
}

#[test]
fn overlapping_inks_in_a_file_that_an_overprinting_tile_places_knock_out() {
    use std::sync::Arc;
    use vectorcraft_doc::PatternDef;
    use vectorcraft_doc::pattern::pattern_paint;

    let cyan = |tint| Paint::solid(Color::cmyk(tint, 0.0, 0.0, 0.0));
    let fill = overprinting(pattern_paint("Placed"), Paint::None);
    let mut d = over(Some(cyan(1.0)), &[fill]);
    let tile = Rect::new(0.0, 0.0, 40.0, 40.0);
    let under = Node::path(NodeId(1), shapes::rectangle(tile), Appearance::basic(cyan(0.5), Paint::None, 0.0));
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let top = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 40.0)), Appearance::basic(magenta, Paint::None, 0.0));
    let mut linked = Document::new(40.0, 40.0);
    linked.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let group = Node::group(NodeId(0), vec![Arc::new(under), Arc::new(top)]);
    let placed = place(&mut d, "file-with-overlapping-inks-in-a-tile", linked, group);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Placed", vec![Arc::new(placed)]) });

    for level in [Level::Three, Level::Two] {
        let (_, out) = separation(&d, "Cyan", level);
        assert!(
            out.warnings.iter().any(|w| w.starts_with("some overprinting patterns knock out what is below them")),
            "{level:?}: {:?}",
            out.warnings
        );
        let back = crate::import(&out.bytes).unwrap().document;
        let printed = render_region(&back, d.artboards[0].rect, 1.0);
        assert!(printed.over_white(90, 50)[0] >= 253, "{level:?}: magenta knocks out cyan");
        assert!((120..=135).contains(&printed.over_white(110, 50)[0]), "{level:?}: light cyan beside the magenta");
    }
}

fn patterned_square(area: Rect, name: &str, overprint: bool) -> Node {
    let paint = vectorcraft_doc::pattern::pattern_paint(name);
    let mut look = Appearance::basic(paint, Paint::None, 0.0);
    look.fill_mut().unwrap().overprint = overprint;
    Node::path(NodeId(0), shapes::rectangle(area), look)
}

#[test]
fn two_placements_in_an_overprinting_tile_share_a_copy_and_the_page_placement_knocks_out() {
    use std::sync::Arc;
    use vectorcraft_doc::PatternDef;

    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let fill = patterned_square(Rect::new(20.0, 10.0, 180.0, 50.0), "Placed", true);
    let mut d = over(Some(cyan), &[fill]);
    let mut linked = Document::new(40.0, 40.0);
    linked.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let key = "file-shared-by-page-and-tile";
    let square = Node::group(NodeId(0), magenta_pattern("Art").art);
    let first = place(&mut d, key, linked, square);
    let mut second = first.clone();
    second.id = d.alloc_id();
    second.transform(Affine::translate((40.0, 0.0)), false);
    let tile = Rect::new(0.0, 0.0, 80.0, 40.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Placed", vec![Arc::new(first.clone()), Arc::new(second)]) });
    let mut page = first;
    page.transform(Affine::translate((80.0, 55.0)), false);
    d.insert(d.default_layer(), usize::MAX, page).unwrap();

    let collision = format!("{key}.overprint");
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(1, 1, image::Rgb([0, 0, 0])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    d.images.insert(collision.clone(), ImageBlob::png(png.into_inner()));
    for level in [Level::Three, Level::Two] {
        let (plate, out) = separation(&d, "Cyan", level);
        let copy = plate.pattern("Placed.overprint").unwrap();
        let [first, second] = copy.art.as_slice() else { panic!("two placements in the tile") };
        let copy_key = placement_key(first);
        assert_eq!(copy_key, placement_key(second));
        assert_ne!(copy_key, key);
        assert_ne!(copy_key, collision.as_str());
        let back = crate::import(&out.bytes).unwrap().document;
        let printed = render_region(&back, d.artboards[0].rect, 1.0);
        assert!((60..140).all(|x| printed.over_white(x, 30)[0] < 32), "{level:?}: cyan stays below both tile placements");
        assert!(printed.over_white(100, 75)[0] > 240, "{level:?}: the page placement knocks out cyan");
        assert!(inked(&d, "Magenta", level, 30) > 0.9, "{level:?}: both tile placements print magenta");
    }
}

fn placement_key(n: &Node) -> &str {
    let NodeKind::PlacedDocument(p) = &n.kind else { panic!("a placed document") };
    &p.key
}

#[test]
fn an_unread_placed_file_in_an_overprinting_tile_keeps_its_key() {
    use std::sync::Arc;
    use vectorcraft_doc::PatternDef;

    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let fill = patterned_square(Rect::new(20.0, 10.0, 180.0, 90.0), "Unread", true);
    let mut d = over(Some(cyan), &[fill]);
    let tile = Rect::new(0.0, 0.0, 40.0, 40.0);
    let key = "unread-file-in-an-overprinting-tile";
    d.images.insert(key.into(), ImageBlob::new("application/json", b"unreadable".to_vec()));
    let placed = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(tile_placement(key, tile))));
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Unread", vec![Arc::new(placed)]) });

    for level in [Level::Three, Level::Two] {
        let (plate, out) = separation(&d, "Cyan", level);
        assert!(plate.placed_art_of(key).is_none());
        assert_eq!(placement_key(&plate.pattern("Unread.overprint").unwrap().art[0]), key);
        assert!(out.bytes.starts_with(b"%!PS"));
    }
}

fn ribbon(name: &str, overprint: bool) -> vectorcraft_brush::Brush {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};

    let art = patterned_square(Rect::new(0.0, 0.0, 30.0, 16.0), name, overprint);
    Brush { name: "Stamp".into(), kind: BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() }) }
}

fn brushed_line(y: f64, overprint: bool) -> Node {
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let mut look = Appearance::basic(Paint::None, black, 1.0);
    let stroke = look.stroke_mut().unwrap();
    (stroke.brush, stroke.overprint) = (Some("Stamp".into()), overprint);
    Node::path(NodeId(0), shapes::line((20.0, y).into(), (180.0, y).into()), look)
}

/// A magenta pattern in the art of a brush keeps the page's cyan below it when the stroke overprints,
/// when the pattern itself does in the art, and in the tiles of an overprinting pattern. Without
/// overprint it knocks the cyan out.
#[test]
fn an_overprinting_pattern_in_the_art_of_a_brush_keeps_the_ink_below() {
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter, store};
    use vectorcraft_doc::{PatternDef, Symbol, SymbolOverride};

    let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let stamp = |overrides| {
        let mut art = instance.clone();
        if overrides {
            art.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(pattern("Art")), ..Default::default() });
        }
        Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) }
    };
    let line = |overprint| brushed_line(50.0, overprint);
    // The symbol option gives the overprint flag of a fill that the instance replaces.
    let cases = [
        ("the stroke", ribbon("Art", false), line(true), None, None, true),
        ("the art", ribbon("Art", true), line(false), None, None, true),
        ("a symbol in the art", stamp(false), line(true), None, None, true),
        ("a symbol override", stamp(true), line(false), None, Some(true), true),
        ("a tile", ribbon("Art", false), overprinting(pattern("Outer"), Paint::None), Some(line(false)), None, true),
        ("nothing", ribbon("Art", false), line(false), None, None, false),
        ("nothing, with a symbol", stamp(false), line(false), None, None, false),
        ("nothing, with a symbol override", stamp(true), line(false), None, Some(false), false),
    ];
    for (case, brush, object, outer, replaced_overprints, keeps) in cases {
        let mut d = over(Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), &[object]);
        store(&mut d, &[brush]);
        let mut square = patterned_square(Rect::new(-10.0, -10.0, 10.0, 10.0), "Art", false);
        if let Some(overprint) = replaced_overprints {
            let fill = square.appearance.fill_mut().unwrap();
            fill.paint = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
            fill.overprint = overprint;
        }
        d.symbols.push(Symbol { name: "Square".into(), art: Arc::new(square), dynamic: replaced_overprints.is_some() });
        d.patterns.push(magenta_pattern("Art"));
        if let Some(outer) = outer {
            let tile = Rect::new(0.0, 0.0, 200.0, 100.0);
            d.patterns.push(PatternDef { tile, ..PatternDef::new("Outer", vec![Arc::new(outer)]) });
        }
        for level in [Level::Three, Level::Two] {
            let (below, own) = (inked(&d, "Cyan", level, 50), inked(&d, "Magenta", level, 50));
            assert!(if keeps { below > 0.9 } else { below < 0.1 }, "{case} overprints, {level:?}: {below} of the cyan");
            assert!(own > 0.9, "{case} overprints, {level:?}: {own} of the magenta");
        }
    }
}

#[test]
fn a_file_in_a_pattern_used_only_by_an_overprinting_brush_keeps_the_ink_below() {
    use std::sync::Arc;
    use vectorcraft_brush::store;
    use vectorcraft_doc::PatternDef;

    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let mut d = over(Some(cyan), &[brushed_line(50.0, true)]);
    store(&mut d, &[ribbon("Placed", false)]);
    let mut linked = Document::new(40.0, 40.0);
    linked.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let square = Node::group(NodeId(0), magenta_pattern("Art").art);
    let placed = place(&mut d, "file-in-a-brush-pattern-tile", linked, square);
    let tile = Rect::new(0.0, 0.0, 40.0, 40.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Placed", vec![Arc::new(placed)]) });
    for level in [Level::Three, Level::Two] {
        assert!(inked(&d, "Cyan", level, 50) > 0.9, "{level:?}: cyan stays below the brush");
        assert!(inked(&d, "Magenta", level, 50) > 0.9, "{level:?}: the brush prints magenta");
    }
}

fn scatter(art: Node) -> vectorcraft_brush::Brush {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};

    Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) }
}

/// A placed file that an overprinting scatter brush stamps keeps the page's cyan below it, whether its
/// art is a solid color, a pattern, a symbol or another placed file. Without overprint, and where the page
/// places the same file, it knocks the cyan out.
#[test]
fn a_placed_file_that_an_overprinting_brush_stamps_keeps_the_ink_below() {
    use std::sync::Arc;
    use vectorcraft_doc::Symbol;
    use vectorcraft_doc::placed_document::{RESOURCE_PREFIX, prime};

    let area = Rect::new(0.0, 0.0, 40.0, 40.0);
    let linked = |brush_only: bool| {
        let mut linked = Document::new(40.0, 40.0);
        linked.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        if !brush_only {
            let pattern = magenta_pattern("Art");
            linked.symbols.push(Symbol { name: "Square".into(), art: pattern.art[0].clone(), dynamic: false });
            linked.patterns.push(pattern);
        }
        linked
    };
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let solid = (*magenta_pattern("Art").art[0]).clone();
    let cases = [
        ("brush-only-solid", solid.clone(), false),
        ("solid", solid, false),
        ("pattern", patterned_square(area, "Art", false), false),
        ("symbol", instance, false),
        ("nested", patterned_square(area, "Art", false), true),
    ];
    for (case, art, nested) in cases {
        for overprint in [true, false] {
            let mut d = over(Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), &[brushed_line(50.0, overprint)]);
            let key = format!("stamped-file-{case}-{overprint}");
            let brush_only = case == "brush-only-solid";
            let (mut file, mut art) = (linked(brush_only), art.clone());
            if nested {
                let (inner, mut outer) = (format!("{key}-inner"), linked(false));
                let source = Node::group(NodeId(0), vec![Arc::new(art)]);
                art = place(&mut outer, &inner, file.clone(), source.clone());
                // The key that the inner file has once the outer one is placed.
                let mounted = tile_placement(&format!("{RESOURCE_PREFIX}{key}/{inner}"), area);
                prime(&mounted, outer.images[&inner].bytes.clone(), (file, source, area));
                file = outer;
            }
            let placed = place(&mut d, &key, file, Node::group(NodeId(0), vec![Arc::new(art)]));
            vectorcraft_brush::store(&mut d, &[scatter(placed.clone())]);
            if !brush_only {
                let mut page = placed;
                page.transform(Affine::translate((80.0, 75.0)), false);
                d.insert(d.default_layer(), usize::MAX, page).unwrap();
            }
            for level in [Level::Three, Level::Two] {
                let (_, cyan) = plate_of(&d, "Cyan", level);
                let below = (60..140).filter(|&x| cyan.over_white(x, 50)[0] < 32).count();
                assert!(if overprint { below > 72 } else { below < 8 }, "{case}, overprint {overprint}, {level:?}: {below} of 80 in cyan");
                if !brush_only {
                    assert!(cyan.over_white(100, 87)[0] > 240, "{case}, {level:?}: the page's placement knocks out cyan");
                }
                let own = inked(&d, "Magenta", level, 50);
                assert!(own > 0.9, "{case}, overprint {overprint}, {level:?}: {own} of the magenta");
            }
        }
    }
}

/// On a spot ink's plate the Difference mode becomes Normal, so a pattern with it in a placed file that an
/// overprinting brush stamps keeps the spot ink below it there. Without overprint it knocks the ink out.
#[test]
fn a_blended_pattern_in_a_stamped_file_keeps_the_spot_ink_below() {
    use std::sync::Arc;

    for overprint in [true, false] {
        let spot = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some("Ink".into()), tint: 1.0 };
        let mut d = over(Some(spot), &[brushed_line(50.0, overprint)]);
        let mut linked = Document::new(40.0, 40.0);
        linked.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        linked.patterns.push(magenta_pattern("Art"));
        let mut square = patterned_square(Rect::new(0.0, 0.0, 40.0, 40.0), "Art", false);
        square.appearance.fill_mut().unwrap().blend = vectorcraft_color::BlendMode::Difference;
        let art = Node::group(NodeId(0), vec![Arc::new(square)]);
        let placed = place(&mut d, &format!("stamped-blend-{overprint}"), linked, art);
        vectorcraft_brush::store(&mut d, &[scatter(placed)]);
        for level in [Level::Three, Level::Two] {
            let below = inked(&d, "Ink", level, 50);
            assert!(if overprint { below > 0.9 } else { below < 0.1 }, "overprint {overprint}, {level:?}: {below} of the spot ink");
        }
    }
}

/// A pattern that replaces an overprinting fill in a symbol keeps the ink below it, also where the instance
/// with the pattern is in the art of another symbol and the brush that stamps that one does not overprint.
#[test]
fn a_pattern_override_nested_in_a_stamped_symbol_overprints_as_the_fill_it_replaces() {
    use std::sync::Arc;
    use vectorcraft_doc::{Symbol, SymbolOverride};

    for overprint in [true, false] {
        let mut d = over(Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), &[brushed_line(50.0, false)]);
        let instance = |symbol: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0);
        look.fill_mut().unwrap().overprint = overprint;
        let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), look);
        let mut repainted = instance("Square");
        let fill = Some(vectorcraft_doc::pattern::pattern_paint("Art"));
        repainted.extras_mut().symbol_overrides.push(SymbolOverride { fill, ..Default::default() });
        let holder = Node::group(NodeId(0), vec![Arc::new(repainted)]);
        for (name, art, dynamic) in [("Square", square, true), ("Holder", holder, false), ("Outer", instance("Holder"), false)] {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic });
        }
        d.patterns.push(magenta_pattern("Art"));
        vectorcraft_brush::store(&mut d, &[scatter(instance("Outer"))]);
        for level in [Level::Three, Level::Two] {
            let (below, own) = (inked(&d, "Cyan", level, 50), inked(&d, "Magenta", level, 50));
            assert!(if overprint { below > 0.9 } else { below < 0.1 }, "overprint {overprint}, {level:?}: {below} of the cyan");
            assert!(own > 0.9, "overprint {overprint}, {level:?}: {own} of the magenta");
        }
    }
}

#[test]
fn a_missing_brush_pattern_does_not_draw_an_overprinting_copy() {
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let fill = patterned_square(Rect::new(20.0, 15.0, 180.0, 35.0), "Art", true);
    let mut d = over(Some(cyan), &[fill, brushed_line(70.0, true)]);
    vectorcraft_brush::store(&mut d, &[ribbon("Art.overprint", false)]);
    d.patterns.push(magenta_pattern("Art"));
    for level in [Level::Three, Level::Two] {
        assert!(inked(&d, "Cyan", level, 25) > 0.9, "{level:?}: cyan stays below the fill");
        let (_, magenta) = plate_of(&d, "Magenta", level);
        assert!(magenta.over_white(100, 25)[0] <= 2, "{level:?}: the fill prints magenta");
        assert!(magenta.over_white(100, 70)[0] >= 253, "{level:?}: the missing pattern leaves the plate blank");
    }
}

/// A magenta brushed stroke in the tiles of an overprinting pattern keeps the page's cyan below it. Over
/// a cyan square of its tile, which can't be cut to it, it covers that cyan.
#[test]
fn a_brushed_stroke_in_an_overprinting_pattern_covers_the_art_of_its_tile() {
    use std::sync::Arc;
    use vectorcraft_brush::{BrushKind, find, store};

    let (cyan, magenta) = (Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)));
    let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::basic(cyan.clone(), Paint::None, 0.0));
    let mut look = Appearance::basic(Paint::None, magenta, 1.0);
    look.stroke_mut().unwrap().brush = Some("Nib".into());
    let line = Node::path(NodeId(0), shapes::line((5.0, 20.0).into(), (35.0, 20.0).into()), look);
    for (page, art) in [(None, vec![Arc::new(square), Arc::new(line.clone())]), (Some(cyan), vec![Arc::new(line)])] {
        let covers = page.is_none();
        let mut d = over(page, &[overprinting(Paint::Pattern { pattern: "Brushed".into(), xf: Affine::IDENTITY }, Paint::None)]);
        let mut nib = find(&d, "3 pt. Round").unwrap();
        nib.name = "Nib".into();
        let BrushKind::Calligraphic(shape) = &mut nib.kind else { panic!("a calligraphic nib") };
        shape.size = 10.0;
        store(&mut d, &[nib]);
        d.patterns.push(vectorcraft_doc::PatternDef { tile: Rect::new(0.0, 0.0, 40.0, 40.0), ..vectorcraft_doc::PatternDef::new("Brushed", art) });
        for level in [Level::Three, Level::Two] {
            // In the tile that starts at (80, 40): the stroke, and the cyan beside it.
            let (_, printed) = plate_of(&d, "Cyan", level);
            let (stroke, beside) = (printed.over_white(100, 60)[0], printed.over_white(100, 68)[0]);
            assert!(if covers { stroke >= 253 } else { stroke <= 2 }, "{level:?}, over the tile's art: {covers}: {stroke} under the stroke");
            assert!(beside <= 2, "{level:?}, over the tile's art: {covers}: {beside} beside it");
            let (_, own) = plate_of(&d, "Magenta", level);
            assert!(own.over_white(100, 60)[0] <= 2 && own.over_white(100, 68)[0] >= 253, "{level:?}: the stroke prints in magenta");
        }
    }
}

/// The colors of an art brush cover each other in the tiles of an overprinting pattern: magenta or black
/// over cyan leaves none of it on the Cyan plate, with the colors of the art or shades of the stroke's.
#[test]
fn the_colors_of_a_brush_in_an_overprinting_pattern_cover_each_other() {
    use std::sync::Arc;
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, store};

    let cmyk = |c, m, k| Paint::solid(Color::cmyk(c, m, 0.0, k));
    let band = |y0: f64, y1: f64, paint: Paint| {
        let look = Appearance::basic(paint, Paint::None, 0.0);
        Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, y0, 30.0, y1)), look))
    };
    let gray = |k| Paint::solid(Color::Gray { k });
    // How the brush and the stroke's own options color it, the stroke's paint, those of the art and of the
    // band over it, and the band's ink. The last brush has the band alone, over a cyan square of the tile.
    let shades = || (cmyk(1.0, 0.0, 0.0), cmyk(0.0, 0.0, 0.5), cmyk(0.0, 0.0, 1.0), "Black");
    let brushes = [
        (Colorization::None, None, (cmyk(0.0, 0.0, 1.0), cmyk(1.0, 0.0, 0.0), cmyk(0.0, 1.0, 0.0), "Magenta")),
        (Colorization::TintsAndShades, None, shades()),
        (Colorization::None, Some(serde_json::json!({"method": "tintsAndShades"})), shades()),
        (Colorization::None, None, (cmyk(0.0, 0.0, 1.0), cmyk(1.0, 0.0, 0.0), gray(1.0), "Black")),
    ];
    for (colorization, option, (paint, below, above, own)) in brushes {
        let case = format!("{colorization:?}, {option:?}, {above:?}");
        let (mut art, mut tile) = (vec![band(5.0, 11.0, above.clone())], vec![]);
        if above == gray(1.0) {
            let look = Appearance::basic(below, Paint::None, 0.0);
            tile.push(Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(5.0, 12.0, 35.0, 28.0)), look)));
        } else {
            art.insert(0, band(0.0, 16.0, below));
        }
        let art = Node::group(NodeId(0), art);
        let ribbon = Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art, colorization, ..Default::default() }) };
        let mut look = Appearance::basic(Paint::None, paint, 1.0);
        look.stroke_mut().unwrap().brush = Some("Ribbon".into());
        look.stroke_mut().unwrap().brush_options.extend(option.map(|o| ("colorization".to_owned(), o)));
        tile.push(Arc::new(Node::path(NodeId(0), shapes::line((5.0, 20.0).into(), (35.0, 20.0).into()), look)));
        let mut d = over(None, &[overprinting(Paint::Pattern { pattern: "Brushed".into(), xf: Affine::IDENTITY }, Paint::None)]);
        store(&mut d, &[ribbon]);
        let pattern = vectorcraft_doc::PatternDef::new("Brushed", tile);
        d.patterns.push(vectorcraft_doc::PatternDef { tile: Rect::new(0.0, 0.0, 40.0, 40.0), ..pattern });
        for level in [Level::Three, Level::Two] {
            // In the tile that starts at (80, 40): the band in the middle of the stroke, and the cyan beside it.
            for (ink, middle, beside) in [("Cyan", 253..=255, 0..=2), (own, 0..=2, 253..=255)] {
                let (_, printed) = plate_of(&d, ink, level);
                let got = (printed.over_white(100, 60)[0], printed.over_white(100, 54)[0]);
                assert!(middle.contains(&got.0) && beside.contains(&got.1), "{case}, {ink}, {level:?}: {got:?}");
            }
        }
    }
}

/// An image's ASCII85 data whose end, `~>`, is split over two lines is sent as its own raw bytes,
/// and what the page draws before the next image stays (#13948).
#[test]
fn binary_data_keeps_the_art_after_an_end_split_over_two_lines() {
    let image = |end: &str| format!("{ASCII_SOURCE}image\n{SOURCE_END}!!*-'{end}\n");
    let split = to_binary(&format!("{}1 0 0 rg\n{}", image("~\n>"), image("~>")));
    assert_eq!(split, to_binary(&format!("{}1 0 0 rg\n{}", image("~>"), image("~>"))));
}
