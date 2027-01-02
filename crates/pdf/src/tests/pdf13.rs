//! Compatibility PDF 1.3: which standards allow it, the header and metadata that say so, the
//! writer refusing transparency (the app flattens it first) and 40-bit RC4 encryption.

use craft_geom::{Rect, shapes};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node};

use crate::*;

/// A document with a black rectangle; `opacity` below 1 makes it transparent.
fn doc(opacity: f32) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let l = d.default_layer().unwrap();
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    n.opacity = opacity;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn options(v: serde_json::Value) -> PdfOptions {
    PdfOptions { settings: serde_json::from_value(v).unwrap(), created: Some(0), ..PdfOptions::uncompressed() }
}

#[test]
fn pdf_1_3_files_say_so_and_have_no_transparency() {
    let mut d = doc(1.0);
    // Isolated page blending is a transparency group: a flat file has none.
    d.page_isolate = true;
    let r = export_with_report(&d, &options(json!({"compatibility": "1.3"}))).unwrap();
    let text = String::from_utf8_lossy(&r.bytes);
    assert!(r.bytes.starts_with(b"%PDF-1.3") && text.contains("<pdf:PDFVersion>1.3<"), "the header and the metadata");
    assert!(!text.contains("/Transparency") && !text.contains("/SMask"));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // The same at 1.4 has its page group.
    assert!(String::from_utf8_lossy(&export(&d, &options(json!({"compatibility": "1.4"}))).unwrap()).contains("/S/Transparency"));
    // Transparency the app didn't flatten is refused.
    let e = export(&doc(0.5), &options(json!({"compatibility": "1.3"}))).unwrap_err();
    assert!(matches!(&e, PdfError::Unsupported(m) if m.contains("PDF 1.3 files have no transparency")), "{e}");
    let mut d = doc(1.0);
    if let Some(n) = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id) {
        d.node_mut(n).unwrap().blend = BlendMode::Multiply;
    }
    assert!(matches!(export(&d, &options(json!({"compatibility": "1.3"}))), Err(PdfError::Unsupported(m)) if m.contains("PDF 1.3")));
}

/// Opaque objects of a knockout page, or of a layer that knocks out or isolates blending, hide what is
/// below them without a group, so a PDF 1.3 file holds them as they are. One that is see-through, or that
/// overprints the object below it, is refused.
#[test]
fn pdf_1_3_files_hold_opaque_art_of_knockout_and_isolated_groups() {
    use vectorcraft_doc::{Knockout, NodeKind};

    // A red rectangle over the black one.
    let stacked = |place: &str, change: &dyn Fn(&mut Node)| {
        let mut d = doc(1.0);
        let red = Appearance::basic(Paint::solid(Color::from_hex("#ff0000").unwrap()), Paint::None, 0.0);
        let mut over = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)), red);
        change(&mut over);
        let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
        layer.children_mut().unwrap().push(over.into());
        match place {
            "knockout page" => d.page_knockout = true,
            "knockout layer" => layer.knockout = Knockout::On,
            _ => layer.isolate = true,
        }
        d
    };
    let flat = options(json!({"compatibility": "1.3", "advanced": {"overprint": "preserve"}}));
    for place in ["knockout page", "knockout layer", "isolated layer"] {
        let d = stacked(place, &|_| {});
        let file = export(&d, &flat).unwrap();
        let text = String::from_utf8_lossy(&file);
        assert!(!text.contains("/Transparency") && !text.contains("/SMask"), "{place}: no group");
        let mut fills = vec![];
        import(&file).unwrap().walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                fills.push(n.appearance.fill().and_then(|f| f.paint.color()).map(|color| color.to_hex()));
            }
        });
        let black_below_red = ["#000000", "#ff0000"].map(|hex| Some(Color::from_hex(hex).unwrap().to_hex()));
        assert_eq!(fills, black_below_red, "{place}: both rectangles, bottom first");
        // A file that can hold transparency has the group.
        let live = export(&d, &options(json!({"compatibility": "1.4"}))).unwrap();
        assert!(String::from_utf8_lossy(&live).contains("/S/Transparency"), "{place}: PDF 1.4 has the group");

        let see_through = stacked(place, &|n| n.opacity = 0.5);
        let overprinting = stacked(place, &|n| n.appearance.fill_mut().unwrap().overprint = true);
        for (what, d) in [("see-through", see_through), ("overprinting", overprinting)] {
            assert!(matches!(export(&d, &flat), Err(PdfError::Unsupported(m)) if m.contains("PDF 1.3")), "{place}: {what} art is refused");
        }
        if place != "isolated layer" {
            let isolated = stacked(place, &|n| {
                n.isolate = true;
                n.appearance.fill_mut().unwrap().overprint = true;
            });
            let mut nested = isolated.clone();
            let children = std::sync::Arc::make_mut(&mut nested.layers[0]).children_mut().unwrap();
            let mut group = Node::group(vectorcraft_doc::NodeId(900), vec![children.pop().unwrap()]);
            (group.isolate, group.knockout) = (true, Knockout::Off);
            children.push(group.into());
            for (what, d) in [("by itself", isolated), ("in a group", nested)] {
                let refused = matches!(export(&d, &flat), Err(PdfError::Unsupported(m)) if m.contains("PDF 1.3"));
                assert!(refused, "{place}: overprinting art that isolates blending is refused {what}");
            }
        }
        // The same art in a group that isolates blending, which is drawn without a group when it is opaque.
        for overprint in [false, true] {
            let grouped = stacked(place, &|n| {
                n.isolate = true;
                n.appearance.fill_mut().unwrap().overprint = overprint;
                let (id, member) = (vectorcraft_doc::NodeId(n.id.0 + 1), n.clone());
                *n = Node::group(id, vec![member.into()]);
                (n.isolate, n.knockout) = (true, Knockout::Off);
            });
            match export(&grouped, &flat) {
                Ok(_) => assert!(!overprint, "{place}: overprinting isolated art in an isolated group is refused"),
                Err(e) => assert!(overprint && e.to_string().contains("PDF 1.3"), "{place}: isolated art in an isolated group: {e}"),
            }
        }
    }
}

#[test]
fn pdf_1_3_files_are_encrypted_with_40_bit_rc4() {
    let o = options(json!({"compatibility": "1.3", "security": {"openPassword": "open", "permissionsPassword": "owner", "plaintextMetadata": true}}));
    let r = export_with_report(&doc(1.0), &o).unwrap();
    assert!(String::from_utf8_lossy(&r.bytes).contains("/Filter/Standard/V 1/R 2/Length 40/P "));
    assert!(r.setting_notes.iter().any(|w| w.contains("PDF 1.3 encryption covers the metadata too")), "{:?}", r.setting_notes);
    assert!(matches!(import(&r.bytes), Err(PdfError::NeedsPassword)));
    for password in ["open", "owner"] {
        let opened = import_with_report(&r.bytes, &ImportOptions { password: Some(password.into()), ..Default::default() }).unwrap();
        assert_eq!(opened.document.layers[0].children().map_or(0, |c| c.len()), 1, "{password}");
    }
    assert_eq!(crate::encrypt::user_password(&r.bytes, "owner").as_deref(), Some("open"));
}

/// PDF 1.4 readers hold 4,095 entries in a dictionary. Objects with more gradients than that go in
/// several forms, in their order, also inside a group. Fewer go in the page as they are.
#[test]
fn objects_with_more_gradients_than_a_dictionary_holds_go_in_several_forms() {
    for (count, grouped, divided) in [(1200, false, false), (4500, false, true), (4500, true, true)] {
        let mut d = Document::new(200.0, 200.0);
        let dots = gradient_dots(&mut d, count, 1.5);
        let layer = d.layers[0].id;
        if grouped {
            let group = Node::group(d.alloc_id(), dots);
            d.insert(Some(layer), 0, group).unwrap();
        } else {
            *d.node_mut(layer).unwrap().children_mut().unwrap() = dots;
        }

        let bytes = export(&d, &options(json!({"compatibility": "1.4"}))).unwrap();

        let what = format!("{count} gradients, grouped: {grouped}");
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text.matches("/PatternType 2").count(), count as usize, "{what}");
        assert_eq!(text.contains("/Subtype/Form"), divided, "{what}");
        let mut places = vec![];
        import(&bytes).unwrap().walk(|n| {
            if let Some(r) = n.geometric_bounds().filter(|_| !n.is_container()) {
                places.push(((r.x0 / 2.0).round() as i32, (r.y0 / 2.0).round() as i32));
            }
        });
        let expected: Vec<_> = (0..count as i32).map(|i| (i % 90, i / 90)).collect();
        assert_eq!(places, expected, "{what}: the objects in their order");
    }
}

#[test]
fn a_pattern_tile_with_more_gradients_than_a_dictionary_holds_goes_in_several_forms() {
    let mut d = Document::new(200.0, 200.0);
    let count = 4500;
    let tile = Rect::new(0.0, 0.0, 200.0, 200.0);
    let mut pattern = vectorcraft_doc::PatternDef::new("Dots", gradient_dots(&mut d, count, 1.5));
    pattern.tile = tile;
    d.patterns.push(pattern);
    let paint = vectorcraft_doc::pattern::pattern_paint("Dots");
    let art = Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::basic(paint, Paint::None, 0.0));
    let id = d.insert(d.default_layer(), 0, art).unwrap();
    let opts = options(json!({"compatibility": "1.4"}));

    // A shift by whole tiles past PDF coordinates forces inline drawing.
    for (shift, tiling) in [(0.0, true), (2e9, false)] {
        let paint = &mut d.node_mut(id).unwrap().appearance.fill_mut().unwrap().paint;
        let Paint::Pattern { xf, .. } = paint else { panic!("expected a pattern") };
        *xf = craft_geom::Affine::translate((shift, 0.0));

        let bytes = export(&d, &opts).unwrap();

        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text.contains("/PatternType 1"), tiling);
        assert!(text.matches("/Subtype/Form").count() > 1);
        assert_eq!(text.matches("/PatternType 2").count(), count as usize);
    }
}

/// The tiles of a pattern drawn inline, with one gradient each, share forms.
#[test]
fn more_tiles_than_a_dictionary_holds_go_in_several_forms() {
    let mut d = Document::new(200.0, 200.0);
    let mut pattern = vectorcraft_doc::PatternDef::new("Dot", gradient_dots(&mut d, 1, 1.5));
    pattern.tile = Rect::new(0.0, 0.0, 2.0, 2.0);
    d.patterns.push(pattern);
    let mut paint = vectorcraft_doc::pattern::pattern_paint("Dot");
    let Paint::Pattern { xf, .. } = &mut paint else { panic!("expected a pattern") };
    *xf = craft_geom::Affine::translate((2e9, 0.0));
    // 80 by 60 tiles.
    let area = shapes::rectangle(Rect::new(0.5, 0.5, 159.5, 119.5));
    let art = Node::path(d.alloc_id(), area, Appearance::basic(paint, Paint::None, 0.0));
    let id = d.insert(d.default_layer(), 0, art).unwrap();
    let opts = options(json!({"compatibility": "1.4"}));

    // The tiles of a fill that blends are in one group and share forms there too.
    for mode in [vectorcraft_color::BlendMode::Normal, vectorcraft_color::BlendMode::Multiply] {
        d.node_mut(id).unwrap().appearance.fill_mut().unwrap().blend = mode;

        let bytes = export(&d, &opts).unwrap();

        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("/PatternType 1"), "{mode:?}: the tiles are drawn inline");
        let forms = text.matches("/Subtype/Form").count();
        assert!((2..=100).contains(&forms), "{mode:?}: {forms} forms");
        assert_eq!(text.contains("/BM/Multiply"), mode == vectorcraft_color::BlendMode::Multiply, "{mode:?}");
    }
}

#[test]
fn a_knockout_group_with_more_gradients_than_a_dictionary_holds_cannot_be_split() {
    let mut d = Document::new(200.0, 200.0);
    let mut dots = gradient_dots(&mut d, 4500, 2.5);
    std::sync::Arc::make_mut(&mut dots[1]).opacity = 0.5;
    let mut group = Node::group(d.alloc_id(), dots.clone());
    group.knockout = vectorcraft_doc::Knockout::On;
    let id = d.insert(d.default_layer(), 0, group).unwrap();
    let opts = options(json!({"compatibility": "1.4"}));

    assert_eq!(export(&d, &opts).unwrap_err(), crate::export::too_many_resources(&opts.settings));

    let group = d.node(id).unwrap();
    assert_eq!(group.knockout, vectorcraft_doc::Knockout::On);
    assert_eq!(group.children().unwrap().as_slice(), dots.as_slice());
}

/// Dots with distinct gradient placements in row order.
fn gradient_dots(d: &mut Document, count: u32, side: f64) -> Vec<std::sync::Arc<Node>> {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

    (0..count)
        .map(|i| {
            let (x, y) = (2.0 * f64::from(i % 90), 2.0 * f64::from(i / 90));
            let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
            let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            let look = Appearance::basic(fill, Paint::None, 0.0);
            std::sync::Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + side, y + side)), look))
        })
        .collect()
}

fn contour_art(d: &mut Document, count: u32, opacity: f32) -> Node {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let mut shape = shapes::rectangle(Rect::new(10.0, 10.0, 12.0, 12.0));
    for i in 1..count {
        let x = 10.0 + 2.5 * f64::from(i % 35);
        let y = 10.0 + 2.5 * f64::from(i / 35);
        shape.subpaths.extend(shapes::rectangle(Rect::new(x, y, x + 2.0, y + 2.0)).subpaths);
    }
    let mut first = GradientStop::new(0.0, Color::WHITE);
    first.opacity = opacity;
    let gradient = Gradient::new(GradientKind::Contour, vec![first, GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    Node::path(d.alloc_id(), shape, Appearance::basic(paint, Paint::None, 0.0))
}

/// The page image of a contour whose covered cells have a long outline is clipped to the outline of
/// the shape, which is short, so it needs no coarser image.
#[test]
fn pdf13_contour_keeps_the_page_image_where_the_outline_of_its_cells_is_long() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::NodeKind;

    let mut d = Document::new(126.0, 1000.0);
    d.raster_effects_ppi = 72.0;
    // A clip has at most 65,000 elements. The outline of the covered cells takes five for each column on
    // a row, and the page image has 128 x 1002 samples: 14 * 1002 * 5 = 70,140.
    let mut shape = shapes::rectangle(Rect::new(2036.0, -12.0, 2044.0, 1012.0));
    for i in 0..14 {
        let x = 9.0 * f64::from(i) - 4.0;
        shape.subpaths.extend(shapes::rectangle(Rect::new(x, -12.0, x + 5.0, 1012.0)).subpaths);
    }
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    let node = Node::path(d.alloc_id(), shape, Appearance::basic(paint, Paint::None, 0.0));
    d.insert(d.default_layer(), 0, node).unwrap();

    let image_bounds = |bytes: &[u8]| {
        let imported = import(bytes).unwrap();
        let images: Vec<_> = super::leaves(&imported).into_iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).collect();
        assert_eq!(images.len(), 1, "expected one placed image");
        images[0].geometric_bounds().unwrap()
    };
    let tolerance = 3.0;

    for compatibility in ["1.4", "1.3"] {
        let result = export_with_report(&d, &options(json!({"compatibility": compatibility}))).unwrap();
        let bounds = image_bounds(&result.bytes);
        assert!(
            bounds.x0 <= tolerance && bounds.y0 <= tolerance && bounds.x1 >= 126.0 - tolerance && bounds.y1 >= 1000.0 - tolerance,
            "the PDF {compatibility} image should cover the page: {bounds:?}"
        );
        assert!(bounds.x1 < 2036.0, "the PDF {compatibility} image should end before the far rectangle: {bounds:?}");
        assert!(!result.warnings.iter().any(|w| w.contains("could not be rasterized")), "{:?}", result.warnings);
    }
}

/// A part of a contour that is narrower than half a cell of its image shows in a PDF 1.3 file, on
/// the shape and past it.
#[test]
fn pdf13_contour_keeps_parts_narrower_than_half_a_cell() {
    use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};

    for direction in [ContourDirection::Inward, ContourDirection::Outward] {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 72.0;
        // At a cell a point, the column takes 0.2 of a cell, and 0.4 with the outward ramp.
        let mut shape = shapes::rectangle(Rect::new(10.2, 20.0, 10.4, 80.0));
        shape.subpaths.extend(shapes::rectangle(Rect::new(40.0, 20.0, 80.0, 80.0)).subpaths);
        // In red, a sample that the shape does not cover shows if it has another color.
        let stops = [0.0, 1.0].map(|offset| GradientStop::new(offset, Color::rgb(1.0, 0.0, 0.0))).to_vec();
        let mut paint = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
        paint.contour = Some(ContourGradient { direction, distance: 0.1, ..Default::default() });
        let node = Node::path(d.alloc_id(), shape, Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0));
        d.insert(d.default_layer(), 0, node).unwrap();

        let result = export_with_report(&d, &options(json!({"compatibility": "1.3"}))).unwrap();
        assert!(!result.warnings.iter().any(|w| w.contains("hard raster edges")), "{:?}", result.warnings);
        let page = vectorcraft_testkit::raster::render_artboard(&import(&result.bytes).unwrap());
        let [column, beside, square] = [10, 25, 60].map(|x| page.over_white(x, 50));
        assert!(square[1] < 10 && beside == [255; 3], "{direction:?}: {square:?}, {beside:?}");
        assert!(column[0] > 240 && column[1] < 230, "{direction:?}: the column shows as {column:?}");
    }
}

#[test]
fn pdf13_contour_raster_refuses_stop_transparency() {
    let o = options(json!({"compatibility": "1.3"}));
    for (first, last) in [(0.25, 1.0), (1.0, 0.25), (1.0, 1.0)] {
        let mut d = Document::new(100.0, 100.0);
        let mut contour = contour_art(&mut d, 1, first);
        let Paint::Gradient(g) = &mut contour.appearance.fill_mut().unwrap().paint else { panic!("expected a contour") };
        g.gradient.stops[1].opacity = last;
        d.insert(d.default_layer(), 0, contour).unwrap();
        let result = export_with_report(&d, &o);
        if first < 1.0 || last < 1.0 {
            assert!(matches!(result, Err(PdfError::Unsupported(message)) if message.contains("translucent contour gradients")));
            assert!(export_with_report(&d, &options(json!({"compatibility": "1.4"}))).is_ok());
        } else {
            let result = result.unwrap();
            assert!(!result.warnings.iter().any(|w| w.contains("hard raster edges")), "{:?}", result.warnings);
            assert!(String::from_utf8_lossy(&result.bytes).contains("/Subtype/Image"));
        }
    }
}

#[test]
fn pdf13_contour_ignores_transparency_outside_the_sampled_ramp() {
    use vectorcraft_color::{ContourDirection, ContourGradient, GradientStop};

    let mut d = Document::new(100.0, 100.0);
    let mut art = contour_art(&mut d, 1, 1.0);
    let vectorcraft_doc::NodeKind::Path { path, .. } = &mut art.kind else { panic!("expected a path") };
    *path = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let Paint::Gradient(g) = &mut art.appearance.fill_mut().unwrap().paint else { panic!("expected a contour") };
    g.contour = Some(ContourGradient { direction: ContourDirection::Inward, distance: 100.0, ..Default::default() });
    g.gradient.stops[1].opacity = 0.25;
    g.gradient.stops.insert(1, GradientStop::new(0.5, Color::BLACK));
    d.insert(d.default_layer(), 0, art).unwrap();
    let result = export_with_report(&d, &options(json!({"compatibility": "1.3"}))).unwrap();
    let pdf = String::from_utf8_lossy(&result.bytes);
    assert!(pdf.contains("/Subtype/Image") && !pdf.contains("/SMask"));
}

#[test]
fn pdf_contour_with_only_clear_samples_exports_without_an_image() {
    use vectorcraft_color::{ContourDirection, ContourGradient, GradientStop};

    let mut d = Document::new(100.0, 100.0);
    let mut art = contour_art(&mut d, 1, 0.0);
    let Paint::Gradient(g) = &mut art.appearance.fill_mut().unwrap().paint else { panic!("expected a contour") };
    g.contour = Some(ContourGradient { direction: ContourDirection::Inward, distance: 100.0, ..Default::default() });
    let mut clear = GradientStop::new(0.5, Color::WHITE);
    clear.opacity = 0.0;
    g.gradient.stops.insert(1, clear);
    d.insert(d.default_layer(), 0, art).unwrap();
    for compatibility in ["1.3", "1.4"] {
        let result = export_with_report(&d, &options(json!({"compatibility": compatibility}))).unwrap();
        assert!(!String::from_utf8_lossy(&result.bytes).contains("/Subtype/Image"));
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    }
}

#[test]
fn pdf13_contour_refuses_stop_transparency_below_the_clip_threshold() {
    let mut d = Document::new(100.0, 100.0);
    let mut art = contour_art(&mut d, 1, 0.0);
    let Paint::Gradient(g) = &mut art.appearance.fill_mut().unwrap().paint else { panic!("expected a contour") };
    g.gradient.stops[1].opacity = 0.25;
    d.insert(d.default_layer(), 0, art).unwrap();
    let result = export_with_report(&d, &options(json!({"compatibility": "1.3"})));
    assert!(matches!(result, Err(PdfError::Unsupported(message)) if message.contains("translucent contour gradients")));
}

#[test]
fn pdf13_invisible_contours_do_not_require_transparency() {
    for canceled in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let mut art = contour_art(&mut d, 1, 0.0);
        if canceled {
            let vectorcraft_doc::NodeKind::Path { path, rule, .. } = &mut art.kind else { panic!("expected a path") };
            path.subpaths.extend(path.subpaths.clone());
            *rule = craft_geom::FillRule::EvenOdd;
        } else {
            let vectorcraft_color::Paint::Gradient(g) = &mut art.appearance.fill_mut().unwrap().paint else { panic!("expected a contour") };
            g.gradient.stops[1].opacity = 0.0;
        }
        d.insert(d.default_layer(), 0, art).unwrap();
        let result = export_with_report(&d, &options(json!({"compatibility": "1.3"}))).unwrap();
        assert!(!String::from_utf8_lossy(&result.bytes).contains("/Subtype/Image"));
        assert!(!result.warnings.iter().any(|w| w.contains("contour gradient")));
    }
}

/// An inward contour of many parts is clipped to its shape at the full resolution. One that grows
/// past a shape with too many path elements for that is clipped to its covered cells, and written with
/// coarser cells where their outline has too many elements, not as its first color.
#[test]
fn pdf13_contour_of_many_parts_takes_a_coarser_image_only_without_an_outline() {
    use vectorcraft_color::{ContourDirection, ContourGradient};

    for direction in [ContourDirection::Inward, ContourDirection::Outward] {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 1200.0;
        let mut art = contour_art(&mut d, 600, 1.0);
        let Paint::Gradient(g) = &mut art.appearance.fill_mut().unwrap().paint else { panic!("expected a contour") };
        // Far less than the half point between the parts.
        g.contour = Some(ContourGradient { direction, distance: 0.02, ..Default::default() });
        d.insert(d.default_layer(), 0, art).unwrap();
        let width = |compatibility: &str| {
            let result = export_with_report(&d, &options(json!({"compatibility": compatibility}))).unwrap();
            assert!(!result.warnings.iter().any(|w| w.contains("could not be rasterized")), "{:?}", result.warnings);
            let coarser = compatibility == "1.3" && direction == ContourDirection::Outward;
            for warning in ["lower resolution", "hard raster edges"] {
                assert_eq!(result.warnings.iter().any(|w| w.contains(warning)), coarser, "{compatibility} {direction:?}: {:?}", result.warnings);
            }
            let pdf = String::from_utf8_lossy(&result.bytes).into_owned();
            pdf.split("/Width ").nth(1).and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u32>().ok())
        };
        let (clipped, masked) = (width("1.3").expect("an image"), width("1.4").expect("an image"));
        assert_eq!(clipped < masked, direction == ContourDirection::Outward, "{direction:?}: {clipped} cells of {masked}");
    }
}

#[test]
fn pdf13_contour_checks_the_opacity_of_its_fallback_stop() {
    let o = options(json!({"compatibility": "1.3"}));
    for opacity in [1.0, 0.5, 0.0] {
        let mut d = Document::new(100.0, 100.0);
        let mut art = contour_art(&mut d, 1100, opacity);
        let Paint::Gradient(g) = &mut art.appearance.fill_mut().unwrap().paint else { panic!("expected a contour") };
        g.gradient.stops[1].opacity = 0.25;
        d.insert(d.default_layer(), 0, art).unwrap();
        let result = export_with_report(&d, &o);
        if opacity == 0.5 {
            assert!(matches!(result, Err(PdfError::Unsupported(message)) if message.contains("translucent contour gradients")));
            continue;
        }
        let result = result.unwrap();
        let pdf = String::from_utf8_lossy(&result.bytes);
        assert!(!pdf.contains("/SMask") && !pdf.contains("/Subtype/Image"));
        let warning = if opacity > 0.0 { "first color stop" } else { "was left out" };
        assert!(result.warnings.iter().any(|w| w.contains(warning)), "{:?}", result.warnings);
        let mut visible = false;
        import(&result.bytes).unwrap().walk(|n| visible |= n.path_data().is_some() && n.appearance.has_drawn_fill());
        assert_eq!(visible, opacity > 0.0);
    }
}

#[test]
fn pdf_contour_keeps_a_visible_first_stop_when_sampling_fails() {
    let mut d = Document::new(100.0, 100.0);
    let art = contour_art(&mut d, 1100, 0.5);
    d.insert(d.default_layer(), 0, art).unwrap();
    let out = export_with_report(&d, &options(json!({"compatibility": "1.4"}))).unwrap();
    assert!(out.warnings.iter().any(|w| w.contains("first color stop")), "{:?}", out.warnings);
    let restored = import(&out.bytes).unwrap();
    let mut visible = false;
    restored.walk(|n| visible |= n.path_data().is_some() && n.appearance.has_drawn_fill());
    assert!(visible, "the fill survives as a path");
}

#[test]
fn pdf_contour_fallback_warns_about_mixed_inks() {
    let mut d = Document::new(100.0, 100.0);
    d.swatches.push(vectorcraft_color::Swatch { name: "Spot Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
    let mut art = contour_art(&mut d, 1100, 1.0);
    let Paint::Gradient(g) = &mut art.appearance.fill_mut().unwrap().paint else { panic!("expected a contour") };
    let first = &mut g.gradient.stops[0];
    first.swatch = Some("Spot Ink".into());
    first.tint = 0.5;
    first.plates = Some([0.3, 0.0, 0.0, 0.0]);
    d.insert(d.default_layer(), 0, art).unwrap();
    let result = export_with_report(&d, &options(json!({"compatibility": "1.4"}))).unwrap();
    assert!(result.warnings.iter().any(|w| w.contains("cannot preserve mixed inks")), "{:?}", result.warnings);
}

#[test]
fn pdf_contour_failure_in_an_inverted_mask_rejects_the_incomplete_mask() {
    for count in [1, 1100] {
        let mut d = doc(1.0);
        let art = contour_art(&mut d, count, 1.0);
        let id = d.layers[0].children().unwrap()[0].id;
        let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
        mask.invert = true;
        d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask));
        let result = export_with_report(&d, &options(json!({"compatibility": "1.4"}))).unwrap();
        let masked = String::from_utf8_lossy(&result.bytes).contains("/SMask");
        assert_eq!(masked, count == 1, "{:?}", result.warnings);
        if count > 1 {
            assert!(result.warnings.iter().any(|w| w.contains("opacity mask")));
            let restored = import(&result.bytes).unwrap();
            let mut visible = false;
            restored.walk(|n| visible |= n.path_data().is_some() && n.appearance.has_drawn_fill());
            assert!(!visible, "the protected rectangle was omitted with its failed mask");
        }
    }
}

#[test]
fn pdf_zero_opacity_contour_row_keeps_an_inverted_opacity_mask() {
    let mut d = doc(1.0);
    let mut art = contour_art(&mut d, 1100, 1.0);
    art.appearance.fill_mut().unwrap().opacity = 0.0;
    let id = d.layers[0].children().unwrap()[0].id;
    let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
    mask.invert = true;
    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask));
    let result = export_with_report(&d, &options(json!({"compatibility": "1.4"}))).unwrap();
    assert!(String::from_utf8_lossy(&result.bytes).contains("/SMask"), "{:?}", result.warnings);
    assert!(!result.warnings.iter().any(|w| w.contains("contour gradient")), "{:?}", result.warnings);
}

#[test]
fn pdf_empty_contour_keeps_an_inverted_opacity_mask() {
    let mut d = doc(1.0);
    let mut art = contour_art(&mut d, 1, 1.0);
    let vectorcraft_doc::NodeKind::Path { path, rule, .. } = &mut art.kind else { panic!("expected mask path") };
    path.subpaths.extend(path.subpaths.clone());
    *rule = craft_geom::FillRule::EvenOdd;
    let id = d.layers[0].children().unwrap()[0].id;
    let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
    mask.invert = true;
    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask));
    let result = export_with_report(&d, &options(json!({"compatibility": "1.4"}))).unwrap();
    assert!(String::from_utf8_lossy(&result.bytes).contains("/SMask"), "{:?}", result.warnings);
    assert!(!result.warnings.iter().any(|w| w.contains("contour gradient")));
}

#[test]
fn pdf_empty_profiled_contour_stroke_keeps_an_inverted_opacity_mask() {
    use vectorcraft_doc::{AppearanceItem, WidthProfile};

    let mut d = doc(1.0);
    let mut art = contour_art(&mut d, 1, 1.0);
    let path = art.path_data_mut().unwrap();
    // The zero-width outline would contain enough coincident edges to exhaust the sweep.
    let square = path.subpaths[0].clone();
    path.subpaths.resize(2200, square);
    let paint = art.appearance.fill().unwrap().paint.clone();
    art.appearance = Appearance::basic(Paint::None, paint, 4.0).into();
    let Some(AppearanceItem::Stroke(stroke)) = art.appearance.items.last_mut() else { panic!("expected a stroke") };
    stroke.profile = Some(WidthProfile { points: vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)] });
    let id = d.layers[0].children().unwrap()[0].id;
    let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
    mask.invert = true;
    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask));

    let result = export_with_report(&d, &options(json!({"compatibility": "1.4"}))).unwrap();
    assert!(String::from_utf8_lossy(&result.bytes).contains("/SMask"), "{:?}", result.warnings);
    assert!(!result.warnings.iter().any(|w| w.contains("contour gradient")));
    let restored = import(&result.bytes).unwrap();
    let mut visible = false;
    restored.walk(|n| visible |= n.path_data().is_some() && n.appearance.has_drawn_fill());
    assert!(visible, "the protected rectangle survives its empty inverted mask");
}

#[test]
fn pdf_empty_aligned_dashes_keep_an_inverted_opacity_mask() {
    use vectorcraft_doc::{Dash, StrokeAlign};

    for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
        let mut d = doc(1.0);
        let mut art = contour_art(&mut d, 1, 1.0);
        let path = art.path_data_mut().unwrap();
        // Overlapping copies make the alignment sweep exceed its pair budget.
        let square = path.subpaths[0].clone();
        path.subpaths.resize(2200, square);
        let paint = art.appearance.fill().unwrap().paint.clone();
        art.appearance = Appearance::basic(Paint::None, paint, 4.0).into();
        let stroke = art.appearance.stroke_mut().unwrap();
        stroke.align = align;
        // Each closed 2 pt square starts and ends within the gap.
        stroke.dash = Some(Dash { pattern: vec![5.0, 100.0], offset: 10.0, align_corners: false });
        let id = d.layers[0].children().unwrap()[0].id;
        let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
        mask.invert = true;
        d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask));

        let result = export_with_report(&d, &options(json!({"compatibility": "1.4"}))).unwrap();
        assert!(String::from_utf8_lossy(&result.bytes).contains("/SMask"), "{align:?}: {:?}", result.warnings);
        assert!(!result.warnings.iter().any(|w| w.contains("contour") || w.contains("opacity mask")), "{:?}", result.warnings);
        let mut visible = false;
        import(&result.bytes).unwrap().walk(|n| visible |= n.path_data().is_some() && n.appearance.has_drawn_fill());
        assert!(visible, "{align:?}: the protected rectangle survives");
    }
}

#[test]
fn pdf_contour_stroke_outside_coordinate_limit_rejects_its_mask() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_doc::{AppearanceItem, LineCap};

    for (end, row_opacity, stop_opacity) in [(85.0, 1.0, 1.0), (1e9, 1.0, 1.0), (1e9, 0.0, 1.0), (1e9, 1.0, 0.0)] {
        for masked in [false, true] {
            let mut d = doc(1.0);
            let mut paint = contour_art(&mut d, 1, stop_opacity).appearance.fill().unwrap().paint.clone();
            let Paint::Gradient(g) = &mut paint else { panic!("expected a contour") };
            for stop in &mut g.gradient.stops {
                stop.opacity = stop_opacity;
            }
            let path = PathData::single(SubPath::polyline(&[Point::new(20.0, 50.0), Point::new(end, 50.0)], false));
            let mut art = Node::path(d.alloc_id(), path, Appearance::basic(Paint::None, paint, 20.0));
            let Some(AppearanceItem::Stroke(stroke)) = art.appearance.items.last_mut() else { panic!("expected a stroke") };
            stroke.cap = LineCap::Square;
            stroke.opacity = row_opacity;
            if masked {
                let id = d.layers[0].children().unwrap()[0].id;
                let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
                mask.invert = true;
                d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask));
            } else {
                d.insert(d.default_layer(), 0, art).unwrap();
            }
            let result = export_with_report(&d, &options(json!({"compatibility": "1.4"}))).unwrap();
            let invalid = end > 100.0 && row_opacity > 0.0 && stop_opacity > 0.0;
            assert_eq!(result.warnings.iter().any(|w| w.contains("stroke outline could not be written")), invalid, "{:?}", result.warnings);
            assert_eq!(String::from_utf8_lossy(&result.bytes).contains("/SMask") && masked, masked && !invalid);
        }
    }
}
